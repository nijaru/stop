use std::ffi::CStr;
use std::mem::{MaybeUninit, size_of};
use std::ptr::{NonNull, null_mut};

use objc2_core_foundation::{CFDictionary, CFString};

use crate::monitor::io_kit::{Entries, IoObject, dictionary_number};

use super::{CounterReading, Counters, Id, Interface, Statistics};

fn named_media(driver: &IoObject) -> Option<(String, IoObject)> {
    driver.children()?.find_map(|media| {
        let name = media.property("BSD Name")?.downcast::<CFString>().ok()?;
        Some((name.to_string(), media))
    })
}

pub(super) fn disks() -> Option<CounterReading> {
    let mut entries = Entries::matching(c"IOBlockStorageDriver")?;
    let mut rows = Vec::new();
    for driver in entries.by_ref() {
        // Only drivers with a named media child represent attached disks; APFS
        // volumes and partitions are not independently summed with the driver.
        let Some((name, media)) = named_media(&driver) else {
            continue;
        };
        // A removable drive can retain its driver and reuse the BSD name
        // across media changes, even when driver counters keep increasing.
        let id = Id(driver.id()?, Some(media.id()?));
        let stats = driver
            .property("Statistics")
            .and_then(|stats| stats.downcast::<CFDictionary>().ok());
        let counter = |key| u64::try_from(dictionary_number(stats.as_deref()?, key)?).ok();
        rows.push(Counters {
            name,
            id,
            incoming: counter("Bytes (Read)"),
            outgoing: counter("Bytes (Write)"),
            stats: Statistics {
                operations: [counter("Operations (Read)"), counter("Operations (Write)")],
                // Overlapping requests prevent inferring wall-clock utilization.
                time_ns: [counter("Total Time (Read)"), counter("Total Time (Write)")],
                ..Default::default()
            },
        });
    }
    entries.valid().then(|| CounterReading::complete(rows))
}

struct InterfaceList(NonNull<libc::if_nameindex>);

impl Drop for InterfaceList {
    fn drop(&mut self) {
        // SAFETY: this is the original non-null allocation from if_nameindex.
        unsafe { libc::if_freenameindex(self.0.as_ptr()) };
    }
}

pub(super) fn network() -> Option<CounterReading> {
    // SAFETY: the call takes no arguments and returns an owned sentinel-ended list.
    let list = InterfaceList(NonNull::new(unsafe { libc::if_nameindex() })?);
    let mut rows = Vec::new();
    for i in 0.. {
        // SAFETY: traversal stops at the sentinel included in this live list.
        let entry = unsafe { &*list.0.as_ptr().add(i) };
        if entry.if_index == 0 || entry.if_name.is_null() {
            break;
        }
        // SAFETY: a non-sentinel name is NUL-terminated and owned by the list.
        let name = unsafe { CStr::from_ptr(entry.if_name) };
        if name == c"lo0" {
            continue;
        }
        let id = Id(u64::from(entry.if_index), None);
        let label = name.to_string_lossy().into_owned();
        let row = match interface_data(entry.if_index, name) {
            Some(data) if data.ifmd_flags & libc::IFF_LOOPBACK as u32 != 0 => continue,
            Some(data) => {
                let d = data.ifmd_data;
                let mut row = Counters::observed(label, id, d.ifi_ibytes, d.ifi_obytes);
                row.stats.operations = [Some(d.ifi_ipackets), Some(d.ifi_opackets)];
                row.stats.interface = Interface {
                    up: Some(data.ifmd_flags & libc::IFF_UP as u32 != 0),
                    mtu: Some(u64::from(d.ifi_mtu)).filter(|&n| n > 0),
                    mbps: Some(d.ifi_baudrate / 1_000_000).filter(|&n| n > 0),
                    errors: [Some(d.ifi_ierrors), Some(d.ifi_oerrors)],
                    drops: [Some(d.ifi_iqdrops), Some(data.ifmd_snd_drops.into())],
                };
                row
            }
            None => Counters::unavailable(label, id),
        };
        rows.push(row);
    }
    Some(CounterReading::complete(rows))
}

fn interface_data(index: u32, name: &CStr) -> Option<libc::ifmibdata> {
    // Use per-interface IFMIB here: the routing list may truncate these counters.
    let mut mib = [
        libc::CTL_NET,
        libc::PF_LINK,
        libc::NETLINK_GENERIC,
        libc::IFMIB_IFDATA,
        i32::try_from(index).ok()?,
        libc::IFDATA_GENERAL,
    ];
    let mut data = MaybeUninit::<libc::ifmibdata>::uninit();
    let mut size = size_of::<libc::ifmibdata>();
    // SAFETY: mib is the exact integer path, size describes writable data,
    // and the null new-value pointer requests a read only.
    let status = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as u32,
            data.as_mut_ptr().cast(),
            &mut size,
            null_mut(),
            0,
        )
    };
    if status != 0 || size != size_of::<libc::ifmibdata>() {
        return None;
    }
    // SAFETY: the successful exact-size read filled a plain C data structure.
    let data = unsafe { data.assume_init() };
    let bytes = data.ifmd_name.map(|byte| byte as u8);
    (CStr::from_bytes_until_nul(&bytes).ok()? == name).then_some(data)
}
