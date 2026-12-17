use objc2_core_foundation::{CFDictionary, CFString};

use crate::monitor::io_kit::{Entries, dictionary_number};

use super::{Engine, Gpu, Memory, Reading, percent};

#[derive(Default)]
pub(super) struct Sampler;

impl Sampler {
    pub(super) fn sample(&mut self, _: bool) -> Reading {
        sample().unwrap_or(Reading::Unavailable)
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
