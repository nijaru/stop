use std::{fs, os::unix::fs::MetadataExt, path::Path};

use super::{CounterReading, Counters, Id};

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
        rows.push(match stats.as_deref().and_then(disk_bytes) {
            Some((read, written)) => Counters::observed(name, id, read, written),
            None => Counters::unavailable(name, id),
        });
    }
    Some(CounterReading::complete(rows))
}

fn disk_id(path: &Path) -> Option<Id> {
    // diskseq is not exported by older kernels. The sysfs directory inode
    // still identifies the kernel object for as long as it stays registered.
    Some(Id(path.metadata().ok()?.ino(), number(path, "diskseq")))
}

fn disk_bytes(stats: &str) -> Option<(u64, u64)> {
    // Linux reports sectors here in 512-byte units, regardless of block size.
    let mut cols = stats.split_ascii_whitespace();
    let read = cols.nth(2)?.parse::<u64>().ok()?.checked_mul(512)?;
    let written = cols.nth(3)?.parse::<u64>().ok()?.checked_mul(512)?;
    Some((read, written))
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
    interface: impl Fn(&str) -> Option<(u64, bool)>,
) -> Option<CounterReading> {
    let mut reading = CounterReading::complete(Vec::new());
    for line in stats.lines().skip(2) {
        let NetEntry {
            name,
            incoming,
            outgoing,
        } = net_entry(line)?;
        // The conventional loopback name works even if sysfs is inherited.
        if name == "lo" {
            continue;
        }
        let Some((id, loopback)) = interface(name) else {
            // An interface may disappear between /proc/net/dev and the index
            // lookup. Its rate is unknown; other devices still have valid counters.
            reading.incomplete = true;
            continue;
        };
        if !loopback {
            reading.devices.push(Counters {
                name: name.into(),
                id: Id(id, None),
                incoming,
                outgoing,
            });
        }
    }
    Some(reading)
}

fn interface(name: &str) -> Option<(u64, bool)> {
    let name_c = std::ffi::CString::new(name).ok()?;
    // SAFETY: name_c is NUL-terminated. Read the index in the caller's
    // namespace like /proc/net/dev, even when sysfs is inherited.
    let id = u64::from(unsafe { libc::if_nametoindex(name_c.as_ptr()) });
    if id == 0 {
        return None;
    }
    // Only use the type from sysfs if the corresponding index matches.
    let path = Path::new("/sys/class/net").join(name);
    let loopback = number(&path, "ifindex") == Some(id) && number(&path, "type") == Some(772);
    Some((id, loopback))
}

#[derive(Debug, PartialEq, Eq)]
struct NetEntry<'a> {
    name: &'a str,
    incoming: Option<u64>,
    outgoing: Option<u64>,
}

fn net_entry(line: &str) -> Option<NetEntry<'_>> {
    let (name, values) = line.rsplit_once(':')?;
    let mut cols = values.split_ascii_whitespace();
    Some(NetEntry {
        name: name.trim(),
        incoming: cols.next().and_then(|v| v.parse().ok()),
        outgoing: cols.nth(7).and_then(|v| v.parse().ok()),
    })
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
            network_counters(&stats, |name| (name == "eth0").then_some((7, false)))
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
        assert_eq!(
            disk_bytes("90 21 3 15 26 71 5 992 1 2 3"),
            Some((1536, 2560))
        );
        assert_eq!(disk_bytes("90 21 3 15 26 71"), None);
        assert_eq!(
            net_entry("  eth0: 123456 1 2 3 4 5 6 7 987654 8 9 10 11 12 13 14"),
            Some(NetEntry {
                name: "eth0",
                incoming: Some(123456),
                outgoing: Some(987654)
            })
        );
    }
}
