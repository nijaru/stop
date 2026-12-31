//! Processor identity and telemetry. Expensive per-core reads are CPU-page only.

use super::state::CpuReadings;

#[derive(Clone)]
pub(super) struct CpuInfo {
    pub model: String,
    pub topology: Option<String>,
}

impl CpuInfo {
    pub fn new(brand: &str, logical: usize) -> Self {
        let topology = || {
            let cores = sysinfo::System::physical_core_count()
                .ok()
                .filter(|&n| n > 0 && n <= logical)?;
            Some(if cores == logical {
                format!("{cores} cores")
            } else {
                format!("{cores}C/{logical}T")
            })
        };
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let topology = macos::core_types(logical).or_else(topology);
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        let topology = topology();
        Self {
            model: brand.split_whitespace().collect::<Vec<_>>().join(" "),
            topology,
        }
    }
}

#[derive(Default)]
pub(super) struct Sensors {
    pub info: Option<CpuInfo>,
    pub cpu_mw: Option<u32>,
    pub die: Option<super::DieTemperature>,
    pub performance_mhz: Option<u32>,
    pub efficiency_mhz: Option<u32>,
    pub groups: Option<Groups>,
    pub user_system: Option<(f32, f32)>,
    /// Hottest observed package or die, never substituted for a core sensor.
    pub package: Option<i32>,
    pub package_w: Option<f64>,
    pub system_w: Option<f64>,
    pub power_policy: Option<String>,
    pub thermal: Option<&'static str>,
    pub battery: Option<Battery>,
    pub cores: Vec<Option<i32>>,
    pub mhz: Vec<Option<u32>>,
}

#[derive(Default)]
pub(super) struct Battery {
    pub percent: Option<u8>,
    pub status: Option<&'static str>,
}

#[derive(Clone)]
pub(super) struct Groups {
    pub performance: Vec<usize>,
    pub efficiency: Vec<usize>,
}

impl Groups {
    pub fn detect(_cpus: &CpuReadings) -> Option<Self> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        return macos::groups(_cpus.len());
        #[cfg(target_os = "linux")]
        return linux::groups(_cpus);
        #[cfg(not(any(target_os = "linux", all(target_os = "macos", target_arch = "aarch64"))))]
        None
    }

    #[cfg(any(
        test,
        target_os = "linux",
        all(target_os = "macos", target_arch = "aarch64")
    ))]
    fn split(performance: impl Iterator<Item = bool>) -> Option<Self> {
        let mut groups = Self {
            performance: vec![],
            efficiency: vec![],
        };
        for (i, p) in performance.enumerate() {
            if p {
                groups.performance.push(i)
            } else {
                groups.efficiency.push(i)
            }
        }
        (!groups.performance.is_empty() && !groups.efficiency.is_empty()).then_some(groups)
    }
}

// /proc/stat order: user, nice, system, idle, iowait, irq, softirq, steal.
// Mach has only the first four. Use elapsed ticks, not the requested period.
#[cfg(any(test, target_os = "linux", target_os = "macos"))]
struct Ticks([u64; 8]);

#[cfg(any(test, target_os = "linux", target_os = "macos"))]
impl Ticks {
    fn percentages(&self, next: &Self) -> Option<(f32, f32)> {
        let mut delta = [0.; 8];
        for (i, d) in delta.iter_mut().enumerate() {
            *d = next.0[i].checked_sub(self.0[i])? as f64;
        }
        let total = delta.iter().sum::<f64>();
        (total > 0.).then(|| {
            (
                ((delta[0] + delta[1]) * 100. / total) as f32,
                ((delta[2] + delta[5] + delta[6]) * 100. / total) as f32,
            )
        })
    }
}

#[derive(Default)]
pub(super) struct Sampler {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    ticks: Option<Ticks>,
    #[cfg(target_os = "linux")]
    energy: Option<linux::Energy>,
}

impl Sampler {
    pub fn sample(&mut self, cpus: &CpuReadings) -> Sensors {
        #[cfg(target_os = "linux")]
        let next = linux::ticks();
        #[cfg(target_os = "macos")]
        let next = macos::ticks();
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let mut result = self.read(cpus);
            result.user_system = self
                .ticks
                .as_ref()
                .zip(next.as_ref())
                .and_then(|(a, b)| a.percentages(b));
            self.ticks = next;
            result
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        self.read(cpus)
    }

    fn read(&mut self, _cpus: &CpuReadings) -> Sensors {
        #[cfg(target_os = "linux")]
        {
            let sys = std::path::Path::new("/sys");
            let mut sensors = linux::read(sys, _cpus);
            let next = linux::energy(sys);
            sensors.package_w = self
                .energy
                .as_ref()
                .zip(next.as_ref())
                .and_then(|(before, after)| before.watts(after));
            self.energy = next;
            sensors
        }
        #[cfg(target_os = "macos")]
        {
            macos::read()
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            Sensors::default()
        }
    }
}

#[cfg(target_os = "macos")]
mod macos;

#[cfg(any(target_os = "linux", test))]
mod linux {
    use std::collections::HashMap;
    use std::fs;
    use std::path::Path;

    use super::*;

    use std::time::Instant;

    #[cfg(target_os = "linux")]
    pub(super) fn ticks() -> Option<Ticks> {
        use std::io::{BufRead, BufReader};
        let mut line = String::new();
        BufReader::new(fs::File::open("/proc/stat").ok()?)
            .read_line(&mut line)
            .ok()?;
        parse_ticks(&line)
    }

    fn parse_ticks(line: &str) -> Option<Ticks> {
        let mut fields = line.split_whitespace();
        if fields.next()? != "cpu" {
            return None;
        }
        // guest and guest_nice are already included in user and nice.
        let mut ticks = [0; 8];
        for tick in &mut ticks {
            *tick = fields.next()?.parse().ok()?;
        }
        Some(Ticks(ticks))
    }

    #[cfg(target_os = "linux")]
    pub(super) fn groups(cpus: &CpuReadings) -> Option<Groups> {
        let pmu = Path::new("/sys/bus/event_source/devices");
        classify(
            cpus,
            &fs::read_to_string(pmu.join("cpu_core/cpus")).ok()?,
            &fs::read_to_string(pmu.join("cpu_atom/cpus")).ok()?,
        )
    }

    fn classify(cpus: &CpuReadings, core: &str, atom: &str) -> Option<Groups> {
        let ranges = |list: &str| {
            list.trim()
                .split(',')
                .map(|part| {
                    let (a, b) = part.split_once('-').unwrap_or((part, part));
                    let range = a.parse::<u32>().ok()?..=b.parse().ok()?;
                    (!range.is_empty()).then_some(range)
                })
                .collect::<Option<Vec<_>>>()
        };
        let core = ranges(core)?;
        let atom = ranges(atom)?;
        let classes = cpus
            .iter()
            .map(|(name, _)| {
                let id = name.strip_prefix("cpu")?.parse().ok()?;
                let p = core.iter().any(|r| r.contains(&id));
                (p != atom.iter().any(|r| r.contains(&id))).then_some(p)
            })
            .collect::<Option<Vec<_>>>()?;
        Groups::split(classes.into_iter())
    }

    #[test]
    fn native_intervals_and_hybrid_ids() {
        let a = parse_ticks("cpu 1 2 3 4 5 6 7 8").unwrap();
        let b = parse_ticks("cpu 4 3 4 7 5 7 8 8 3 1").unwrap();
        assert_eq!(a.percentages(&b), Some((40., 30.)));
        assert_eq!(a.percentages(&a), None);
        assert_eq!(b.percentages(&a), None);
        assert!(parse_ticks("cpu 1 2").is_none());
        let cpus = vec![
            ("cpu5".into(), None),
            ("cpu2".into(), None),
            ("cpu7".into(), None),
        ];
        let groups = classify(&cpus, "2,7", "4-6").unwrap();
        assert_eq!(groups.performance, [1, 2]);
        assert_eq!(groups.efficiency, [0]);
        assert!(classify(&cpus, "2,7", "5-7").is_none());
        assert!(classify(&cpus, "2", "5").is_none());
    }

    pub(super) struct Energy {
        at: Instant,
        packages: HashMap<String, u64>,
    }

    impl Energy {
        pub(super) fn watts(&self, next: &Self) -> Option<f64> {
            let seconds = next.at.checked_duration_since(self.at)?.as_secs_f64();
            if seconds == 0.0 || self.packages.len() != next.packages.len() {
                return None;
            }
            // Discard wrap/reset intervals rather than guessing the counter range.
            let uj = self.packages.iter().try_fold(0u64, |sum, (name, before)| {
                sum.checked_add(next.packages.get(name)?.checked_sub(*before)?)
            })?;
            Some(uj as f64 / 1e6 / seconds)
        }
    }

    pub(super) fn energy(sys: &Path) -> Option<Energy> {
        let mut packages = HashMap::new();
        for entry in fs::read_dir(sys.join("class/powercap")).ok()? {
            let path = entry.ok()?.path();
            let Some(id) = path.file_name()?.to_str()?.strip_prefix("intel-rapl:") else {
                continue;
            };
            // Only top-level package zones, never nested cores, DRAM or MMIO duplicates.
            if id.parse::<u32>().is_err() {
                continue;
            }
            let name = fs::read_to_string(path.join("name")).ok()?;
            let name = name.trim();
            if !name.starts_with("package-") {
                continue;
            }
            let uj = fs::read_to_string(path.join("energy_uj"))
                .ok()?
                .trim()
                .parse()
                .ok()?;
            if packages.insert(name.to_owned(), uj).is_some() {
                return None;
            }
        }
        (!packages.is_empty()).then(|| Energy {
            at: super::super::clock::now(),
            packages,
        })
    }

    fn battery(sys: &Path) -> Option<Battery> {
        let mut devices = fs::read_dir(sys.join("class/power_supply"))
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .collect::<Vec<_>>();
        devices.sort();
        devices.into_iter().find_map(|dir| {
            let field = |key: &str| {
                fs::read_to_string(dir.join(key))
                    .ok()
                    .map(|s| s.trim().to_owned())
            };
            if field("type")? != "Battery"
                || field("scope").as_deref() == Some("Device")
                || field("present").as_deref() == Some("0")
            {
                return None;
            }
            Some(Battery {
                percent: field("capacity")
                    .and_then(|n| n.parse().ok())
                    .filter(|n| *n <= 100),
                status: match field("status").as_deref() {
                    Some("Charging") => Some("charging"),
                    Some("Discharging") => Some("discharging"),
                    Some("Not charging") => Some("not charging"),
                    Some("Full") => Some("full"),
                    _ => None,
                },
            })
        })
    }

    fn celsius(dir: &Path, channel: &str) -> Option<i32> {
        let milli = crate::monitor::hwmon::temperature_milli(dir, channel)?;
        (-50_000..=150_000)
            .contains(&milli)
            .then(|| (milli as f64 / 1000.0).round() as i32)
    }

    fn policy_value(path: &Path) -> Option<String> {
        let raw = fs::read_to_string(path).ok()?;
        let value = raw.trim();
        (!value.is_empty()
            && value.len() <= 20
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
        .then(|| value.replace('_', "-"))
    }

    fn power_policy(sys: &Path) -> Option<String> {
        if let Some(profile) = policy_value(&sys.join("firmware/acpi/platform_profile"))
            && profile != "custom"
        {
            return Some(format!("Profile {profile}"));
        }
        // A governor describes the scaling algorithm, not the system profile.
        // In particular, powersave can be paired with a performance-biased EPP.
        let mut policies = Vec::new();
        for entry in fs::read_dir(sys.join("devices/system/cpu/cpufreq")).ok()? {
            let path = entry.ok()?.path();
            if path
                .file_name()?
                .to_str()?
                .strip_prefix("policy")
                .is_some_and(|n| n.parse::<u32>().is_ok())
            {
                policies.push(path);
            }
        }
        let common = |file: &str| {
            let mut values = policies.iter().map(|path| policy_value(&path.join(file)));
            let first = values.next()??;
            let mut mixed = false;
            for value in values {
                mixed |= value? != first;
            }
            Some(if mixed { "mixed".to_owned() } else { first })
        };
        common("energy_performance_preference")
            .map(|epp| format!("EPP {epp}"))
            .or_else(|| common("scaling_governor").map(|gov| format!("Governor {gov}")))
    }

    #[test]
    fn power_policy_distinguishes_firmware_preference_and_governor() {
        let root = std::env::temp_dir().join(format!("stop-policy-{}", std::process::id()));
        let policy = |id| root.join(format!("devices/system/cpu/cpufreq/policy{id}"));
        for id in [0, 4] {
            fs::create_dir_all(policy(id)).unwrap();
            fs::write(policy(id).join("scaling_governor"), "powersave\n").unwrap();
        }
        assert_eq!(power_policy(&root).as_deref(), Some("Governor powersave"));
        for id in [0, 4] {
            fs::write(
                policy(id).join("energy_performance_preference"),
                "balance_performance\n",
            )
            .unwrap();
        }
        assert_eq!(
            power_policy(&root).as_deref(),
            Some("EPP balance-performance")
        );
        fs::write(policy(4).join("energy_performance_preference"), "power").unwrap();
        assert_eq!(power_policy(&root).as_deref(), Some("EPP mixed"));
        let firmware = root.join("firmware/acpi");
        fs::create_dir_all(&firmware).unwrap();
        fs::write(firmware.join("platform_profile"), "balanced\n").unwrap();
        assert_eq!(power_policy(&root).as_deref(), Some("Profile balanced"));
        fs::remove_dir_all(root).unwrap();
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
            battery: battery(sys),
            power_policy: power_policy(sys),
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
                let input = || celsius(&dir, stem);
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
    fn package_energy_requires_continuous_complete_counters() {
        let root = std::env::temp_dir().join(format!("stop-energy-{}", std::process::id()));
        let zone = |id: &str, name: &str, value: &str| {
            let dir = root.join(format!("class/powercap/intel-rapl:{id}"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("name"), name).unwrap();
            fs::write(dir.join("energy_uj"), value).unwrap();
        };
        zone("0", "package-0", "100");
        zone("0:1", "core", "50");
        zone("1", "package-1", "200");
        let first = energy(&root).unwrap();
        assert_eq!(first.packages.len(), 2);
        assert_eq!(first.watts(&first), None);
        zone("0", "package-0", "2000100");
        zone("1", "package-1", "3000200");
        let mut next = energy(&root).unwrap();
        next.at = first.at + std::time::Duration::from_secs(2);
        assert_eq!(first.watts(&next), Some(2.5));
        zone("1", "package-1", "0");
        let mut reset = energy(&root).unwrap();
        reset.at = next.at + std::time::Duration::from_secs(1);
        assert_eq!(next.watts(&reset), None);
        zone("1", "package-1", "invalid");
        assert!(energy(&root).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn battery_ignores_peripherals_and_preserves_unknowns() {
        let root = std::env::temp_dir().join(format!("stop-bat-{}", std::process::id()));
        let dir = root.join("class/power_supply/BAT0");
        fs::create_dir_all(&dir).unwrap();
        for (key, value) in [
            ("type", "Battery"),
            ("scope", "Device"),
            ("capacity", "0"),
            ("status", "Charging"),
        ] {
            fs::write(dir.join(key), value).unwrap();
        }
        assert!(battery(&root).is_none());
        fs::write(dir.join("scope"), "System").unwrap();
        let pack = battery(&root).unwrap();
        assert_eq!(pack.percent, Some(0));
        assert_eq!(pack.status, Some("charging"));
        fs::write(dir.join("capacity"), "101").unwrap();
        fs::write(dir.join("status"), "Unknown").unwrap();
        let pack = battery(&root).unwrap();
        assert_eq!((pack.percent, pack.status), (None, None));
        fs::remove_dir_all(root).unwrap();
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
        let fault = root.join("class/hwmon/hwmon0/temp9_fault");
        for flag in ["1", "bad"] {
            fs::write(&fault, flag).unwrap();
            assert_eq!(read(&root, &cpus).cores, [None, None, Some(63), None]);
        }
        fs::write(fault, "0\n").unwrap();
        assert_eq!(read(&root, &cpus).cores, temps.cores);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(temps.package, Some(72));
        assert_eq!(temps.cores, [Some(51), Some(51), Some(63), None]);
    }
}
