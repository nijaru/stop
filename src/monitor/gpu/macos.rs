use objc2_core_foundation::{CFDictionary, CFString};

use crate::monitor::io_kit::{Entries, dictionary_number};

use super::{Engine, Gpu, Memory, Reading, percent};

#[path = "macos/energy.rs"]
mod energy;

pub(super) struct Sampler {
    energy: Option<energy::Subscription>,
}

impl Default for Sampler {
    fn default() -> Self {
        Self {
            energy: energy::Subscription::new(),
        }
    }
}

impl Sampler {
    pub(super) fn sample(&mut self, _: bool) -> Reading {
        let power = self
            .energy
            .as_mut()
            .and_then(energy::Subscription::power_mw);
        let mut reading = sample().unwrap_or(Reading::Unavailable);
        // Energy Model reports one system-wide GPU counter, not per-device power.
        if let Reading::Devices(rows) = &mut reading
            && let [gpu] = rows.as_mut_slice()
        {
            gpu.sensors.power_mw = power;
        }
        reading
    }
}

fn sample() -> Option<Reading> {
    let mut entries = Entries::matching(c"IOAccelerator")?;
    let rows = entries
        .by_ref()
        .map(|gpu| {
            let name = gpu
                .property("model")
                .and_then(|name| name.downcast::<CFString>().ok())
                .map_or_else(|| "Apple GPU".into(), |name| name.to_string());
            let stats = gpu
                .property("PerformanceStatistics")
                .and_then(|stats| stats.downcast::<CFDictionary>().ok());
            let usage = |key| percent(dictionary_number(stats.as_ref()?, key)?);
            let engines = [
                ("Renderer", "Renderer Utilization %"),
                ("Tiler", "Tiler Utilization %"),
            ]
            .into_iter()
            .filter_map(|(name, key)| {
                Some(Engine {
                    name,
                    busy: usage(key)?,
                })
            })
            .collect();
            Gpu {
                id: gpu.id().map(|id| id.to_string()),
                name,
                busy: usage("Device Utilization %"),
                memory: Memory::Shared {
                    used: stats
                        .as_ref()
                        .and_then(|stats| dictionary_number(stats, "In use system memory"))
                        .and_then(|bytes| u64::try_from(bytes).ok()),
                },
                engines,
                clients: vec![],
                sensors: Default::default(),
            }
        })
        .collect();
    entries.valid().then_some(Reading::Devices(rows))
}
