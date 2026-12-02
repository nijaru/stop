use std::{fs, os::unix::fs::MetadataExt, path::Path};

use super::{Counters, Id};

pub(super) fn disks() -> Option<Vec<Counters>> {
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
    Some(rows)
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

pub(super) fn network() -> Option<Vec<Counters>> {
    let stats = fs::read_to_string("/proc/net/dev").ok()?;
    let mut rows = Vec::new();
    for line in stats.lines().skip(2) {
        let NetEntry {
            name,
            incoming,
            outgoing,
        } = net_entry(line)?;
        let path = Path::new("/sys/class/net").join(name);
        let name_c = std::ffi::CString::new(name).ok()?;
        // SAFETY: the string is valid and NUL-terminated. Read the index in
        // the caller's namespace, like /proc/net/dev (sysfs can be inherited).
        let id = u64::from(unsafe { libc::if_nametoindex(name_c.as_ptr()) });
        if id == 0 {
            return None;
        }
        // `/sys` may come from a different network namespace. A matching
        // interface index lets us use its type; `lo` is the conventional
        // Linux fallback when the corresponding sysfs entry isn't visible.
        let loopback = name == "lo"
            || (number(&path, "ifindex") == Some(id) && number(&path, "type") == Some(772));
        if !loopback {
            rows.push(Counters {
                name: name.into(),
                id: Id(id, None),
                incoming,
                outgoing,
            });
        }
    }
    Some(rows)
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
