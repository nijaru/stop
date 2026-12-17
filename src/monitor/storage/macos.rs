use std::ffi::CStr;
use std::mem::{MaybeUninit, size_of};
use std::ptr::null_mut;

use super::{Filesystem, Memory, Space, Swap, SwapBytes};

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

pub(in crate::monitor) fn memory() -> (Memory, SwapBytes) {
    let mut counters = SwapBytes::default();
    // Keep one host send right for the process lifetime, not one per sample.
    static HOST: std::sync::LazyLock<libc::mach_port_t> = std::sync::LazyLock::new(|| {
        // SAFETY: returns the calling task's host port; no arguments.
        #[expect(deprecated, reason = "libc exposes the same system call as mach2")]
        unsafe {
            libc::mach_host_self()
        }
    });
    let mut stats = MaybeUninit::<libc::vm_statistics64>::zeroed();
    let mut count = libc::HOST_VM_INFO64_COUNT;
    let mut memory = Memory {
        swap: swap(),
        ..Memory::default()
    };
    // SAFETY: the flavor, aligned destination and word count describe the same
    // VM statistics structure. sysconf takes only the page size selector.
    let (status, size) = unsafe {
        (
            libc::host_statistics64(
                *HOST,
                libc::HOST_VM_INFO64,
                stats.as_mut_ptr().cast(),
                &mut count,
            ),
            libc::sysconf(libc::_SC_PAGESIZE),
        )
    };
    // Older kernels omit fields appended in newer SDKs. Require only the
    // prefix through external_page_count; Mach reports integer-sized words.
    let required = std::mem::offset_of!(libc::vm_statistics64, external_page_count)
        + size_of::<libc::natural_t>();
    if status == libc::KERN_SUCCESS
        && count as usize * size_of::<libc::integer_t>() >= required
        && size > 0
    {
        // SAFETY: the kernel wrote the fields we read. The remaining integer
        // fields were zero-initialized and are not interpreted as observations.
        let stats = unsafe { stats.assume_init() };
        let bytes = |pages: u32| u64::from(pages).checked_mul(size as u64);
        memory.available = free_pages(stats.free_count, stats.speculative_count).and_then(bytes);
        memory.cached = bytes(stats.external_page_count);
        // Both swap counters precede external_page_count in VM_INFO64.
        counters.incoming = stats.swapins.checked_mul(size as u64);
        counters.outgoing = stats.swapouts.checked_mul(size as u64);
    }
    (memory, counters)
}

// Mach includes speculative read-ahead in free_count. Match vm_stat's
// “Pages free”, which reports those pages separately.
fn free_pages(free: u32, speculative: u32) -> Option<u32> {
    free.checked_sub(speculative)
}

#[test]
fn free_excludes_speculative_pages_without_masking_inconsistent_counts() {
    assert_eq!(free_pages(4_284_611, 713_403), Some(3_571_208));
    assert_eq!(free_pages(42, 42), Some(0));
    assert_eq!(free_pages(41, 42), None);
}

fn swap() -> Option<Swap> {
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
