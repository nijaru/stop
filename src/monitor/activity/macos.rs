use std::ffi::CStr;
use std::mem::{MaybeUninit, size_of};
use std::ptr::{NonNull, null_mut};

use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_io_kit::{
    IOIteratorIsValid, IOIteratorNext, IOObjectRelease, IORegistryEntryCreateCFProperty,
    IORegistryEntryGetChildIterator, IORegistryEntryGetRegistryEntryID,
    IOServiceGetMatchingServices, IOServiceMatching, io_object_t, kIOServicePlane,
};

use super::{CounterReading, Counters, Id};

struct IoObject(io_object_t);

impl IoObject {
    fn new(handle: io_object_t) -> Option<Self> {
        (handle != 0).then(|| Self(handle))
    }

    fn property(&self, name: &'static str) -> Option<CFRetained<CFType>> {
        let key = CFString::from_static_str(name);
        // SAFETY: self owns an open registry entry, and key lives through the call.
        unsafe { IORegistryEntryCreateCFProperty(self.0, Some(&key), None, 0) }
    }

    fn bsd_name(&self) -> Option<String> {
        let mut children = 0;
        // SAFETY: self is a live registry entry, the plane is NUL-terminated,
        // and children is a writable slot for a returned iterator handle.
        if unsafe {
            IORegistryEntryGetChildIterator(
                self.0,
                kIOServicePlane.as_ptr().cast_mut().cast(),
                &mut children,
            )
        } != libc::KERN_SUCCESS
        {
            return None;
        }
        let children = Self::new(children)?;
        while let Some(media) = Self::new(IOIteratorNext(children.0)) {
            if let Some(name) = media
                .property("BSD Name")
                .and_then(|name| name.downcast::<CFString>().ok())
            {
                return Some(name.to_string());
            }
        }
        None
    }
}

impl Drop for IoObject {
    fn drop(&mut self) {
        IOObjectRelease(self.0);
    }
}

pub(super) fn disks() -> Option<CounterReading> {
    // SAFETY: the service class is a NUL-terminated string. The returned
    // matching dictionary is valid for a default-port registry query.
    let matcher = unsafe { IOServiceMatching(c"IOBlockStorageDriver".as_ptr()) }?;
    let mut iterator = 0;
    // SAFETY: the matcher is transferred by the binding, and iterator is a
    // writable slot for the handle owned by the caller on success.
    if unsafe { IOServiceGetMatchingServices(0, Some(CFRetained::from(&matcher)), &mut iterator) }
        != libc::KERN_SUCCESS
    {
        return None;
    }
    let iterator = IoObject::new(iterator)?;
    let mut rows = Vec::new();
    while let Some(driver) = IoObject::new(IOIteratorNext(iterator.0)) {
        // Only drivers with a named media child represent attached disks; APFS
        // volumes and partitions are not independently summed with the driver.
        let Some(name) = driver.bsd_name() else {
            continue;
        };
        let mut id = 0;
        // SAFETY: driver is a live registry entry and id is writable.
        if unsafe { IORegistryEntryGetRegistryEntryID(driver.0, &mut id) } != libc::KERN_SUCCESS {
            return None;
        }
        let stats = driver
            .property("Statistics")
            .and_then(|stats| stats.downcast::<CFDictionary>().ok());
        let bytes = |key: &'static str| {
            let key = CFString::from_static_str(key);
            // SAFETY: IOBlockStorageDriver's Statistics property uses CF
            // strings as keys and retains its Core Foundation values.
            let stats = unsafe { stats.as_ref()?.cast_unchecked::<CFString, CFType>() };
            let value = stats.get(&key)?;
            let number = value.downcast_ref::<CFNumber>()?;
            u64::try_from(number.as_i64()?).ok()
        };
        rows.push(Counters {
            name,
            id: Id(id, None),
            incoming: bytes("Bytes (Read)"),
            outgoing: bytes("Bytes (Write)"),
        });
    }
    IOIteratorIsValid(iterator.0).then(|| CounterReading::complete(rows))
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
            Some(data) => Counters::observed(
                label,
                id,
                data.ifmd_data.ifi_ibytes,
                data.ifmd_data.ifi_obytes,
            ),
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
