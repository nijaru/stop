//! Keep package, control, chiplet and physical-core readings distinct.
use std::{fs, path::Path};

use super::{CpuReadings, Sensors, intel};
use crate::monitor::hwmon::temperature_milli;

fn celsius(milli: i32) -> Option<i32> {
    (-50_000..=150_000)
        .contains(&milli)
        .then(|| (f64::from(milli) / 1000.).round() as i32)
}

// Some zenpower versions prefix labels with the CPU index (e.g. cpu0 Tdie).
fn amd_label(label: &str) -> &str {
    if let Some((cpu, field)) = label.split_once(' ')
        && cpu
            .strip_prefix("cpu")
            .is_some_and(|n| n.parse::<u32>().is_ok())
    {
        return field;
    }
    label
}

fn channels(dir: &Path, intel: bool, details: bool) -> Vec<u32> {
    // These drivers reserve channel 1 (Intel) or 1 and 2 (AMD) for
    // package measurements. Skip even listing per-core files on the overview.
    if !details {
        return if intel { vec![1] } else { vec![1, 2] };
    }
    let Ok(files) = fs::read_dir(dir) else {
        return vec![];
    };
    files
        .flatten()
        .filter_map(|file| {
            file.file_name()
                .to_str()?
                .strip_prefix("temp")?
                .strip_suffix("_label")?
                .parse()
                .ok()
        })
        .collect()
}

pub(super) fn read(sys: &Path, cpus: Option<&CpuReadings>, result: &mut Sensors) {
    let mut devices = Vec::new();
    let mut chiplets = Vec::new();
    let mut amd_devices = 0;
    let hwmon = fs::read_dir(sys.join("class/hwmon"));
    for device in hwmon.into_iter().flatten().filter_map(Result::ok) {
        let Some(index) = device
            .file_name()
            .to_str()
            .and_then(|s| s.strip_prefix("hwmon"))
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        let dir = device.path();
        let Ok(driver) = fs::read_to_string(dir.join("name")) else {
            continue;
        };
        let intel = match driver.trim() {
            "coretemp" => true,
            "k10temp" | "zenpower" => false,
            _ => continue,
        };
        let mut package = None;
        let mut cores = Vec::new();
        for channel in channels(&dir, intel, cpus.is_some()) {
            let stem = format!("temp{channel}");
            let Ok(label) = fs::read_to_string(dir.join(format!("{stem}_label"))) else {
                continue;
            };
            let label = label.trim();
            let input = || temperature_milli(&dir, &stem).and_then(celsius);
            if intel {
                if let Some(id) = label
                    .strip_prefix("Package id ")
                    .and_then(|n| n.parse().ok())
                {
                    package = Some(id);
                    result.temp_c = result.temp_c.max(input());
                } else if cpus.is_some()
                    && let Some(core) = label.strip_prefix("Core ").and_then(|n| n.parse().ok())
                    && let Some(t) = input()
                {
                    cores.push((core, t));
                }
            } else {
                match amd_label(label) {
                    "Tdie" => result.temp_c = result.temp_c.max(input()),
                    "Tctl" => result.tctl_c = result.tctl_c.max(input()),
                    key if cpus.is_some() => {
                        if let Some(id @ 1..=16) =
                            key.strip_prefix("Tccd").and_then(|n| n.parse::<u8>().ok())
                            && let Some(t) = input()
                        {
                            chiplets.push((index, id, t));
                        }
                    }
                    _ => {}
                }
            }
        }
        if intel {
            devices.push((package, cores));
        } else {
            amd_devices += 1;
        }
    }
    if let Some(cpus) = cpus
        && !devices.is_empty()
    {
        result.cores = intel::core_temperatures(sys, cpus, devices);
    }
    chiplets.sort_unstable();
    for (device, id, temp) in chiplets {
        // CCD numbering restarts per device. Never infer a socket or a
        // logical CPU range from hwmon enumeration order.
        let name = if amd_devices > 1 {
            format!("hwmon{device}/CCD{id}")
        } else {
            format!("CCD{id}")
        };
        result.ccds.push((name, temp));
    }
    if cfg!(any(target_arch = "arm", target_arch = "aarch64")) && result.temp_c.is_none() {
        result.temp_c = arm_temperature(sys);
    }
}

// Device-tree CPU zones on BCM27xx, Allwinner, Rockchip and Qualcomm.
// A board, ACPI, SoC or GPU zone is not evidence of CPU temperature.
fn arm_temperature(sys: &Path) -> Option<i32> {
    fs::read_dir(sys.join("class/thermal"))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let dir = entry.path();
            entry
                .file_name()
                .to_str()?
                .strip_prefix("thermal_zone")?
                .parse::<u32>()
                .ok()?;
            let kind = fs::read_to_string(dir.join("type")).ok()?;
            let numbered_cpu = |kind: &str| {
                let ids = kind.strip_prefix("cpu")?.strip_suffix("-thermal")?;
                let mut parts = ids.split('-');
                parts.next()?.parse::<u8>().ok()?;
                if let Some(sensor) = parts.next() {
                    sensor.parse::<u8>().ok()?;
                }
                parts.next().is_none().then_some(())
            };
            match kind.trim() {
                "cpu-thermal" | "cpu_thermal" | "bigcore0-thermal" | "bigcore2-thermal"
                | "littlecore-thermal" => (),
                name => numbered_cpu(name)?,
            }
            celsius(
                fs::read_to_string(dir.join("temp"))
                    .ok()?
                    .trim()
                    .parse()
                    .ok()?,
            )
        })
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(dir: &Path, n: u8, label: &str, milli: i32) {
        fs::write(dir.join(format!("temp{n}_label")), label).unwrap();
        fs::write(dir.join(format!("temp{n}_input")), milli.to_string()).unwrap();
    }

    fn sample(root: &Path, details: bool) -> Sensors {
        let mut result = Sensors::default();
        let cpus = vec![("cpu0".into(), None)];
        read(root, details.then_some(&cpus), &mut result);
        result
    }

    #[test]
    fn amd_separates_control_and_die_and_preserves_sparse_ccd_ids() {
        let root = std::env::temp_dir().join(format!("stop-amd-{}", std::process::id()));
        let dir = root.join("class/hwmon/hwmon7");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("name"), "k10temp\n").unwrap();
        channel(&dir, 1, "Tctl", 81200);
        channel(&dir, 3, "Tccd1", 52400);
        channel(&dir, 4, "Tccd2", 81000);
        fs::write(dir.join("temp4_fault"), "1").unwrap();
        channel(&dir, 18, "Tccd16", 66500);
        channel(&dir, 19, "Tccd17", 70000);
        let overview = sample(&root, false);
        assert_eq!((overview.temp_c, overview.tctl_c), (None, Some(81)));
        assert!(overview.ccds.is_empty());
        channel(&dir, 2, "Tdie", 61000);
        assert_eq!(sample(&root, false).temp_c, Some(61));
        let page = sample(&root, true);
        assert_eq!(page.temp_c, Some(61));
        assert_eq!(page.ccds, [("CCD1".into(), 52), ("CCD16".into(), 67)]);
        assert!(page.cores.is_empty());

        let other = root.join("class/hwmon/hwmon10");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("name"), "zenpower").unwrap();
        channel(&other, 1, "cpu0 Tdie", 73400);
        channel(&other, 2, "cpu0 Tctl", 90400);
        channel(&other, 3, "cpu0 Tccd1", 65000);
        let page = sample(&root, true);
        assert_eq!(page.temp_c, Some(73));
        assert_eq!(
            page.ccds,
            [
                ("hwmon7/CCD1".into(), 52),
                ("hwmon7/CCD16".into(), 67),
                ("hwmon10/CCD1".into(), 65)
            ]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn arm_zones_require_cpu_types_and_valid_millidegrees() {
        let root = std::env::temp_dir().join(format!("stop-arm-{}", std::process::id()));
        let zone = |i, kind, temp| {
            let dir = root.join(format!("class/thermal/thermal_zone{i}"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("type"), kind).unwrap();
            fs::write(dir.join("temp"), temp).unwrap();
        };
        zone(0, "gpu-thermal", "99000");
        zone(1, "acpitz", "94200");
        zone(2, "soc-thermal", "89500");
        zone(3, "cpu-board-thermal", "84100");
        zone(4, "cpu-thermal", "-274000");
        zone(5, "cpu_thermal", "unavailable");
        assert_eq!(arm_temperature(&root), None);
        zone(4, "cpu-thermal\n", "51500\n");
        assert_eq!(arm_temperature(&root), Some(52));
        zone(6, "bigcore2-thermal", "65500");
        zone(7, "cpu7-0-thermal", "70900");
        assert_eq!(arm_temperature(&root), Some(71));
        fs::remove_dir_all(root).unwrap();
    }
}
