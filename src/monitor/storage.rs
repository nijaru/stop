//! Filesystem capacity and swap are snapshots, not disk I/O counters.

use std::sync::Arc;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "linux")]
pub(super) use linux::{filesystems, memory};
#[cfg(target_os = "macos")]
pub(super) use macos::{filesystems, memory};

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn filesystems() -> Option<Vec<Filesystem>> {
    None
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn memory() -> Memory {
    Memory::default()
}

#[derive(Default)]
pub(super) struct Memory {
    /// Linux MemAvailable or macOS free pages, in bytes. The UI distinguishes them.
    pub available: Option<u64>,
    pub cached: Option<u64>,
    pub pressure_avg10: Option<f32>,
    pub swap: Option<Swap>,
}

#[derive(Clone)]
pub(super) enum Filesystems {
    Unavailable,
    Ready(Arc<[Filesystem]>),
}

impl Filesystems {
    pub fn sample() -> Self {
        let Some(mut rows) = filesystems() else {
            return Self::Unavailable;
        };
        rows.sort_unstable_by(|a, b| {
            let fullness =
                |row: &Filesystem| row.space.as_ref().and_then(|space| space.used_percent);
            fullness(b)
                .cmp(&fullness(a))
                .then_with(|| a.mount.cmp(&b.mount))
        });
        Self::Ready(rows.into())
    }
}

pub(super) struct Filesystem {
    pub mount: String,
    pub space: Option<Space>,
}

pub(super) struct Space {
    pub used: u64,
    pub available: u64,
    pub used_percent: Option<u8>,
}

impl Space {
    #[cfg(any(test, target_os = "linux", target_os = "macos"))]
    fn from_blocks(block_size: u64, blocks: u64, free: u64, available: u64) -> Option<Self> {
        if block_size == 0 || blocks == 0 || available > free {
            return None;
        }
        let used = blocks.checked_sub(free)?;
        // Match df: reserved blocks are not available to ordinary users.
        let usable = used + available;
        let used_percent =
            (usable != 0).then(|| (u128::from(used) * 100).div_ceil(u128::from(usable)) as u8);
        Some(Self {
            used: used.checked_mul(block_size)?,
            available: available.checked_mul(block_size)?,
            used_percent,
        })
    }
}

pub(super) struct Swap {
    pub total: u64,
    pub used: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_excludes_reserved_blocks_from_usable_capacity() {
        let space = Space::from_blocks(4096, 100, 25, 20).unwrap();
        assert_eq!(space.used, (100 - 25) * 4096);
        assert_eq!(space.available, 20 * 4096);
        assert_eq!(space.used_percent, Some(79));
        assert_eq!(
            Space::from_blocks(512, 100, 5, 0).unwrap().used_percent,
            Some(100)
        );
        let reserved = Space::from_blocks(512, 1, 1, 0).unwrap();
        assert_eq!(reserved.available, 0);
        assert_eq!(reserved.used_percent, None);
        assert!(Space::from_blocks(512, 100, 5, 10).is_none());
        assert!(Space::from_blocks(512, 100, 110, 100).is_none());
    }
}
