//! Read-only AppleSMC user client. No key enumeration or prefix matching.

use objc2_io_kit::{IOConnectCallStructMethod, IOServiceClose, IOServiceOpen, io_connect_t};

use super::Entries;
use crate::monitor::DieTemperature;

pub(crate) enum Domain {
    Cpu,
    Gpu,
}

// M3 sensor groups: https://github.com/sebhildebrandt/macos-smc/blob/main/docs/smc-keys.md
// Only use keys checked on M3 Max under CPU and Metal loads. These are
// domain sensors, not a mapping to logical cores. Tg05 tracks Tg04 + 6°C.
fn keys(model: &str, domain: Domain) -> &'static [&'static [u8; 4]] {
    match (model, domain) {
        ("Apple M3 Max", Domain::Cpu) => &[
            b"Tp04", b"Tp06", b"Tp0C", b"Tp0K", b"Tp0a", b"Tp0g", b"Tp0m", b"Tp1E", b"Tp1Q",
            b"Te05", b"Te0L", b"Te0P", b"Te0S",
        ],
        ("Apple M3 Max", Domain::Gpu) => &[b"Tg04", b"Tg0C", b"Tg0K"],
        _ => &[],
    }
}

pub(in crate::monitor) fn sample(model: &str, domain: Domain) -> Option<DieTemperature> {
    let keys = keys(model, domain);
    if keys.is_empty() {
        return None;
    }
    let smc = Connection::open()?;
    summarize(keys.iter().filter_map(|key| smc.celsius(key)))
}

// Each valid sensor contributes once, not once per logical core.
fn summarize(values: impl Iterator<Item = f32>) -> Option<DieTemperature> {
    let mut sum = 0.0_f64;
    let mut count = 0;
    let mut hottest = 0.0_f32;
    for c in values {
        sum += f64::from(c);
        count += 1;
        hottest = hottest.max(c);
    }
    (count > 0).then(|| DieTemperature {
        average_c: (sum / f64::from(count)).round() as u32,
        hotspot_c: hottest.round() as u32,
    })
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
        let mut request = [0; 80];
        request[..4].copy_from_slice(&u32::from_be_bytes(*key).to_ne_bytes());
        request[42] = KEY_INFO;
        let info = self.call(&request)?;
        if !is_float(&info) {
            return None;
        }
        request[28..32].copy_from_slice(&4_u32.to_ne_bytes());
        request[42] = READ_BYTES;
        decode(&self.call(&request)?)
    }
}

fn is_float(info: &Message) -> bool {
    info[28..32] == 4_u32.to_ne_bytes()
        && info[32..36] == u32::from_be_bytes(*b"flt ").to_ne_bytes()
}

fn decode(reply: &Message) -> Option<f32> {
    let c = f32::from_ne_bytes(reply[48..52].try_into().ok()?);
    (1.0..=125.0).contains(&c).then_some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_family_or_prefix_fallback() {
        assert!(keys("Apple M3", Domain::Cpu).is_empty());
        assert!(keys("Apple M3 Max Pro", Domain::Gpu).is_empty());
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
            msg[48..52].copy_from_slice(&bad.to_ne_bytes());
            assert_eq!(decode(&msg), None);
        }
        msg[48..52].copy_from_slice(&73.6_f32.to_ne_bytes());
        assert_eq!(decode(&msg), Some(73.6));
    }

    #[test]
    fn rounds_only_after_averaging_available_sensors() {
        assert_eq!(summarize(std::iter::empty()), None);
        let values = [Some(60.6), None, Some(81.6), Some(60.0)];
        assert_eq!(
            summarize(values.into_iter().flatten()),
            Some(DieTemperature {
                average_c: 67,
                hotspot_c: 82,
            })
        );
    }

    #[test]
    #[ignore = "requires a supported AppleSMC device"]
    fn live_temperatures() {
        let system = sysinfo::System::new_with_specifics(
            sysinfo::RefreshKind::nothing().with_cpu(sysinfo::CpuRefreshKind::everything()),
        )
        .unwrap();
        let model = system.cpus()[0].brand();
        let cpu = sample(model, Domain::Cpu);
        let gpu = sample(model, Domain::Gpu);
        eprintln!("{model}: CPU {cpu:?} GPU {gpu:?} °C");
        assert!(cpu.is_some() && gpu.is_some());
    }
}
