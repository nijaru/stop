use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd;
use std::os::unix::{ffi::OsStrExt, fs::OpenOptionsExt};

use super::{Filesystem, Memory, Space, Swap, SwapBytes};

pub(in crate::monitor) fn filesystems() -> Option<Vec<Filesystem>> {
    let mounts = fs::read("/proc/self/mountinfo").ok()?;
    Some(
        mounts
            .split(|&b| b == b'\n')
            .filter_map(filesystem)
            .collect(),
    )
}

fn filesystem(line: &[u8]) -> Option<Filesystem> {
    let (id, mount, kind) = mount_fields(line)?;
    // Only probe known local storage, including container roots. In
    // particular, do not stat network, FUSE, autofs, or kernel mounts.
    if !matches!(
        kind,
        b"apfs"
            | b"bcachefs"
            | b"btrfs"
            | b"exfat"
            | b"ext2"
            | b"ext3"
            | b"ext4"
            | b"f2fs"
            | b"hfs"
            | b"hfsplus"
            | b"jfs"
            | b"msdos"
            | b"ntfs3"
            | b"overlay"
            | b"reiserfs"
            | b"udf"
            | b"vfat"
            | b"xfs"
            | b"zfs"
    ) {
        return None;
    }
    let mount = unescape_mount(mount);
    let path = OsStr::from_bytes(&mount);
    Some(Filesystem {
        mount: path.to_string_lossy().into_owned(),
        space: mount_space(path, id).ok()?,
    })
}

fn mount_fields(line: &[u8]) -> Option<(&str, &[u8], &[u8])> {
    let mut fields = line.split(|&b| b == b' ');
    let id = std::str::from_utf8(fields.next()?).ok()?;
    let mount = fields.nth(3)?;
    fields.find(|&field| field == b"-")?;
    Some((id, mount, fields.next()?))
}

fn unescape_mount(path: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    if !path.contains(&b'\\') {
        return path.into();
    }
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path;
    while let Some((&byte, tail)) = rest.split_first() {
        let escape = match tail.get(..3).filter(|_| byte == b'\\') {
            Some(b"040") => Some(b' '),
            Some(b"011") => Some(b'\t'),
            Some(b"012") => Some(b'\n'),
            Some(b"134") => Some(b'\\'),
            _ => None,
        };
        bytes.push(escape.unwrap_or(byte));
        rest = if escape.is_some() { &tail[3..] } else { tail };
    }
    bytes.into()
}

// The mount may have disappeared, been covered, or been a file bind mount.
struct NotDirectoryMount;

fn mount_space(path: &OsStr, id: &str) -> Result<Option<Space>, NotDirectoryMount> {
    // Pin the mount before asking for capacity. Do not probe a replacement
    // path: it might be a remote filesystem that we deliberately skip.
    let fd = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
    {
        Ok(fd) => fd,
        Err(err) if matches!(err.raw_os_error(), Some(libc::ENOENT | libc::ENOTDIR)) => {
            return Err(NotDirectoryMount);
        }
        Err(_) => return Ok(None),
    };
    let info = match fs::read_to_string(format!("/proc/self/fdinfo/{}", fd.as_raw_fd())) {
        Ok(info) => info,
        Err(_) => return Ok(None),
    };
    let Some(observed) = info.lines().find_map(|line| line.strip_prefix("mnt_id:")) else {
        return Ok(None);
    };
    if observed.trim_ascii() != id {
        return Err(NotDirectoryMount);
    }
    let mut stat = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: fd is live and stat is writable for the native structure.
    if unsafe { libc::fstatvfs(fd.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Ok(None);
    }
    // SAFETY: fstatvfs succeeded and initialized the structure.
    let stat = unsafe { stat.assume_init() };
    // Native filesystem field widths vary across Linux targets.
    #[allow(clippy::useless_conversion)]
    let space = Space::from_blocks(
        stat.f_frsize.into(),
        stat.f_blocks.into(),
        stat.f_bfree.into(),
        stat.f_bavail.into(),
    );
    Ok(space)
}

pub(in crate::monitor) fn memory() -> (Memory, SwapBytes) {
    let mut memory = fs::read_to_string("/proc/meminfo")
        .map_or_else(|_| Memory::default(), |info| parse_memory(&info));
    memory.pressure_avg10 = fs::read_to_string("/proc/pressure/memory")
        .ok()
        .and_then(|raw| pressure(&raw));
    // SAFETY: sysconf takes only the page size selector.
    let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let counters = fs::read_to_string("/proc/vmstat")
        .map(|raw| swap_bytes(&raw, size))
        .unwrap_or_default();
    (memory, counters)
}

fn swap_bytes(raw: &str, size: libc::c_long) -> SwapBytes {
    let bytes = |key| {
        let line = raw
            .lines()
            .find(|line| line.split_whitespace().next() == Some(key))?;
        let mut fields = line.split_whitespace();
        let pages = fields.nth(1)?.parse::<u64>().ok()?;
        (size > 0 && fields.next().is_none()).then_some(())?;
        pages.checked_mul(size as u64)
    };
    SwapBytes {
        incoming: bytes("pswpin"),
        outgoing: bytes("pswpout"),
    }
}

fn pressure(raw: &str) -> Option<f32> {
    let some = raw.lines().find_map(|line| line.strip_prefix("some "))?;
    let value = some
        .split_ascii_whitespace()
        .find_map(|s| s.strip_prefix("avg10="))?
        .parse()
        .ok()?;
    (0.0..=100.0).contains(&value).then_some(value)
}

#[test]
fn pressure_requires_valid_some_avg10() {
    assert_eq!(
        pressure("full avg10=1.0\nsome avg60=2.0 avg10=0.00"),
        Some(0.0)
    );
    for bad in [
        "full avg10=1",
        "some avg100=10",
        "some avg10=NaN",
        "some avg10=101",
    ] {
        assert_eq!(pressure(bad), None);
    }
}

fn parse_memory(info: &str) -> Memory {
    let bytes = |key: &str| {
        let mut fields = info
            .lines()
            .find_map(|line| line.strip_prefix(key))?
            .split_ascii_whitespace();
        let kib = fields.next()?.parse::<u64>().ok()?;
        if fields.next()? != "kB" || fields.next().is_some() {
            return None;
        }
        kib.checked_mul(1024)
    };
    let swap = bytes("SwapTotal:").and_then(|total| {
        Some(Swap {
            total,
            used: total.checked_sub(bytes("SwapFree:")?)?,
        })
    });
    Memory {
        available: bytes("MemAvailable:"),
        cached: bytes("Cached:"),
        swap,
        ..Memory::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mountinfo_keeps_the_visible_mount_path_and_id() {
        let line = b"57 21 8:1 /subvol /media/a\\040b\\134c rw shared:2 - ext4 /dev/sda1 rw";
        let (id, mount, kind) = mount_fields(line).unwrap();
        assert_eq!(unescape_mount(mount).as_ref(), b"/media/a b\\c");
        assert_eq!((id, kind), ("57", b"ext4".as_slice()));
        let remote = b"57 21 0:39 / /mnt/dead rw - nfs4 remote:/data rw";
        assert!(filesystem(remote).is_none());
    }

    #[test]
    fn vmstat_uses_swap_pages_not_general_paging() {
        let raw = "pgpgin 42\npswpout 0\npswpin 3\n";
        let bytes = swap_bytes(raw, 16384);
        assert_eq!((bytes.incoming, bytes.outgoing), (Some(49152), Some(0)));
        assert_eq!(swap_bytes(raw, -1).incoming, None);
        let bad = swap_bytes("pswpin ?\npswpout 18446744073709551615", 4096);
        assert_eq!((bad.incoming, bad.outgoing), (None, None));
        assert_eq!(swap_bytes("pgpgin 4", 4096).incoming, None);
    }

    #[test]
    fn swap_distinguishes_zero_from_missing_or_invalid() {
        let partial = parse_memory("MemAvailable: 42 kB\nCached: 9 kB\nSwapCached: 3 kB\n");
        assert_eq!(partial.available, Some(42 * 1024));
        assert_eq!(partial.cached, Some(9 * 1024));
        assert!(partial.swap.is_none());
        let parse_swap = |info: &str| parse_memory(info).swap;
        let enabled = parse_swap("SwapFree:  3 kB\nSwapTotal: 4 kB\n").unwrap();
        assert_eq!((enabled.used, enabled.total), (1024, 4096));
        let disabled = parse_swap("SwapTotal: 0 kB\nSwapFree: 0 kB\n").unwrap();
        assert_eq!((disabled.used, disabled.total), (0, 0));
        assert!(parse_swap("SwapTotal: 0 kB\n").is_none());
        assert!(parse_swap("SwapTotal: 0 kB\nSwapFree: 1 kB\n").is_none());
    }
}
