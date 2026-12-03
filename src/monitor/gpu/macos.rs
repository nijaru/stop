use objc2_core_foundation::{CFDictionary, CFString};

use crate::monitor::io_kit::{Entries, dictionary_number};

use super::{Gpu, Memory, Reading, percent};

#[derive(Default)]
pub(super) struct Sampler;

impl Sampler {
    pub(super) fn sample(&mut self) -> Reading {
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
            let busy = gpu
                .property("PerformanceStatistics")
                .and_then(|stats| stats.downcast::<CFDictionary>().ok())
                .and_then(|stats| percent(dictionary_number(&stats, "Device Utilization %")?));
            Gpu {
                name,
                busy,
                memory: Memory::Shared,
            }
        })
        .collect();
    entries.valid().then_some(Reading::Devices(rows))
}
