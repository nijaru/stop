use std::ffi::CStr;
use std::mem::{MaybeUninit, size_of};
use std::ptr::null_mut;

use super::{Filesystem, Space, Swap};

pub(in crate::monitor) fn filesystems() -> Option<Vec<Filesystem>> {
    // Ask for cached mount statistics. Do not make the kernel refresh every
    // filesystem synchronously (a disconnected remote mount can stall that).
    // SAFETY: null with zero length requests only a mount count.
    let count = unsafe { libc::getfsstat(null_mut(), 0, libc::MNT_NOWAIT) };
    let mut slots = usize::try_from(count).ok()?.checked_add(1)?;
    let mut stats = Vec::<MaybeUninit<libc::statfs>>::new();
    for _ in 0..3 {
        let bytes = libc::c_int::try_from(slots.checked_mul(size_of::<libc::statfs>())?).ok()?;
        stats.resize_with(slots, MaybeUninit::uninit);
        // SAFETY: stats owns aligned writable storage for exactly bytes bytes.
        let count = unsafe { libc::getfsstat(stats.as_mut_ptr().cast(), bytes, libc::MNT_NOWAIT) };
        let count = usize::try_from(count).ok()?;
        if count < slots {
            return Some(
                stats[..count]
                    .iter()
                    .filter_map(|stat| {
                        // SAFETY: the successful call initialized count records.
                        filesystem(unsafe { stat.assume_init_ref() })
                    })
                    .collect(),
            );
        }
        // Mounts can be added between the sizing call and the snapshot.
        slots = slots.checked_mul(2)?;
    }
    None
}

fn filesystem(stat: &libc::statfs) -> Option<Filesystem> {
    if stat.f_flags & libc::MNT_LOCAL as u32 == 0 {
        return None;
    }
    let kind = stat.f_fstypename.map(|byte| byte as u8);
    if matches!(
        CStr::from_bytes_until_nul(&kind).ok()?.to_bytes(),
        b"devfs" | b"autofs"
    ) {
        return None;
    }
    let mount = stat.f_mntonname.map(|byte| byte as u8);
    let mount = CStr::from_bytes_until_nul(&mount)
        .ok()?
        .to_string_lossy()
        .into_owned();
    Some(Filesystem {
        mount,
        space: Space::from_blocks(
            stat.f_bsize.into(),
            stat.f_blocks,
            stat.f_bfree,
            stat.f_bavail,
        ),
    })
}

pub(in crate::monitor) fn swap() -> Option<Swap> {
    let mut mib = [libc::CTL_VM, libc::VM_SWAPUSAGE];
    let mut usage = MaybeUninit::<libc::xsw_usage>::uninit();
    let mut bytes = size_of::<libc::xsw_usage>();
    // SAFETY: the MIB selects a read-only value and usage is writable for
    // exactly the declared size. No pointers are retained.
    let status = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            usage.as_mut_ptr().cast(),
            &mut bytes,
            null_mut(),
            0,
        )
    };
    if status != 0 || bytes != size_of::<libc::xsw_usage>() {
        return None;
    }
    // SAFETY: the exact-size successful read initialized the structure.
    let usage = unsafe { usage.assume_init() };
    (usage.xsu_used <= usage.xsu_total).then_some(Swap {
        total: usage.xsu_total,
        used: usage.xsu_used,
    })
}
