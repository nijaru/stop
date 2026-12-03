//! Optional host telemetry for the overview and GPU page.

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
        pub(super) fn sample(&mut self) -> Reading {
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

pub(super) struct Gpu {
    pub name: String,
    pub busy: Option<u8>,
    pub memory: Memory,
}

// Each platform constructs only the kinds its devices report.
#[allow(dead_code, reason = "memory topology differs between GPU backends")]
pub(super) enum Memory {
    Dedicated { used: u64, total: u64 },
    DedicatedUnknown,
    Shared,
}

#[derive(Default)]
pub(super) struct Sampler(platform::Sampler);

impl Sampler {
    pub fn sample(&mut self) -> Reading {
        self.0.sample()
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
