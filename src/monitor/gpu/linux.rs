use nvml_wrapper::{
    Nvml,
    enum_wrappers::device::{Clock, TemperatureSensor},
    error::NvmlError,
};

use super::{Engine, Gpu, Memory, Reading, percent};

#[derive(Default)]
pub(super) struct Sampler(Option<Result<Nvml, NvmlError>>);

impl Sampler {
    pub(super) fn sample(&mut self, details: bool) -> Reading {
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
                    let rates = device.as_ref().and_then(|gpu| gpu.utilization_rates().ok());
                    let busy = rates
                        .as_ref()
                        .and_then(|rates| percent(i64::from(rates.gpu)));
                    let id = device
                        .as_ref()
                        .and_then(|gpu| gpu.uuid().ok())
                        .filter(|id| !id.is_empty());
                    let (encoder, decoder) = device.as_ref().map_or((None, None), |gpu| {
                        (
                            gpu.encoder_utilization().ok().map(|info| info.utilization),
                            gpu.decoder_utilization().ok().map(|info| info.utilization),
                        )
                    });
                    let engines = [
                        // NVML reports time spent accessing memory, not VRAM occupancy.
                        ("Memory I/O", rates.map(|rates| rates.memory)),
                        ("Encoder", encoder),
                        ("Decoder", decoder),
                    ]
                    .into_iter()
                    .filter_map(|(name, value)| {
                        Some(Engine {
                            name,
                            busy: percent(i64::from(value?))?,
                        })
                    })
                    .collect();
                    let sensors = device
                        .as_ref()
                        .filter(|_| details)
                        .map(|gpu| super::Sensors {
                            power_mw: gpu.power_usage().ok(),
                            limit_mw: gpu.enforced_power_limit().ok(),
                            temp_c: gpu.temperature(TemperatureSensor::Gpu).ok(),
                            fan0_percent: gpu.fan_speed(0).ok(),
                            graphics_mhz: gpu.clock_info(Clock::Graphics).ok(),
                            memory_mhz: gpu.clock_info(Clock::Memory).ok(),
                        })
                        .unwrap_or_default();
                    let memory = device
                        .and_then(|gpu| gpu.memory_info().ok())
                        .filter(|mem| mem.total != 0 && mem.used <= mem.total)
                        .map_or(Memory::DedicatedUnknown, |mem| Memory::Dedicated {
                            used: mem.used,
                            total: mem.total,
                        });
                    Gpu {
                        id,
                        name,
                        busy,
                        memory,
                        engines,
                        sensors,
                    }
                })
                .collect(),
        )
    }
}
