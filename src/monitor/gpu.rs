//! Optional host telemetry for the overview and GPU page.

use std::collections::HashMap;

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

#[derive(Clone)]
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

#[derive(Clone)]
pub(super) struct Gpu {
    // History must not join readings by enumeration order or a display name.
    pub id: Option<String>,
    pub name: String,
    pub busy: Option<u8>,
    pub memory: Memory,
    pub engines: Vec<Engine>,
}

#[derive(Clone)]
pub(super) struct Engine {
    pub name: &'static str,
    pub busy: u8,
}

// Each platform constructs only the kinds its devices report.
#[allow(dead_code, reason = "memory topology differs between GPU backends")]
#[derive(Clone)]
pub(super) enum Memory {
    Dedicated { used: u64, total: u64 },
    DedicatedUnknown,
    Shared,
}

/// Seconds a dropped platform reading is replaced by the last good one
/// before the overview falls back to reporting no GPU data.
const RETAIN_MISSES: u8 = 5;

#[derive(Default)]
pub(super) struct Sampler {
    platform: platform::Sampler,
    smoothed: HashMap<String, f32>,
    last: Option<Reading>,
    misses: u8,
}

impl Sampler {
    pub fn sample(&mut self) -> Reading {
        stabilize(
            &mut self.smoothed,
            &mut self.last,
            &mut self.misses,
            self.platform.sample(),
        )
    }
}

/// Smooth utilization and ride out brief platform dropouts so an oscillating
/// reading cannot flip the overview between chart layouts or quantize the
/// graph across a row boundary every second.
fn stabilize(
    smoothed: &mut HashMap<String, f32>,
    last: &mut Option<Reading>,
    misses: &mut u8,
    fresh: Reading,
) -> Reading {
    if let Reading::Devices(mut devices) = fresh {
        smooth(smoothed, &mut devices);
        *misses = 0;
        let reading = Reading::Devices(devices);
        *last = Some(reading.clone());
        return reading;
    }
    if *misses < RETAIN_MISSES
        && let Some(kept) = last
    {
        *misses += 1;
        return kept.clone();
    }
    Reading::Unavailable
}

fn smooth(smoothed: &mut HashMap<String, f32>, devices: &mut [Gpu]) {
    fn blend(smoothed: &mut HashMap<String, f32>, key: String, value: &mut u8) {
        let entry = smoothed.entry(key).or_insert(f32::from(*value));
        *entry = (*entry + f32::from(*value)) / 2.0;
        *value = entry.round().clamp(0.0, 100.0) as u8;
    }
    for gpu in devices {
        // Without a stable device ID there is nothing safe to key state on.
        let Some(id) = &gpu.id else { continue };
        if let Some(busy) = &mut gpu.busy {
            blend(smoothed, id.clone(), busy);
        }
        for engine in &mut gpu.engines {
            blend(smoothed, format!("{id}\0{}", engine.name), &mut engine.busy);
        }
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
    use std::collections::HashMap;

    use super::{Gpu, Memory, Reading, percent, stabilize};

    #[test]
    fn out_of_range_utilization_is_not_an_idle_gpu() {
        assert_eq!(percent(0), Some(0));
        assert_eq!(percent(100), Some(100));
        assert_eq!(percent(-1), None);
        assert_eq!(percent(101), None);
    }

    fn gpu(busy: u8) -> Gpu {
        Gpu {
            id: Some("gpu0".into()),
            name: "GPU".into(),
            busy: Some(busy),
            memory: Memory::Shared,
            engines: vec![],
        }
    }

    fn busy_of(reading: &Reading) -> Option<u8> {
        match reading {
            Reading::Devices(devices) => devices[0].busy,
            Reading::Unavailable => None,
        }
    }

    #[test]
    fn utilization_smoothing_damps_one_second_oscillation() {
        let (mut smoothed, mut last, mut misses) = (HashMap::new(), None, 0);
        let mut step = |value| {
            busy_of(&stabilize(
                &mut smoothed,
                &mut last,
                &mut misses,
                Reading::Devices(vec![gpu(value)]),
            ))
        };
        assert_eq!(step(80), Some(80));
        assert_eq!(step(20), Some(50));
        assert_eq!(step(80), Some(65));
        assert_eq!(step(20), Some(43));
    }

    #[test]
    fn brief_gpu_dropout_keeps_last_devices_then_gives_up() {
        let (mut smoothed, mut last, mut misses) = (HashMap::new(), None, 0);
        let kept = stabilize(
            &mut smoothed,
            &mut last,
            &mut misses,
            Reading::Devices(vec![gpu(30)]),
        );
        assert_eq!(busy_of(&kept), Some(30));
        for _ in 0..super::RETAIN_MISSES {
            let held = stabilize(&mut smoothed, &mut last, &mut misses, Reading::Unavailable);
            assert_eq!(busy_of(&held), Some(30));
        }
        let gone = stabilize(&mut smoothed, &mut last, &mut misses, Reading::Unavailable);
        assert!(matches!(gone, Reading::Unavailable));
    }
}
