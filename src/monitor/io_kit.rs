//! Owned I/O Registry handles used by the macOS monitor backends.

#[cfg(target_arch = "aarch64")]
pub(super) mod temperature;

use std::ffi::CStr;

use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_io_kit::{
    IOIteratorIsValid, IOIteratorNext, IOObjectRelease, IORegistryEntryCreateCFProperty,
    IORegistryEntryGetChildIterator, IORegistryEntryGetRegistryEntryID,
    IOServiceGetMatchingServices, IOServiceMatching, io_object_t, kIOServicePlane,
};

pub(super) struct IoObject(io_object_t);

impl IoObject {
    fn new(handle: io_object_t) -> Option<Self> {
        (handle != 0).then(|| Self(handle))
    }

    pub fn property(&self, name: &'static str) -> Option<CFRetained<CFType>> {
        let key = CFString::from_static_str(name);
        // SAFETY: self owns a live registry entry and key outlives the call.
        unsafe { IORegistryEntryCreateCFProperty(self.0, Some(&key), None, 0) }
    }

    pub fn children(&self) -> Option<Entries> {
        let mut children = 0;
        // SAFETY: self is a live entry, the plane is NUL-terminated, and
        // children is a writable slot for the returned handle.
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
        Some(Entries {
            handle: Self::new(children)?,
        })
    }

    pub fn id(&self) -> Option<u64> {
        let mut id = 0;
        // SAFETY: self is a live entry and id is a writable output slot.
        (unsafe { IORegistryEntryGetRegistryEntryID(self.0, &mut id) } == libc::KERN_SUCCESS)
            .then_some(id)
    }
}

impl Drop for IoObject {
    fn drop(&mut self) {
        IOObjectRelease(self.0);
    }
}

pub(super) struct Entries {
    handle: IoObject,
}

impl Entries {
    pub fn matching(class: &CStr) -> Option<Self> {
        // SAFETY: class is NUL-terminated and outlives the call.
        let matcher = unsafe { IOServiceMatching(class.as_ptr()) }?;
        let mut iterator = 0;
        // SAFETY: the binding transfers a retain of matcher to IOKit and
        // iterator is writable for the returned handle.
        if unsafe {
            IOServiceGetMatchingServices(0, Some(CFRetained::from(&matcher)), &mut iterator)
        } != libc::KERN_SUCCESS
        {
            return None;
        }
        Some(Self {
            handle: IoObject::new(iterator)?,
        })
    }

    pub fn valid(&self) -> bool {
        IOIteratorIsValid(self.handle.0)
    }
}

impl Iterator for Entries {
    type Item = IoObject;

    fn next(&mut self) -> Option<IoObject> {
        IoObject::new(IOIteratorNext(self.handle.0))
    }
}

pub(super) fn dictionary_number(stats: &CFDictionary, key: &'static str) -> Option<i64> {
    let key = CFString::from_static_str(key);
    // SAFETY: I/O Registry property dictionaries retain Core Foundation
    // values, and their property names are CF strings.
    let stats = unsafe { stats.cast_unchecked::<CFString, CFType>() };
    stats.get(&key)?.downcast_ref::<CFNumber>()?.as_i64()
}
