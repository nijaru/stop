use nvml_wrapper::{Nvml, error::NvmlError};

use super::{Gpu, Memory, Reading, percent};

#[derive(Default)]
pub(super) struct Sampler(Option<Result<Nvml, NvmlError>>);

impl Sampler {
    pub(super) fn sample(&mut self) -> Reading {
        let Ok(nvml) = self.0.get_or_insert_with(Nvml::init) else {
            return Reading::Unavailable;
        };
        let Ok(count) = nvml.device_count() else {
            return Reading::Unavailable;
        };
        Reading::Devices(
            (0..count)
                .map(|index| {
                    let device = nvml.device_by_index(index).ok();
                    let name = device
                        .as_ref()
                        .and_then(|gpu| gpu.name().ok())
                        .filter(|name| !name.is_empty())
                        .unwrap_or_else(|| format!("NVIDIA GPU {index}"));
                    let busy = device
                        .as_ref()
                        .and_then(|gpu| gpu.utilization_rates().ok())
                        .and_then(|rates| percent(i64::from(rates.gpu)));
                    let memory = device
                        .and_then(|gpu| gpu.memory_info().ok())
                        .filter(|mem| mem.total != 0 && mem.used <= mem.total)
                        .map_or(Memory::DedicatedUnknown, |mem| Memory::Dedicated {
                            used: mem.used,
                            total: mem.total,
                        });
                    Gpu { name, busy, memory }
                })
                .collect(),
        )
    }
}
