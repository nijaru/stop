//! Optional host telemetry for the overview and GPU page.

#[cfg(any(test, target_os = "linux"))]
mod clients;
#[cfg(any(all(test, unix), target_os = "linux"))]
mod drm;
#[cfg(target_os = "linux")]
#[path = "gpu/linux.rs"]
mod platform;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[path = "gpu/macos.rs"]
mod platform;
#[cfg(not(any(target_os = "linux", all(target_os = "macos", target_arch = "aarch64"))))]
mod platform {
    use super::Reading;

    #[derive(Default)]
    pub(super) struct Sampler;

    impl Sampler {
        pub(super) fn sample(&mut self, _: bool) -> Reading {
            Reading::Unavailable
        }
    }
}

pub(super) enum Reading {
    Unavailable,
    #[cfg_attr(
        not(any(
            test,
            target_os = "linux",
            all(target_os = "macos", target_arch = "aarch64")
        )),
        allow(dead_code)
    )]
    Devices(Vec<Gpu>),
}

impl Reading {
    pub fn percent(&self, id: &str, counter: Counter) -> Option<f32> {
        let Self::Devices(devices) = self else {
            return None;
        };
        let gpu = devices.iter().find(|gpu| gpu.id.as_deref() == Some(id))?;
        match counter {
            Counter::Busy => gpu.busy.map(f32::from),
            Counter::Vram => match gpu.memory {
                Memory::Dedicated { used, total } => {
                    Some((100.0 * used as f64 / total as f64) as f32)
                }
                _ => None,
            },
            Counter::Engine(name) => gpu
                .engines
                .iter()
                .find(|engine| engine.name == name)
                .map(|engine| f32::from(engine.busy)),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Counter {
    Busy,
    Vram,
    Engine(&'static str),
}

pub(super) struct Gpu {
    // History must not join readings by enumeration order or a display name.
    pub id: Option<String>,
    pub name: String,
    pub busy: Option<u8>,
    pub memory: Memory,
    pub engines: Vec<Engine>,
    pub sensors: Sensors,
    pub clients: Vec<Client>,
}

pub(super) struct Client {
    pub pid: u32,
    pub name: String,
    pub bytes: Option<u64>,
    pub sm: Option<u8>,
}

#[derive(Default)]
pub(super) struct Sensors {
    pub power_mw: Option<u32>,
    pub limit_mw: Option<u32>,
    pub temp_c: Option<u32>,
    pub fan0_percent: Option<u32>,
    pub graphics_mhz: Option<u32>,
    pub memory_mhz: Option<u32>,
}

pub(super) struct Engine {
    pub name: &'static str,
    pub busy: u8,
}

// Each platform constructs only the kinds its devices report.
#[allow(dead_code, reason = "memory topology differs between GPU backends")]
pub(super) enum Memory {
    Dedicated { used: u64, total: u64 },
    DedicatedUnknown,
    Shared { used: Option<u64> },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Telemetry {
    Off,
    Summary,
    Detail,
    Clients,
}

impl Telemetry {
    #[cfg(any(
        test,
        target_os = "linux",
        all(target_os = "macos", target_arch = "aarch64")
    ))]
    pub fn detailed(self) -> bool {
        matches!(self, Self::Detail | Self::Clients)
    }
}

#[derive(Default)]
pub(super) struct Sampler(platform::Sampler);

impl Sampler {
    pub fn sample(&mut self, sensors: Telemetry, _data: &stop::collector::Collection) -> Reading {
        #[cfg(target_os = "linux")]
        return self
            .0
            .sample(sensors, (sensors == Telemetry::Clients).then_some(_data));
        #[cfg(not(target_os = "linux"))]
        self.0.sample(sensors != Telemetry::Off)
    }
}

#[cfg(any(
    test,
    target_os = "linux",
    all(target_os = "macos", target_arch = "aarch64")
))]
fn percent(value: i64) -> Option<u8> {
    (0..=100).contains(&value).then_some(value as u8)
}

#[cfg(test)]
mod tests {
    use super::percent;

    #[test]
    fn out_of_range_utilization_is_not_an_idle_gpu() {
        assert_eq!(percent(0), Some(0));
        assert_eq!(percent(100), Some(100));
        assert_eq!(percent(-1), None);
        assert_eq!(percent(101), None);
    }
}
