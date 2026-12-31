use super::{Gpu, Memory, Sensors, Telemetry, percent};
use std::{fs, os::unix::fs::MetadataExt, path::Path};

// Card numbers and even PCI slots can be reused after hot unplug.
fn device_id(path: &Path) -> Option<(u64, u64)> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.dev(), metadata.ino()))
}

fn number<T: std::str::FromStr>(path: impl AsRef<Path>) -> Option<T> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

pub(super) fn cards(root: &Path, telemetry: Telemetry) -> Option<Vec<Gpu>> {
    let mut cards = Vec::new();
    for entry in fs::read_dir(root).ok()?.flatten() {
        let Some(index) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.strip_prefix("card")?.parse::<u32>().ok())
        else {
            continue;
        };
        let card = entry.path();
        let Ok(dev) = card.join("device").canonicalize() else {
            continue;
        };
        let Some(identity) = device_id(&dev) else {
            continue;
        };
        let Ok(vendor) = fs::read_to_string(dev.join("vendor")) else {
            continue;
        };
        let brand = match vendor.trim() {
            "0x1002" => "AMD",
            "0x8086" => "Intel",
            _ => continue,
        };
        let busy = number(dev.join("gpu_busy_percent")).and_then(percent);
        let memory = match (
            number(dev.join("mem_info_vram_used")),
            number(dev.join("mem_info_vram_total")),
        ) {
            (Some(used), Some(total)) if total > 0 && used <= total => {
                Memory::Dedicated { used, total }
            }
            _ => Memory::DedicatedUnknown,
        };
        let mut sensors = Sensors::default();
        if telemetry == Telemetry::Detail {
            sensors.graphics_mhz = number(card.join("gt_act_freq_mhz"))
                .or_else(|| number(card.join("gt/gt0/rps_act_freq_mhz")))
                .or_else(|| number(dev.join("tile0/gt0/freq0/act_freq")));
        }
        if telemetry != Telemetry::Off
            && let Ok(nodes) = fs::read_dir(dev.join("hwmon"))
        {
            for node in nodes.flatten() {
                let path = node.path();
                // Channel numbers are driver-specific, not generic GPU labels.
                let Ok(driver) = fs::read_to_string(path.join("name")) else {
                    continue;
                };
                if !matches!(
                    (brand, driver.trim()),
                    ("AMD", "amdgpu" | "radeon") | ("Intel", "i915" | "xe")
                ) {
                    continue;
                }
                let scaled =
                    |name: &str, scale| u32::try_from(number::<u64>(path.join(name))? / scale).ok();
                sensors.temp_c = sensors.temp_c.or_else(|| {
                    let milli = crate::monitor::hwmon::temperature_milli(&path, "temp1")?;
                    Some(u32::try_from(milli).ok()? / 1000)
                });
                sensors.power_mw = sensors
                    .power_mw
                    .or_else(|| scaled("power1_average", 1000))
                    .or_else(|| scaled("power1_input", 1000));
                if telemetry == Telemetry::Detail {
                    sensors.limit_mw = sensors.limit_mw.or_else(|| scaled("power1_cap", 1000));
                    sensors.graphics_mhz = sensors
                        .graphics_mhz
                        .or_else(|| scaled("freq1_input", 1_000_000));
                    sensors.memory_mhz = sensors
                        .memory_mhz
                        .or_else(|| scaled("freq2_input", 1_000_000));
                }
            }
        }
        if device_id(&card.join("device")) != Some(identity) {
            continue;
        }
        let gpu = Gpu {
            id: dev
                .to_str()
                .map(|path| format!("drm:{path}:{brand}:{}:{}", identity.0, identity.1)),
            name: format!("{brand} GPU (card{index})"),
            busy,
            memory,
            sensors,
            engines: vec![],
            clients: vec![],
        };
        cards.push((index, gpu));
    }
    cards.sort_by_key(|(index, _)| *index);
    Some(cards.into_iter().map(|(_, gpu)| gpu).collect())
}

#[test]
fn mixed_drm_cards_skip_connectors_and_preserve_unknowns() {
    let root = std::env::temp_dir().join(format!("stop-drm-{}", std::process::id()));
    for (card, vendor) in [
        ("card0", "0x1002"),
        ("card1", "0x8086"),
        ("card2", "0x10de"),
        ("card0-DP-1", "0x1002"),
    ] {
        let dev = root.join(card).join("device");
        fs::create_dir_all(&dev).unwrap();
        fs::write(dev.join("vendor"), vendor).unwrap();
    }
    for (file, value) in [
        ("card0/device/gpu_busy_percent", "0"),
        ("card0/device/mem_info_vram_used", "1"),
        ("card0/device/mem_info_vram_total", "2"),
        ("card1/device/gpu_busy_percent", "101"),
        ("card1/gt_act_freq_mhz", "850"),
    ] {
        fs::write(root.join(file), value).unwrap();
    }
    let hwmon = root.join("card0/device/hwmon/hwmon0");
    fs::create_dir_all(&hwmon).unwrap();
    for (key, value) in [
        ("name", "amdgpu\n"),
        ("temp1_input", "54000"),
        ("power1_average", "123456000"),
        ("power1_cap", "200000000"),
        ("freq1_input", "1500000000"),
        ("freq2_input", "900000000"),
    ] {
        fs::write(hwmon.join(key), value).unwrap();
    }
    let summary = cards(&root, Telemetry::Summary).unwrap();
    assert_eq!(summary[0].sensors.temp_c, Some(54));
    assert_eq!(summary[0].sensors.power_mw, Some(123456));
    assert_eq!(summary[0].sensors.limit_mw, None);
    assert_eq!(summary[1].sensors.graphics_mhz, None);
    let devices = cards(&root, Telemetry::Detail).unwrap();
    let sensors = &devices[0].sensors;
    assert_eq!(sensors.temp_c, Some(54));
    assert_eq!(sensors.power_mw, Some(123456));
    assert_eq!(sensors.limit_mw, Some(200000));
    assert_eq!(sensors.graphics_mhz, Some(1500));
    assert_eq!(sensors.memory_mhz, Some(900));
    fs::write(hwmon.join("temp1_fault"), "1\n").unwrap();
    let faulted = cards(&root, Telemetry::Detail).unwrap();
    assert_eq!(faulted[0].sensors.temp_c, None);
    assert_eq!(faulted[0].sensors.power_mw, Some(123456));
    fs::write(hwmon.join("name"), "unrelated").unwrap();
    assert_eq!(
        cards(&root, Telemetry::Detail).unwrap()[0].sensors.power_mw,
        None
    );
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].busy, Some(0));
    assert!(matches!(
        devices[0].memory,
        Memory::Dedicated { used: 1, total: 2 }
    ));
    assert_eq!(devices[1].busy, None);
    assert!(matches!(devices[1].memory, Memory::DedicatedUnknown));
    assert_eq!(devices[1].sensors.graphics_mhz, Some(850));
    assert_eq!(
        cards(&root, Telemetry::Off).unwrap()[1]
            .sensors
            .graphics_mhz,
        None
    );
    let slot = root.join("card0/device");
    fs::rename(&slot, root.join("removed")).unwrap();
    fs::create_dir(&slot).unwrap();
    fs::write(slot.join("vendor"), "0x1002").unwrap();
    let replaced = cards(&root, Telemetry::Off).unwrap();
    assert_ne!(devices[0].id, replaced[0].id);
    assert_eq!(devices[1].id, replaced[1].id);
    fs::remove_dir_all(root).unwrap();
}
