//! IOReport's private energy and performance-state interfaces. Keep snapshots on the collector thread.
use std::ptr::{NonNull, null, null_mut};
use std::time::{Duration, Instant};

use objc2_core_foundation::{CFArray, CFData, CFDictionary, CFRetained, CFString, CFType};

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
    fn IOReportStateGetCount(channel: &CFDictionary) -> i32;
    fn IOReportStateGetNameForIndex(channel: &CFDictionary, index: i32) -> *const CFString;
    fn IOReportStateGetResidency(channel: &CFDictionary, index: i32) -> i64;
    fn IOReportChannelGetUnitLabel(channel: &CFDictionary) -> *const CFString;
    fn IOReportSimpleGetIntegerValue(channel: &CFDictionary, index: i32) -> i64;
}

#[derive(Default, Debug)]
pub(super) struct Power {
    pub cpu_mw: Option<u32>,
    pub gpu_mw: Option<u32>,
    pub performance_mhz: Option<u32>,
    pub efficiency_mhz: Option<u32>,
    pub graphics_mhz: Option<u32>,
}

pub(super) struct Subscription {
    streams: Streams,
    tables: Tables,
}

enum Streams {
    Combined(Stream),
    Separate {
        energy: Option<Stream>,
        cpu: Option<Stream>,
        gpu: Option<Stream>,
    },
}

impl Subscription {
    pub(super) fn new() -> Option<Self> {
        let tables = Tables::read();
        let energy = request("Energy Model", None);
        let cpu = (tables.performance.is_some() || tables.efficiency.is_some())
            .then(|| request("CPU Stats", Some("CPU Complex Performance States")))
            .flatten();
        let gpu = tables
            .graphics
            .as_ref()
            .and_then(|_| request("GPU Stats", Some("GPU Performance States")));
        let streams =
            if let Some(stream) = combined(energy.as_deref(), cpu.as_deref(), gpu.as_deref()) {
                Streams::Combined(stream)
            } else {
                // Older systems may reject a mixed request or subscribe only
                // a subset. Keep independent groups usable in that case.
                let energy = energy.as_deref().and_then(Stream::subscribe);
                let cpu = cpu.as_deref().and_then(Stream::subscribe);
                let gpu = gpu.as_deref().and_then(Stream::subscribe);
                if energy.is_none() && cpu.is_none() && gpu.is_none() {
                    return None;
                }
                Streams::Separate { energy, cpu, gpu }
            };
        Some(Self { streams, tables })
    }

    pub(super) fn sample(&mut self, cpu_clock: bool, gpu_clock: bool) -> Option<Power> {
        let (energy, cpu, gpu) = match &mut self.streams {
            Streams::Combined(stream) => {
                let sample = stream.delta(true)?;
                (
                    Some(sample.clone()),
                    cpu_clock.then(|| sample.clone()),
                    gpu_clock.then_some(sample),
                )
            }
            Streams::Separate { energy, cpu, gpu } => (
                energy.as_mut().and_then(|s| s.delta(true)),
                cpu.as_mut().and_then(|s| s.delta(cpu_clock)),
                gpu.as_mut().and_then(|s| s.delta(gpu_clock)),
            ),
        };
        if energy.is_none() && cpu.is_none() && gpu.is_none() {
            return None;
        }
        let mut reading = energy
            .and_then(|(delta, elapsed)| power(&delta, elapsed))
            .unwrap_or_default();
        if let Some((delta, _)) = cpu {
            reading.performance_mhz = frequency(&delta, "PCPU", self.tables.performance.as_deref());
            reading.efficiency_mhz = frequency(&delta, "ECPU", self.tables.efficiency.as_deref());
        }
        if let Some((delta, _)) = gpu {
            reading.graphics_mhz = frequency(&delta, "GPUPH", self.tables.graphics.as_deref());
        }
        Some(reading)
    }
}

#[derive(Default)]
struct Tables {
    performance: Option<Vec<u32>>,
    efficiency: Option<Vec<u32>>,
    graphics: Option<Vec<u32>>,
}

impl Tables {
    fn read() -> Self {
        use objc2_io_kit::{
            IOObjectRelease, IORegistryEntryCopyFromPath, IORegistryEntryCreateCFProperty,
        };
        let path = CFString::from_static_str("IODeviceTree:/arm-io/pmgr");
        // SAFETY: the copied entry stays live for all property reads, then is released once.
        let entry = unsafe { IORegistryEntryCopyFromPath(0, Some(&path)) };
        if entry == 0 {
            return Self::default();
        }
        let table = |key, gpu| {
            let key = CFString::from_static_str(key);
            // SAFETY: key and entry are live; Create returns an owned CF object.
            let value = unsafe { IORegistryEntryCreateCFProperty(entry, Some(&key), None, 0) }?;
            decode(&value.downcast_ref::<CFData>()?.to_vec(), gpu)
        };
        // CPU rail entries can encode periods instead of Hz. Use the SRAM
        // tables with explicit Hz/voltage pairs, never infer a conversion.
        let tables = Self {
            performance: table("voltage-states5-sram", false),
            efficiency: table("voltage-states1-sram", false),
            graphics: table("voltage-states9", true),
        };
        IOObjectRelease(entry);
        tables
    }
}

fn decode(bytes: &[u8], gpu: bool) -> Option<Vec<u32>> {
    let (rows, tail) = bytes.as_chunks::<8>();
    if !tail.is_empty() || rows.is_empty() {
        return None;
    }
    let hz: Vec<_> = rows
        .iter()
        .map(|row| u32::from_le_bytes(row[..4].try_into().unwrap()))
        .collect();
    // GPU P0 is off; boost states need not be sorted or distinct.
    if (gpu && hz[0] != 0) || hz[usize::from(gpu)..].iter().any(|&v| v < 1_000_000) {
        return None;
    }
    Some(hz)
}

#[derive(Default)]
struct Residency {
    weighted: u128,
    ticks: u128,
}

impl Residency {
    fn add(&mut self, hz: Option<u32>, ticks: i64) -> Option<()> {
        let ticks = u128::try_from(ticks).ok()?;
        // GPUPH can expose unused trailing P slots beyond the table.
        if ticks != 0 {
            self.weighted += u128::from(hz?) * ticks;
            self.ticks += ticks;
        }
        Some(())
    }

    fn channel(
        &mut self,
        hz: &[u32],
        gpu: bool,
        count: usize,
        mut read: impl FnMut(i32) -> Option<(String, i64)>,
    ) -> Option<()> {
        if (gpu && count < hz.len()) || (!gpu && count != hz.len() + 2) {
            return None;
        }
        for i in 0..count {
            let (state, ticks) = read(i as i32)?;
            if ticks < 0 {
                return None;
            }
            match (gpu, i) {
                (true, 0) if state == "OFF" => (),
                (true, 1..) if state == format!("P{i}") => self.add(hz.get(i).copied(), ticks)?,
                (false, 0) if state == "DOWN" => (),
                (false, 1) if state == "IDLE" => (),
                (false, 2..) if state == format!("V{}P{}", i - 2, count - 1 - i) => {
                    self.add(Some(hz[i - 2]), ticks)?
                }
                _ => return None,
            }
        }
        Some(())
    }

    fn mhz(self) -> Option<u32> {
        let scale = self.ticks * 1_000_000;
        u32::try_from((self.weighted + scale / 2).checked_div(scale)?).ok()
    }
}

fn frequency(delta: &CFDictionary, prefix: &str, table: Option<&[u32]>) -> Option<u32> {
    let hz = table?;
    let gpu = prefix == "GPUPH";
    let mut sum = Residency::default();
    let mut seen = std::collections::HashSet::new();
    for value in channels(delta)?.iter() {
        let channel = value.downcast_ref::<CFDictionary>()?;
        // SAFETY: the subscribed performance-state channel owns the strings.
        // Only query indices within its reported state count.
        unsafe {
            let name = IOReportChannelGetChannelName(channel).as_ref()?.to_string();
            let Some(suffix) = name.strip_prefix(prefix) else {
                continue;
            };
            if !suffix.is_empty() && (gpu || !suffix.bytes().all(|b| b.is_ascii_digit())) {
                continue;
            }
            if !seen.insert(name) {
                return None;
            }
            let count = usize::try_from(IOReportStateGetCount(channel)).ok()?;
            sum.channel(hz, gpu, count, |i| {
                let state = IOReportStateGetNameForIndex(channel, i)
                    .as_ref()?
                    .to_string();
                Some((state, IOReportStateGetResidency(channel, i)))
            })?;
        }
    }
    sum.mhz()
}

struct Stream {
    handle: CFRetained<CFType>,
    channels: CFRetained<CFDictionary>,
    previous: Option<(CFRetained<CFDictionary>, Instant)>,
}

fn request(
    group: &'static str,
    subgroup: Option<&'static str>,
) -> Option<CFRetained<CFDictionary>> {
    let group = CFString::from_static_str(group);
    let subgroup = subgroup.map(CFString::from_static_str);
    // SAFETY: strings live through Copy, which returns an owned dictionary.
    unsafe {
        Some(CFRetained::from_raw(NonNull::new(
            IOReportCopyChannelsInGroup(
                &group,
                subgroup.as_deref().map_or(null(), std::ptr::from_ref),
                0,
                0,
                0,
            ),
        )?))
    }
}

// One capture avoids asking the same hardware provider for separate snapshots.
// Keep duplicate names: the decoders must still reject ambiguous readings.
fn combined(
    energy: Option<&CFDictionary>,
    cpu: Option<&CFDictionary>,
    gpu: Option<&CFDictionary>,
) -> Option<Stream> {
    use objc2_core_foundation::CFMutableDictionary;
    let mut selected = Vec::new();
    let cpu_energy = CFString::from_static_str("CPU Energy");
    let gpu_energy = CFString::from_static_str("GPU Energy");
    for value in channels(energy?)?.iter() {
        let channel = value.downcast_ref::<CFDictionary>()?;
        // SAFETY: the channel owns the name during these comparisons.
        let name = unsafe { IOReportChannelGetChannelName(channel).as_ref()? };
        if name == &*cpu_energy || name == &*gpu_energy {
            selected.push(value);
        }
    }
    if selected.is_empty() {
        return None;
    }
    for group in [cpu, gpu].into_iter().flatten() {
        selected.extend(channels(group)?.iter());
    }
    let values = CFArray::from_retained_objects(&selected);
    // SAFETY: IOReport uses CFString keys and retained CF objects. Copy
    // before replacing the array to preserve the other group metadata.
    let copy = unsafe { CFMutableDictionary::new_copy(None, 0, energy)? };
    unsafe { copy.cast_unchecked::<CFString, CFType>() }
        .set(&CFString::from_static_str("IOReportChannels"), &values);
    let stream = Stream::subscribe(&copy)?;
    (channels(&stream.channels)?.len() == selected.len()).then_some(stream)
}

impl Stream {
    fn subscribe(requested: &CFDictionary) -> Option<Self> {
        // SAFETY: the request and output slot are live through the call.
        // Create transfers ownership of both the handle and channel list.
        unsafe {
            let mut subscribed = null_mut();
            let handle =
                IOReportCreateSubscription(null(), requested, &mut subscribed, 0, null_mut());
            let handle = NonNull::new(handle).map(|p| CFRetained::from_raw(p));
            let channels = CFRetained::from_raw(NonNull::new(subscribed)?);
            Some(Self {
                handle: handle?,
                channels,
                previous: None,
            })
        }
    }

    fn delta(&mut self, requested: bool) -> Option<(CFRetained<CFDictionary>, Duration)> {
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
            let now = super::clock::now();
            // Keep the baseline warm so opening a page doesn't cost an
            // extra interval. Only decode clocks that page can display.
            if !requested {
                self.previous = Some((current, now));
                return None;
            }
            self.previous = Some((current.clone(), now));
            let (before, start) = previous?;
            let delta = CFRetained::from_raw(NonNull::new(IOReportCreateSamplesDelta(
                &before,
                &current,
                null_mut(),
            ))?);
            (delta, now.checked_duration_since(start)?)
        };
        Some((delta, elapsed))
    }
}

fn channels(delta: &CFDictionary) -> Option<CFRetained<CFArray<CFType>>> {
    // SAFETY: IOReport dictionaries have string keys and CF object values;
    // their channel arrays retain CF objects. Check concrete types before use.
    let delta = unsafe { delta.cast_unchecked::<CFString, CFType>() };
    let values = delta.get(&CFString::from_static_str("IOReportChannels"))?;
    let array = values.downcast_ref::<CFArray>()?;
    use objc2_core_foundation::Type;
    Some(unsafe { array.cast_unchecked::<CFType>() }.retain())
}

fn power(delta: &CFDictionary, elapsed: Duration) -> Option<Power> {
    let channels = channels(delta)?;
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
        ..Power::default()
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
    #[ignore = "requires Apple silicon with CPU and GPU energy channels"]
    fn live_power() {
        let mut s = Subscription::new().unwrap();
        assert!(s.sample(false, false).is_none());
        std::thread::sleep(Duration::from_secs(1));
        let p = s.sample(true, true).unwrap();
        eprintln!(
            "combined: {}, mW {:?} {:?}, MHz {:?} {:?} {:?}",
            matches!(s.streams, Streams::Combined(_)),
            p.cpu_mw,
            p.gpu_mw,
            p.performance_mhz,
            p.efficiency_mhz,
            p.graphics_mhz
        );
        assert!(p.cpu_mw.is_some() && p.gpu_mw.is_some());
    }

    #[test]
    fn active_residency_weights_clusters_and_rejects_bad_states() {
        let hz = [1_000_000_000, 2_000_000_000];
        let mut sum = Residency::default();
        let mut cluster = |names: [&str; 4], ticks: [i64; 4]| {
            sum.channel(&hz, false, 4, |i| {
                Some((names[i as usize].into(), ticks[i as usize]))
            })
        };
        let states = ["DOWN", "IDLE", "V0P1", "V1P0"];
        cluster(states, [500, 400, 1, 0]).unwrap();
        cluster(states, [0, 0, 0, 3]).unwrap();
        assert_eq!(cluster(states, [0, -1, 0, 0]), None);
        assert_eq!(cluster(["DOWN", "IDLE", "V1P0", "V0P1"], [0; 4]), None);
        assert_eq!(sum.mhz(), Some(1750));
    }

    #[test]
    fn gpu_padding_must_be_unused() {
        let sample = |active, extra| {
            let mut sum = Residency::default();
            sum.channel(&[0, 338_500_000], true, 3, |i| {
                let (state, ticks) = [("OFF", 100), ("P1", active), ("P2", extra)][i as usize];
                Some((state.into(), ticks))
            })?;
            sum.mhz()
        };
        assert_eq!(sample(4, 0), Some(339));
        assert_eq!(sample(0, 0), None);
        assert_eq!(sample(1, 1), None);
        assert_eq!(sample(-1, 0), None);
    }

    #[test]
    fn tables_require_complete_hz_voltage_pairs() {
        let bytes = [1_000_000_000u32.to_le_bytes(), 800u32.to_le_bytes()].concat();
        assert_eq!(decode(&bytes, false), Some(vec![1_000_000_000]));
        assert_eq!(decode(&bytes, true), None);
        assert_eq!(decode(&bytes[..7], false), None);
        assert_eq!(decode(&[1, 0, 0, 0, 0, 0, 0, 0], false), None);
    }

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
