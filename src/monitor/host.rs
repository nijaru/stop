use std::time::Duration;

#[derive(Default)]
pub(super) struct Host {
    pub name: Option<String>,
    pub uptime: Option<Duration>,
    pub load: Option<[f64; 3]>,
}

impl Host {
    pub fn sample(name: Option<String>) -> Self {
        Self {
            name,
            uptime: uptime(),
            load: load(),
        }
    }
}

#[cfg(target_os = "linux")]
fn uptime() -> Option<Duration> {
    let raw = std::fs::read_to_string("/proc/uptime").ok()?;
    let seconds = raw.split_once('.')?.0.parse().ok()?;
    Some(Duration::from_secs(seconds))
}

#[cfg(target_os = "macos")]
fn uptime() -> Option<Duration> {
    use std::mem::{MaybeUninit, size_of};
    use std::ptr::null_mut;
    use std::time::{SystemTime, UNIX_EPOCH};

    let mut boot = MaybeUninit::<libc::timeval>::uninit();
    let mut length = size_of::<libc::timeval>();
    let mut mib = [libc::CTL_KERN, libc::KERN_BOOTTIME];
    // SAFETY: the MIB is valid and boot is writable for exactly length bytes.
    let status = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            boot.as_mut_ptr().cast(),
            &mut length,
            null_mut(),
            0,
        )
    };
    if status != 0 || length != size_of::<libc::timeval>() {
        return None;
    }
    // SAFETY: the exact-size successful read initialized boot.
    let boot = unsafe { boot.assume_init() };
    let seconds = u64::try_from(boot.tv_sec)
        .ok()
        .filter(|&seconds| seconds > 0)?;
    let since_epoch = Duration::from_secs(seconds);
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .checked_sub(since_epoch)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn uptime() -> Option<Duration> {
    None
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn load() -> Option<[f64; 3]> {
    let mut load = [0.0_f64; 3];
    // SAFETY: getloadavg writes at most three doubles to the supplied array.
    let count = unsafe { libc::getloadavg(load.as_mut_ptr(), 3) };
    (count == 3 && load.iter().all(|value| value.is_finite() && *value >= 0.0)).then_some(load)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn load() -> Option<[f64; 3]> {
    None
}
