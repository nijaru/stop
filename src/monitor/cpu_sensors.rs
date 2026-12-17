//! Current CPU clocks and temperatures, sampled only while the CPU page is open.

use super::state::CpuReadings;

#[derive(Default)]
pub(super) struct Sensors {
    /// Hottest observed package or die, never substituted for a core sensor.
    pub package: Option<i32>,
    pub cores: Vec<Option<i32>>,
    pub mhz: Vec<Option<u32>>,
}

#[cfg(not(target_os = "linux"))]
pub(super) fn sample(_: &CpuReadings) -> Sensors {
    Sensors::default()
}

#[cfg(target_os = "linux")]
pub(super) fn sample(cpus: &CpuReadings) -> Sensors {
    linux::read(std::path::Path::new("/sys"), cpus)
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::fs;
    use std::path::Path;

    use super::*;

    fn celsius(path: &Path) -> Option<i32> {
        let milli = fs::read_to_string(path).ok()?.trim().parse::<i32>().ok()?;
        (-50_000..=150_000)
            .contains(&milli)
            .then(|| (milli as f64 / 1000.0).round() as i32)
    }

    pub(super) fn read(sys: &Path, cpus: &CpuReadings) -> Sensors {
        let mhz = cpus
            .iter()
            .map(|(name, _)| {
                let id = name.strip_prefix("cpu")?.parse::<u32>().ok()?;
                let path = sys.join(format!(
                    "devices/system/cpu/cpu{id}/cpufreq/scaling_cur_freq"
                ));
                let khz = fs::read_to_string(path).ok()?.trim().parse::<u32>().ok()?;
                (1_000..10_000_000).contains(&khz).then_some(khz / 1000)
            })
            .collect();
        let mut result = Sensors {
            mhz,
            ..Default::default()
        };
        let mut sensors = HashMap::new();
        let Ok(devices) = fs::read_dir(sys.join("class/hwmon")) else {
            return result;
        };
        for device in devices.flatten() {
            let dir = device.path();
            let Ok(driver) = fs::read_to_string(dir.join("name")) else {
                continue;
            };
            let intel = match driver.trim() {
                "coretemp" => true,
                "k10temp" | "zenpower" => false,
                _ => continue,
            };
            let Ok(files) = fs::read_dir(&dir) else {
                continue;
            };
            let mut package = None;
            let mut cores = Vec::new();
            for file in files.flatten() {
                let name = file.file_name();
                let Some(stem) = name
                    .to_str()
                    .and_then(|n| n.strip_suffix("_label"))
                    .filter(|n| n.starts_with("temp"))
                else {
                    continue;
                };
                let Ok(label) = fs::read_to_string(file.path()) else {
                    continue;
                };
                let label = label.trim();
                let input = || celsius(&dir.join(format!("{stem}_input")));
                if intel
                    && let Some(core) = label
                        .strip_prefix("Core ")
                        .and_then(|id| id.parse::<u32>().ok())
                {
                    if let Some(temp) = input() {
                        cores.push((core, temp));
                    }
                } else if intel
                    && let Some(id) = label
                        .strip_prefix("Package id ")
                        .and_then(|id| id.parse::<u32>().ok())
                {
                    package = Some(id);
                    result.package = result.package.max(input());
                } else if !intel && label == "Tdie" {
                    result.package = result.package.max(input());
                }
            }
            if let Some(id) = package {
                sensors.extend(cores.into_iter().map(|(core, temp)| ((id, core), temp)));
            }
        }
        if !sensors.is_empty() {
            // SMT siblings share one physical sensor. Core IDs can repeat on
            // different sockets and need not match the logical CPU numbers.
            result.cores = cpus
                .iter()
                .map(|(name, _)| {
                    let id = name.strip_prefix("cpu")?.parse::<u32>().ok()?;
                    let topology = sys.join(format!("devices/system/cpu/cpu{id}/topology"));
                    let number = |field: &str| {
                        fs::read_to_string(topology.join(field))
                            .ok()?
                            .trim()
                            .parse::<u32>()
                            .ok()
                    };
                    sensors
                        .get(&(number("physical_package_id")?, number("core_id")?))
                        .copied()
                })
                .collect();
        }
        result
    }

    #[test]
    fn topology_maps_siblings_and_separates_sockets() {
        let root = std::env::temp_dir().join(format!("stop-thermal-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let clocks = root.join("devices/system/cpu/cpu2/cpufreq");
        fs::create_dir_all(&clocks).unwrap();
        fs::write(clocks.join("scaling_cur_freq"), "3750123\n").unwrap();
        let cpus = (0..4).map(|i| (format!("cpu{i}"), None)).collect();
        assert_eq!(read(&root, &cpus).mhz, [None, None, Some(3750), None]);
        for socket in 0..2 {
            let dir = root.join(format!("class/hwmon/hwmon{socket}"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("name"), "coretemp\n").unwrap();
            fs::write(dir.join("temp1_label"), format!("Package id {socket}")).unwrap();
            fs::write(dir.join("temp1_input"), "72000").unwrap();
            fs::write(dir.join("temp9_label"), "Core 7").unwrap();
            fs::write(
                dir.join("temp9_input"),
                if socket == 0 { "51000" } else { "62500" },
            )
            .unwrap();
        }
        for cpu in 0..3 {
            let dir = root.join(format!("devices/system/cpu/cpu{cpu}/topology"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("core_id"), "7").unwrap();
            fs::write(dir.join("physical_package_id"), (cpu / 2).to_string()).unwrap();
        }
        let temps = read(&root, &cpus);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(temps.package, Some(72));
        assert_eq!(temps.cores, [Some(51), Some(51), Some(63), None]);
    }
}
