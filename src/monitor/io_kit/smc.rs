//! Read-only AppleSMC user client. No key enumeration or prefix matching.

use objc2_io_kit::{IOConnectCallStructMethod, IOServiceClose, IOServiceOpen, io_connect_t};

use super::Entries;

// M3 Max groups: https://github.com/dkorunic/iSMC/blob/master/src/temp.txt
// Take the first probe in each group, never its offset or peak variants.
// The two P banks track CPU load; the extra 8.9°C-trim groups also track
// GPU activity. The E bank has two groups, not four independent sensors.
const P0: [&[u8; 4]; 12] = [
    b"Tp04", b"Tp0C", b"Tp0K", b"Tp0R", b"Tp0U", b"Tp0a", b"Tp0g", b"Tp0m", b"Tp16", b"Tp1E",
    b"Tp1I", b"Tp1Q",
];
const P1: [&[u8; 4]; 12] = [
    b"Tp1g", b"Tp1o", b"Tp1x", b"Tp25", b"Tp29", b"Tp2H", b"Tp2P", b"Tp2X", b"Tp2r", b"Tp2z",
    b"Tp33", b"Tp3B",
];
const E: [&[u8; 4]; 2] = [b"Te04", b"Te0K"];
const GPU: [&[u8; 4]; 3] = [b"Tg04", b"Tg0C", b"Tg0K"];

#[derive(Default, Debug)]
pub(in crate::monitor) struct Readings {
    pub system_mw: Option<u32>,
    pub cpu: Option<i32>,
    pub performance: Option<i32>,
    pub efficiency: Option<i32>,
    pub gpu: Option<u32>,
}

pub(in crate::monitor) fn sample(model: &str, cpu: bool, gpu: bool, system: bool) -> Readings {
    let temperatures = model == "Apple M3 Max";
    if !system && !(temperatures && (cpu || gpu)) {
        return Readings::default();
    }
    let Some(smc) = Connection::open() else {
        return Readings::default();
    };
    let mut result = if temperatures && cpu {
        cpu_temperatures(|key| smc.celsius(key))
    } else {
        Readings::default()
    };
    if temperatures && gpu {
        result.gpu = summarize(GPU.iter().filter_map(|key| smc.celsius(key)))
            .and_then(|c| u32::try_from(c).ok());
    }
    // PSTR is a system-wide watt reading, independent of the model-specific
    // temperature banks. PDTR measures adapter input, including charging.
    if system {
        result.system_mw = smc.float(b"PSTR").and_then(system_milliwatts);
    }
    result
}

fn temperature(c: f32) -> Option<f32> {
    (1.0..=125.0).contains(&c).then_some(c)
}

fn system_milliwatts(watts: f32) -> Option<u32> {
    (0.001..=1000.)
        .contains(&watts)
        .then(|| (watts * 1000.).round() as u32)
}

fn cpu_temperatures(mut read: impl FnMut(&[u8; 4]) -> Option<f32>) -> Readings {
    let first = P0.map(&mut read);
    let mut second = P1.map(&mut read);
    let efficiency = E.map(read);
    // The inactive second bank returns -4 (rejected by temperature) or a
    // uniform 40.0. A single 40°C among real readings is valid.
    if second.iter().flatten().all(|&c| c == 40.) {
        second.fill(None);
    }
    let p = first.into_iter().chain(second).flatten();
    let e = efficiency.into_iter().flatten();
    Readings {
        performance: summarize(p.clone()),
        efficiency: summarize(e.clone()),
        cpu: summarize(p.chain(e)),
        ..Default::default()
    }
}

// Each valid sensor contributes once, not once per logical core.
fn summarize(values: impl Iterator<Item = f32>) -> Option<i32> {
    let mut sum = 0.0_f64;
    let mut count = 0;
    for c in values {
        sum += f64::from(c);
        count += 1;
    }
    (count > 0).then(|| (sum / f64::from(count)).round() as i32)
}

struct Connection(io_connect_t);

impl Drop for Connection {
    fn drop(&mut self) {
        IOServiceClose(self.0);
    }
}

// SMCKeyData on arm64. Byte buffers keep all ABI padding initialized.
// FourCCs are big-endian integers stored in native byte order.
type Message = [u8; 80];
const KEY_INFO: u8 = 9;
const READ_BYTES: u8 = 5;

impl Connection {
    fn open() -> Option<Self> {
        let service = Entries::matching(c"AppleSMC")?.next()?;
        let mut handle = 0;
        // SAFETY: the service is owned through the call, the task port is
        // borrowed, and handle is writable. Success transfers one connection.
        #[allow(deprecated)] // libc still exposes the Darwin task port; avoid another FFI crate.
        let rc = unsafe { IOServiceOpen(service.0, libc::mach_task_self(), 0, &mut handle) };
        (rc == libc::KERN_SUCCESS && handle != 0).then(|| Self(handle))
    }

    fn call(&self, request: &Message) -> Option<Message> {
        let mut reply = [0; 80];
        let mut len = reply.len();
        // SAFETY: self owns the connection. Selector 2 receives disjoint,
        // live byte buffers with their exact capacities for this sync call.
        let rc = unsafe {
            IOConnectCallStructMethod(
                self.0,
                2,
                request.as_ptr().cast(),
                request.len(),
                reply.as_mut_ptr().cast(),
                &mut len,
            )
        };
        (rc == libc::KERN_SUCCESS && len == reply.len() && reply[40] == 0 && reply[41] == 0)
            .then_some(reply)
    }

    fn celsius(&self, key: &[u8; 4]) -> Option<f32> {
        self.float(key).and_then(temperature)
    }

    fn float(&self, key: &[u8; 4]) -> Option<f32> {
        let mut request = [0; 80];
        request[..4].copy_from_slice(&u32::from_be_bytes(*key).to_ne_bytes());
        request[42] = KEY_INFO;
        let info = self.call(&request)?;
        if !is_float(&info) {
            return None;
        }
        request[28..32].copy_from_slice(&4_u32.to_ne_bytes());
        request[42] = READ_BYTES;
        let reply = self.call(&request)?;
        Some(f32::from_ne_bytes(reply[48..52].try_into().ok()?))
    }
}

fn is_float(info: &Message) -> bool {
    info[28..32] == 4_u32.to_ne_bytes()
        && info[32..36] == u32::from_be_bytes(*b"flt ").to_ne_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_family_or_prefix_fallback() {
        assert!(sample("Apple M3", true, true, false).cpu.is_none());
        assert!(sample("Apple M3 Max Pro", true, true, false).gpu.is_none());
    }

    #[test]
    fn inactive_bank_and_offset_aliases_do_not_skew_the_mean() {
        let temps = cpu_temperatures(|key| match key {
            b"Tp04" => Some(80.),
            b"Tp0C" => Some(70.),
            b"Te04" => Some(51.),
            b"Tp06" | b"Te0P" | b"Te0S" => panic!("duplicate probe"),
            _ if P1.contains(&key) => Some(40.),
            _ => None,
        });
        assert_eq!(temps.cpu, Some(67));
        assert_eq!(temps.performance, Some(75));
        assert_eq!(temps.efficiency, Some(51));
        let live = cpu_temperatures(|key| match key {
            b"Tp1g" => Some(40.),
            b"Tp1o" => Some(60.),
            _ => None,
        });
        assert_eq!(live.performance, Some(50));
        assert_eq!(live.efficiency, None);
    }

    #[test]
    fn only_valid_float_temperatures() {
        let mut msg = [0; 80];
        msg[28] = 4;
        assert!(!is_float(&msg));
        msg[32..36].copy_from_slice(b" tlf");
        assert!(is_float(&msg));
        msg[28] = 8;
        assert!(!is_float(&msg));
        for bad in [0., -1., f32::NAN, f32::INFINITY, 126.] {
            assert_eq!(temperature(bad), None);
        }
        assert_eq!(temperature(73.6), Some(73.6));
    }

    #[test]
    fn system_power_is_watts_not_a_temperature() {
        assert_eq!(system_milliwatts(152.375), Some(152375));
        assert_eq!(system_milliwatts(0.125), Some(125));
        for bad in [0., -1., f32::NAN, f32::INFINITY, 1001.] {
            assert_eq!(system_milliwatts(bad), None);
        }
    }

    #[test]
    fn rounds_only_after_averaging_available_sensors() {
        assert_eq!(summarize(std::iter::empty()), None);
        let values = [Some(60.6), None, Some(81.6), Some(60.0)];
        assert_eq!(summarize(values.into_iter().flatten()), Some(67));
    }

    #[test]
    #[ignore = "requires a supported AppleSMC device"]
    fn live_temperatures() {
        let system = sysinfo::System::new_with_specifics(
            sysinfo::RefreshKind::nothing().with_cpu(sysinfo::CpuRefreshKind::everything()),
        )
        .unwrap();
        let model = system.cpus()[0].brand();
        let t = sample(model, true, true, true);
        eprintln!("{model}: {t:?}");
        assert!(t.cpu.is_some() && t.gpu.is_some());
        assert!(t.performance.is_some() && t.efficiency.is_some());
    }
}
