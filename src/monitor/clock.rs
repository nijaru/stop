//! Dashboard history and I/O intervals include suspend. Scheduling still
//! uses std::time::Instant, which can stop during sleep on Linux and macOS.

use std::time::{Duration, Instant};

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn continuous() -> Option<Duration> {
    #[cfg(target_os = "linux")]
    let clock = libc::CLOCK_BOOTTIME;
    #[cfg(target_os = "macos")]
    let clock = libc::CLOCK_MONOTONIC;
    let mut ts = std::mem::MaybeUninit::uninit();
    // SAFETY: ts is writable and clock_gettime initializes it on success.
    let ts = unsafe {
        if libc::clock_gettime(clock, ts.as_mut_ptr()) != 0 {
            return None;
        }
        ts.assume_init()
    };
    Some(Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn continuous() -> Option<Duration> {
    None
}

// Keep the same timeline across clock failures: fall back to the awake
// interval, not the raw Instant, which would lose all previous sleep time.
struct Timeline {
    at: Instant,
    awake: Instant,
    continuous: Option<Duration>,
}

impl Timeline {
    fn advance(&mut self, awake: Instant, continuous: Option<Duration>) -> Instant {
        self.at += continuous
            .zip(self.continuous)
            .and_then(|(now, before)| now.checked_sub(before))
            .unwrap_or_else(|| awake.duration_since(self.awake));
        self.awake = awake;
        self.continuous = continuous;
        self.at
    }
}

// Collector and UI must use the same origin. Never compare these timestamps
// with scheduler deadlines or call Instant::elapsed on them.
pub(super) fn now() -> Instant {
    static CLOCK: std::sync::Mutex<Option<Timeline>> = std::sync::Mutex::new(None);
    let mut clock = CLOCK.lock().unwrap();
    let awake = Instant::now();
    let continuous = continuous();
    clock
        .get_or_insert(Timeline {
            at: awake,
            awake,
            continuous,
        })
        .advance(awake, continuous)
}

#[test]
fn suspend_and_temporary_clock_failure_preserve_elapsed_time() {
    let start = Instant::now();
    let secs = Duration::from_secs;
    let mut clock = Timeline {
        at: start,
        awake: start,
        continuous: Some(secs(10)),
    };
    for (awake, boot, elapsed) in [
        (1, Some(71), 61),
        (2, None, 62),
        (3, Some(73), 63),
        (4, Some(74), 64),
    ] {
        assert_eq!(
            clock.advance(start + secs(awake), boot.map(secs)),
            start + secs(elapsed)
        );
    }
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn native_clock_is_readable() {
    assert!(continuous().is_some());
}
