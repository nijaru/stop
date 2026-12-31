use nvml_wrapper::{
    Nvml,
    enum_wrappers::device::{Clock, TemperatureSensor},
    error::NvmlError,
};

use super::{Engine, Gpu, Memory, Reading, Telemetry, percent};

use super::{clients, drm};

#[derive(Default)]
pub(super) struct Sampler {
    nvml: Option<Result<Nvml, NvmlError>>,
    previous: Option<clients::Window>,
}

impl Sampler {
    pub(super) fn sample(
        &mut self,
        telemetry: Telemetry,
        data: Option<&stop::collector::Collection>,
    ) -> Reading {
        let nvml = self.nvml.get_or_insert_with(Nvml::init).as_ref().ok();
        let count = nvml.and_then(|api| api.device_count().ok());
        let current = data
            .filter(|_| count.is_some_and(|n| n > 0))
            .and_then(clients::Window::new);
        let previous = std::mem::replace(&mut self.previous, current);
        let window = self.previous.as_ref().zip(data);
        let mut devices = Vec::new();
        if let Some((nvml, count)) = nvml.zip(count) {
            for index in 0..count {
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
                    .filter(|_| telemetry != Telemetry::Off)
                    .map(|gpu| {
                        let mut sensors = super::Sensors {
                            power_mw: gpu.power_usage().ok(),
                            temp_c: gpu.temperature(TemperatureSensor::Gpu).ok(),
                            ..Default::default()
                        };
                        if telemetry == Telemetry::Detail {
                            sensors.limit_mw = gpu.enforced_power_limit().ok();
                            sensors.fan0_percent = gpu.fan_speed(0).ok();
                            sensors.graphics_mhz = gpu.clock_info(Clock::Graphics).ok();
                            sensors.memory_mhz = gpu.clock_info(Clock::Memory).ok();
                        }
                        sensors
                    })
                    .unwrap_or_default();
                let clients = match (device.as_ref(), window) {
                    (Some(device), Some((now, data))) => now.read(device, data, previous.as_ref()),
                    _ => vec![],
                };
                let memory = device
                    .and_then(|gpu| gpu.memory_info().ok())
                    .filter(|mem| mem.total != 0 && mem.used <= mem.total)
                    .map_or(Memory::DedicatedUnknown, |mem| Memory::Dedicated {
                        used: mem.used,
                        total: mem.total,
                    });
                devices.push(Gpu {
                    id,
                    name,
                    busy,
                    memory,
                    engines,
                    sensors,
                    clients,
                });
            }
        }
        let cards = drm::cards(std::path::Path::new("/sys/class/drm"), telemetry);
        if cards.is_none() && count.is_none() {
            return Reading::Unavailable;
        }
        devices.extend(cards.into_iter().flatten());
        Reading::Devices(devices)
    }
}
