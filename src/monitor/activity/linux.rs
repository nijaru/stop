use std::{fs, os::unix::fs::MetadataExt, path::Path};

use super::{CounterReading, Counters, Id, Interface, Statistics};

pub(super) fn disks() -> Option<CounterReading> {
    let devices = fs::read_dir("/sys/block").ok()?;
    let mut rows = Vec::new();
    for entry in devices {
        let entry = entry.ok()?;
        let path = entry.path();
        // Include hardware-backed whole devices, not their partitions or
        // stacked virtual devices (dm, md, loop), which would double count.
        if !path.join("device").try_exists().ok()? {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let id = disk_id(&path)?;
        let stats = fs::read_to_string(path.join("stat")).ok();
        if disk_id(&path) != Some(id) {
            return None;
        }
        rows.push(disk_row(name, id, stats.as_deref().unwrap_or_default()));
    }
    Some(CounterReading::complete(rows))
}

fn disk_id(path: &Path) -> Option<Id> {
    // diskseq is not exported by older kernels. The sysfs directory inode
    // still identifies the kernel object for as long as it stays registered.
    Some(Id(path.metadata().ok()?.ino(), number(path, "diskseq")))
}

fn columns<const N: usize>(values: &str) -> [Option<u64>; N] {
    let mut cols = values.split_ascii_whitespace();
    std::array::from_fn(|_| cols.next()?.parse().ok())
}

fn disk_row(name: String, id: Id, stats: &str) -> Counters {
    let c = columns::<10>(stats);
    // Sectors are always 512 bytes. Kernel times are milliseconds.
    Counters {
        name,
        id,
        incoming: c[2].and_then(|n| n.checked_mul(512)),
        outgoing: c[6].and_then(|n| n.checked_mul(512)),
        stats: Statistics {
            operations: [c[0], c[4]],
            time_ns: [c[3], c[7]].map(|ms| ms?.checked_mul(1_000_000)),
            busy_ms: c[9],
            ..Default::default()
        },
    }
}

fn number(base: &Path, path: &str) -> Option<u64> {
    fs::read_to_string(base.join(path))
        .ok()?
        .trim()
        .parse()
        .ok()
}

pub(super) fn network() -> Option<CounterReading> {
    let stats = fs::read_to_string("/proc/net/dev").ok()?;
    network_counters(&stats, interface)
}

fn network_counters(
    stats: &str,
    interface: impl Fn(&str) -> Option<(u64, bool, Interface)>,
) -> Option<CounterReading> {
    let mut reading = CounterReading::complete(Vec::new());
    for line in stats.lines().skip(2) {
        let (name, values) = line.rsplit_once(':')?;
        let name = name.trim();
        let c = columns::<12>(values);
        // The conventional loopback name works even if sysfs is inherited.
        if name == "lo" {
            continue;
        }
        let Some((id, loopback, mut info)) = interface(name) else {
            // An interface may disappear between /proc/net/dev and the index
            // lookup. Its rate is unknown; other devices still have valid counters.
            reading.incomplete = true;
            continue;
        };
        if !loopback {
            info.errors = [c[2], c[10]];
            info.drops = [c[3], c[11]];
            reading.devices.push(Counters {
                name: name.into(),
                id: Id(id, None),
                incoming: c[0],
                outgoing: c[8],
                stats: Statistics {
                    operations: [c[1], c[9]],
                    interface: info,
                    ..Default::default()
                },
            });
        }
    }
    Some(reading)
}

fn interface(name: &str) -> Option<(u64, bool, Interface)> {
    let name_c = std::ffi::CString::new(name).ok()?;
    // SAFETY: name_c is NUL-terminated. Read the index in the caller's
    // namespace like /proc/net/dev, even when sysfs is inherited.
    let id = u64::from(unsafe { libc::if_nametoindex(name_c.as_ptr()) });
    if id == 0 {
        return None;
    }
    let path = Path::new("/sys/class/net").join(name);
    let mut info = Interface::default();
    let mut loopback = false;
    if number(&path, "ifindex") == Some(id) {
        loopback = number(&path, "type") == Some(772);
        info.mtu = number(&path, "mtu").filter(|&n| n > 0);
        info.mbps = number(&path, "speed").filter(|&n| n > 0 && n < u64::from(u32::MAX));
        info.up = fs::read_to_string(path.join("flags"))
            .ok()
            .and_then(|flags| u64::from_str_radix(flags.trim().strip_prefix("0x")?, 16).ok())
            .map(|flags| flags & libc::IFF_UP as u64 != 0);
        if number(&path, "ifindex") != Some(id) {
            return None;
        }
    }
    Some((id, loopback, info))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::activity::Baseline;
    use std::time::{Duration, Instant};

    #[test]
    fn losing_an_interface_index_does_not_clear_unaffected_baselines() {
        let mut baseline = Baseline::default();
        let now = Instant::now();
        let sample = |bytes, extra| {
            let stats = format!("header\nheader\n eth0: {bytes} 0 0 0 0 0 0 0 {bytes}\n{extra}");
            network_counters(&stats, |name| {
                (name == "eth0").then_some((7, false, Interface::default()))
            })
        };
        let first = baseline.observe(now, sample(100, "")).unwrap();
        let partial = baseline
            .observe(
                now + Duration::from_secs(1),
                sample(200, " veth0: 50 0 0 0 0 0 0 0 50\n"),
            )
            .unwrap();
        assert_eq!(partial.devices.len(), 1);
        assert_eq!(partial.devices[0].key, first.devices[0].key);
        assert_eq!(partial.devices[0].rates.incoming, Some(100.0));
        assert_eq!(partial.total.incoming, None);
        assert_eq!(partial.total.outgoing, None);
        let settled = baseline
            .observe(now + Duration::from_secs(2), sample(400, ""))
            .unwrap();
        assert_eq!(settled.devices[0].key, first.devices[0].key);
        assert_eq!(settled.total.incoming, Some(200.0));
        assert_eq!(settled.total.outgoing, Some(200.0));
    }

    #[test]
    fn parses_kernel_counter_positions() {
        let row = disk_row("sda".into(), Id(1, None), "90 21 3 15 26 71 5 992 1 2 3");
        assert_eq!((row.incoming, row.outgoing), (Some(1536), Some(2560)));
        assert_eq!(row.stats.operations, [Some(90), Some(26)]);
        assert_eq!(row.stats.time_ns, [Some(15_000_000), Some(992_000_000)]);
        assert_eq!(row.stats.busy_ms, Some(2));
        let net = network_counters("h\nh\n eth0: 123456 1 2 3 4 5 6 7 987654 8 9 bad", |_| {
            Some((7, false, Interface::default()))
        })
        .unwrap();
        let row = &net.devices[0];
        assert_eq!((row.incoming, row.outgoing), (Some(123456), Some(987654)));
        assert_eq!(row.stats.operations, [Some(1), Some(8)]);
        assert_eq!(row.stats.interface.errors, [Some(2), Some(9)]);
        assert_eq!(row.stats.interface.drops, [Some(3), None]);
    }
}
