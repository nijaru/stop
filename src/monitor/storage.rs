//! Filesystem capacity and swap are snapshots, not disk I/O counters.

use std::sync::Arc;
use std::time::Instant;

use super::activity::Rates;

#[derive(Default)]
pub(super) struct SwapBytes {
    incoming: Option<u64>,
    outgoing: Option<u64>,
}

#[derive(Default)]
pub(super) struct SwapSampler {
    previous: Option<(Instant, SwapBytes)>,
}

impl SwapSampler {
    pub fn update(&mut self, at: Instant, current: SwapBytes) -> Rates {
        let mut rates = Rates::default();
        if let Some((before, previous)) = &self.previous {
            let seconds = at.saturating_duration_since(*before).as_secs_f64();
            if seconds > 0.0 {
                let rate = |new: Option<u64>, old: Option<u64>| {
                    Some(new?.checked_sub(old?)? as f64 / seconds)
                };
                rates.incoming = rate(current.incoming, previous.incoming);
                rates.outgoing = rate(current.outgoing, previous.outgoing);
            }
        }
        self.previous = Some((at, current));
        rates
    }
}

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
pub(super) fn memory() -> (Memory, SwapBytes) {
    Default::default()
}

#[derive(Default)]
pub(super) struct Memory {
    /// Linux MemAvailable or macOS free pages, in bytes. The UI distinguishes them.
    pub available: Option<u64>,
    pub cached: Option<u64>,
    pub pressure_avg10: Option<f32>,
    pub swap: Option<Swap>,
    pub swap_rates: Rates,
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
    pub total: u64,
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
            total: blocks.checked_mul(block_size)?,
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
    fn swap_rates_need_consecutive_counters_per_direction() {
        let mut sampler = SwapSampler::default();
        let start = Instant::now();
        let mut sample = |ms, incoming, outgoing| {
            sampler.update(
                start + std::time::Duration::from_millis(ms),
                SwapBytes { incoming, outgoing },
            )
        };
        assert_eq!(sample(0, Some(10), Some(20)).incoming, None);
        let rates = sample(500, Some(12), Some(1));
        assert_eq!((rates.incoming, rates.outgoing), (Some(4.), None));
        let rates = sample(1000, None, Some(1));
        assert_eq!((rates.incoming, rates.outgoing), (None, Some(0.)));
        assert_eq!(sample(1500, Some(14), Some(3)).incoming, None);
        assert_eq!(sample(1500, Some(15), Some(4)).outgoing, None);
    }

    #[test]
    fn space_excludes_reserved_blocks_from_usable_capacity() {
        let space = Space::from_blocks(4096, 100, 25, 20).unwrap();
        assert_eq!(space.total, 100 * 4096);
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
