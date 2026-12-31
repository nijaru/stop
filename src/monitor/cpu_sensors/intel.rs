use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use super::CpuReadings;

type Device = (Option<u32>, Vec<(u32, i32)>);

pub(super) fn core_temperatures(
    sys: &Path,
    cpus: &CpuReadings,
    devices: Vec<Device>,
) -> Vec<Option<i32>> {
    let unknown = || vec![None; cpus.len()];
    if devices.is_empty() {
        return unknown();
    }

    // coretemp's "Package id" can be a kernel logical die number, not the
    // hardware die_id or physical_package_id. Only join by package when the
    // topology and device labels agree and no socket spans multiple dies.
    let mut packages = HashSet::new();
    let mut dies = HashSet::new();
    let rows: Vec<_> = cpus
        .iter()
        .map(|(name, _)| {
            let cpu = name.strip_prefix("cpu")?.parse::<u32>().ok()?;
            let dir = sys.join(format!("devices/system/cpu/cpu{cpu}/topology"));
            let number = |field: &str| {
                fs::read_to_string(dir.join(field))?
                    .trim()
                    .parse::<u32>()
                    .map_err(std::io::Error::other)
            };
            let package = number("physical_package_id").ok()?;
            let die = match number("die_id") {
                Ok(id) => Some(id),
                Err(e) if e.kind() == ErrorKind::NotFound => None, // older kernels
                Err(_) => return None,
            };
            packages.insert(package);
            dies.insert((package, die));
            Some((package, number("core_id").ok()?))
        })
        .collect();
    if dies.len() != packages.len() || packages.len() != devices.len() {
        return unknown();
    }

    // Older CPUs may have no package sensor. A single unlabelled device is
    // unambiguous only with complete topology and a single observed domain.
    let sole = packages
        .iter()
        .copied()
        .next()
        .filter(|_| devices.len() == 1 && rows.iter().all(Option::is_some));
    let mut sensors = HashMap::new();
    for (label, cores) in devices {
        let Some(package) = label.or(sole) else {
            return unknown();
        };
        if !packages.remove(&package) {
            return unknown(); // duplicate or foreign device
        }
        for (core, temp) in cores {
            sensors
                .entry((package, core))
                .and_modify(|t| *t = None)
                .or_insert(Some(temp));
        }
    }
    // SMT siblings share their physical core's sensor, independent of row order.
    rows.into_iter()
        .map(|key| sensors.get(&key?).copied().flatten())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_die_numbers_are_not_physical_socket_ids() {
        let root = std::env::temp_dir().join(format!("stop-intel-{}", std::process::id()));
        let cpus = vec![("cpu7".into(), None), ("cpu2".into(), None)];
        let topology = |cpu, socket, die| {
            let dir = root.join(format!("devices/system/cpu/cpu{cpu}/topology"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("physical_package_id"), format!("{socket}")).unwrap();
            fs::write(dir.join("die_id"), format!("{die}")).unwrap();
            fs::write(dir.join("core_id"), "4").unwrap();
        };
        topology(7, 0, 3);
        topology(2, 0, 3);
        let read = |devices| core_temperatures(&root, &cpus, devices);
        let a = (Some(0), vec![(4, 62)]);
        let b = (Some(1), vec![(4, 53)]);
        assert_eq!(read(vec![(None, a.1.clone())]), [Some(62); 2]);
        assert_eq!(read(vec![(Some(0), vec![(4, 62), (4, 63)])]), [None; 2]);
        topology(2, 0, 4);
        assert_eq!(read(vec![a.clone(), b.clone()]), [None; 2]);
        assert_eq!(read(vec![a.clone()]), [None; 2]);
        topology(2, 1, 3);
        assert_eq!(read(vec![a.clone(), a.clone()]), [None; 2]);
        assert_eq!(read(vec![b, a]), [Some(62), Some(53)]);
        fs::remove_dir_all(root).unwrap();
    }
}
