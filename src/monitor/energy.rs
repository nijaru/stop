//! IOReport's private Energy Model interface. Keep snapshots on the collector thread.
use std::ptr::{NonNull, null, null_mut};
use std::time::{Duration, Instant};

use objc2_core_foundation::{CFArray, CFDictionary, CFRetained, CFString, CFType};

#[link(name = "IOReport")]
unsafe extern "C" {
    fn IOReportCopyChannelsInGroup(
        group: &CFString,
        subgroup: *const CFString,
        a: u64,
        b: u64,
        c: u64,
    ) -> *mut CFDictionary;
    fn IOReportCreateSubscription(
        allocator: *const CFType,
        channels: &CFDictionary,
        subscribed: *mut *mut CFDictionary,
        options: u64,
        error: *mut *mut CFType,
    ) -> *mut CFType;
    fn IOReportCreateSamples(
        subscription: &CFType,
        channels: &CFDictionary,
        error: *mut *mut CFType,
    ) -> *mut CFDictionary;
    fn IOReportCreateSamplesDelta(
        before: &CFDictionary,
        after: &CFDictionary,
        error: *mut *mut CFType,
    ) -> *mut CFDictionary;
    fn IOReportChannelGetChannelName(channel: &CFDictionary) -> *const CFString;
    fn IOReportChannelGetUnitLabel(channel: &CFDictionary) -> *const CFString;
    fn IOReportSimpleGetIntegerValue(channel: &CFDictionary, index: i32) -> i64;
}

#[derive(Default, Debug)]
pub(super) struct Power {
    pub cpu_mw: Option<u32>,
    pub gpu_mw: Option<u32>,
}

pub(super) struct Subscription {
    handle: CFRetained<CFType>,
    channels: CFRetained<CFDictionary>,
    previous: Option<(CFRetained<CFDictionary>, Instant)>,
}

impl Subscription {
    pub(super) fn new() -> Option<Self> {
        let group = CFString::from_static_str("Energy Model");
        // SAFETY: group and the writable output slot live through the calls. Null
        // selects default allocator/no subgroup/no error output. Copy and Create
        // transfer ownership, including the subscribed channel dictionary.
        unsafe {
            let requested = CFRetained::from_raw(NonNull::new(IOReportCopyChannelsInGroup(
                &group,
                null(),
                0,
                0,
                0,
            ))?);
            let mut subscribed = null_mut();
            let handle =
                IOReportCreateSubscription(null(), &requested, &mut subscribed, 0, null_mut());
            let handle = NonNull::new(handle).map(|p| CFRetained::from_raw(p));
            let channels = CFRetained::from_raw(NonNull::new(subscribed)?);
            Some(Self {
                handle: handle?,
                channels,
                previous: None,
            })
        }
    }

    pub(super) fn sample(&mut self) -> Option<Power> {
        // Never bridge a failed capture. A reset invalidates only its own interval.
        let previous = self.previous.take();
        // SAFETY: the subscription and matching channels are live. Both snapshots
        // belong to this subscription and outlive delta creation. Create returns +1.
        let (delta, elapsed) = unsafe {
            let current = CFRetained::from_raw(NonNull::new(IOReportCreateSamples(
                &self.handle,
                &self.channels,
                null_mut(),
            ))?);
            let now = Instant::now();
            self.previous = Some((current.clone(), now));
            let (before, start) = previous?;
            let delta = CFRetained::from_raw(NonNull::new(IOReportCreateSamplesDelta(
                &before,
                &current,
                null_mut(),
            ))?);
            (delta, now.checked_duration_since(start)?)
        };
        power(&delta, elapsed)
    }
}

fn power(delta: &CFDictionary, elapsed: Duration) -> Option<Power> {
    // SAFETY: IOReport dictionaries have string keys and CF object values;
    // their channel arrays retain CF objects. Check concrete types before use.
    let delta = unsafe { delta.cast_unchecked::<CFString, CFType>() };
    let values = delta.get(&CFString::from_static_str("IOReportChannels"))?;
    let array = values.downcast_ref::<CFArray>()?;
    let channels = unsafe { array.cast_unchecked::<CFType>() };
    let cpu = CFString::from_static_str("CPU Energy");
    let gpu = CFString::from_static_str("GPU Energy");
    // Track duplicate channels independently: ambiguity in one counter
    // must not discard a valid reading from the other.
    let mut cpu_sample = None;
    let mut gpu_sample = None;
    for value in channels.iter() {
        let channel = value.downcast_ref::<CFDictionary>()?;
        // SAFETY: these IOReport channel dictionaries own the borrowed
        // strings for this iteration. Both energy counters are scalar slot 0.
        unsafe {
            let name = IOReportChannelGetChannelName(channel).as_ref();
            let slot = if name == Some(&cpu) {
                &mut cpu_sample
            } else if name == Some(&gpu) {
                &mut gpu_sample
            } else {
                continue;
            };
            let reading = IOReportChannelGetUnitLabel(channel)
                .as_ref()
                .and_then(|unit| {
                    let energy = IOReportSimpleGetIntegerValue(channel, 0);
                    milliwatts(energy, &unit.to_string(), elapsed)
                });
            *slot = Some(if slot.is_some() { None } else { reading });
        }
    }
    Some(Power {
        cpu_mw: cpu_sample.flatten(),
        gpu_mw: gpu_sample.flatten(),
    })
}

fn milliwatts(energy: i64, unit: &str, elapsed: Duration) -> Option<u32> {
    let nanojoules = u128::try_from(energy).ok()?
        * match unit {
            "J" => 1_000_000_000,
            "mJ" => 1_000_000,
            "uJ" | "µJ" => 1_000,
            "nJ" => 1,
            _ => return None,
        };
    let ns = elapsed.as_nanos();
    u32::try_from((nanojoules * 1000 + ns / 2).checked_div(ns)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_energy_over_the_actual_interval_and_rounds_once() {
        let interval = Duration::from_millis(250);
        for (energy, unit) in [
            (1, "J"),
            (1000, "mJ"),
            (1_000_000, "uJ"),
            (1_000_000_000, "nJ"),
        ] {
            assert_eq!(milliwatts(energy, unit, interval), Some(4000));
        }
        assert_eq!(milliwatts(125, "µJ", interval), Some(1));
        assert_eq!(milliwatts(0, "nJ", interval), Some(0));
    }

    #[test]
    fn rejects_resets_unknown_units_and_invalid_rates() {
        assert_eq!(milliwatts(-1, "nJ", Duration::from_secs(1)), None);
        assert_eq!(milliwatts(1, "ticks", Duration::from_secs(1)), None);
        assert_eq!(milliwatts(1, "mJ", Duration::ZERO), None);
        assert_eq!(milliwatts(i64::MAX, "J", Duration::from_nanos(1)), None);
    }
}
