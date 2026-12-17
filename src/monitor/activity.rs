//! Dashboard-only disk and network acquisition and monotonic rate baselines.

use std::collections::HashMap;
use std::time::Instant;

#[cfg(target_os = "linux")]
#[path = "activity/linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "activity/macos.rs"]
mod platform;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod platform {
    use super::CounterReading;
    pub(super) fn disks() -> Option<CounterReading> {
        None
    }
    pub(super) fn network() -> Option<CounterReading> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Resource {
    Disk,
    Network,
}

impl Resource {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Disk => "Disk",
            Self::Network => "Network",
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Rates {
    pub incoming: Option<f64>,
    pub outgoing: Option<f64>,
}

/// Session-local continuity of a device observed in consecutive samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DeviceKey(pub u64);

#[derive(Clone, Copy, Default)]
pub(super) struct Interface {
    pub mtu: Option<u64>,
    pub mbps: Option<u64>,
    pub up: Option<bool>,
    pub errors: [Option<u64>; 2],
    pub drops: [Option<u64>; 2],
}

#[derive(Default)]
pub(super) struct Diagnostics {
    // Read/write operations or RX/TX packets per second.
    pub per_sec: [Option<f64>; 2],
    pub latency_ms: [Option<f64>; 2],
    pub busy_pct: Option<f64>,
    pub interface: Interface,
}

pub(super) struct Device {
    pub diagnostics: Diagnostics,
    pub key: DeviceKey,
    pub name: String,
    pub rates: Rates,
}

#[derive(Default)]
pub(super) struct Activity {
    pub disk: Option<Observation>,
    pub network: Option<Observation>,
}

impl Activity {
    fn reading(&self, resource: Resource) -> Option<&Observation> {
        match resource {
            Resource::Disk => self.disk.as_ref(),
            Resource::Network => self.network.as_ref(),
        }
    }

    pub fn devices(&self, resource: Resource) -> Option<&[Device]> {
        Some(&self.reading(resource)?.devices)
    }

    pub fn rates(&self, resource: Resource) -> Rates {
        self.reading(resource)
            .map_or_else(Rates::default, |reading| reading.total)
    }
}

pub(super) struct Observation {
    pub devices: Vec<Device>,
    pub total: Rates,
}

impl Observation {
    pub fn new(devices: Vec<Device>, incomplete: bool) -> Self {
        // Missing rates or devices must not make a subtotal look like a drop to idle.
        let sum = |get: fn(Rates) -> Option<f64>| {
            (!incomplete && !devices.is_empty()).then_some(())?;
            devices.iter().map(|device| get(device.rates)).sum()
        };
        let total = Rates {
            incoming: sum(|r| r.incoming),
            outgoing: sum(|r| r.outgoing),
        };
        Self { devices, total }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Id(u64, Option<u64>);

#[derive(Default)]
struct Statistics {
    operations: [Option<u64>; 2],
    time_ns: [Option<u64>; 2],
    busy_ms: Option<u64>,
    interface: Interface,
}

impl Statistics {
    fn interval(&self, before: &Self, seconds: f64) -> Diagnostics {
        let delta = |now: Option<u64>, old: Option<u64>| now?.checked_sub(old?);
        let ops = [0, 1].map(|i| delta(self.operations[i], before.operations[i]));
        Diagnostics {
            per_sec: ops.map(|n| n.map(|n| n as f64 / seconds)),
            latency_ms: [0, 1].map(|i| {
                let count = ops[i].filter(|&n| n > 0)?;
                let ns = delta(self.time_ns[i], before.time_ns[i])?;
                Some(ns as f64 / 1e6 / count as f64)
            }),
            busy_pct: delta(self.busy_ms, before.busy_ms)
                .map(|ms| (ms as f64 / seconds / 10.0).min(100.0)),
            interface: self.interface,
        }
    }
}

struct Counters {
    stats: Statistics,
    name: String,
    id: Id,
    incoming: Option<u64>,
    outgoing: Option<u64>,
}

impl Counters {
    fn continues(&self, before: &Self) -> bool {
        // A name change or counter reset at the same native ID can be an
        // unobserved replacement. Start a new series rather than joining it.
        let decreased =
            |new: Option<u64>, old: Option<u64>| new.zip(old).is_some_and(|(new, old)| new < old);
        self.name == before.name
            && !decreased(self.incoming, before.incoming)
            && !decreased(self.outgoing, before.outgoing)
            && !decreased(self.stats.busy_ms, before.stats.busy_ms)
            && (0..2).all(|i| {
                !decreased(self.stats.operations[i], before.stats.operations[i])
                    && !decreased(self.stats.time_ns[i], before.stats.time_ns[i])
                    && !decreased(
                        self.stats.interface.errors[i],
                        before.stats.interface.errors[i],
                    )
                    && !decreased(
                        self.stats.interface.drops[i],
                        before.stats.interface.drops[i],
                    )
            })
    }

    #[cfg(any(test, target_os = "macos"))]
    fn observed(name: String, id: Id, incoming: u64, outgoing: u64) -> Self {
        Self {
            name,
            id,
            stats: Statistics::default(),
            incoming: Some(incoming),
            outgoing: Some(outgoing),
        }
    }

    #[cfg(any(test, target_os = "macos"))]
    fn unavailable(name: String, id: Id) -> Self {
        Self {
            name,
            id,
            stats: Statistics::default(),
            incoming: None,
            outgoing: None,
        }
    }
}

struct CounterReading {
    devices: Vec<Counters>,
    // Other rows remain usable even if this enumeration missed a device.
    incomplete: bool,
}

impl CounterReading {
    #[cfg(any(test, target_os = "linux", target_os = "macos"))]
    fn complete(devices: Vec<Counters>) -> Self {
        Self {
            devices,
            incomplete: false,
        }
    }
}

#[derive(Default)]
struct Baseline {
    reading: Option<CounterSample>,
    next_key: u64,
}

struct CounterSample {
    at: Instant,
    devices: HashMap<Id, (Counters, DeviceKey)>,
}

impl Baseline {
    fn observe(&mut self, at: Instant, current: Option<CounterReading>) -> Option<Observation> {
        let previous = self.reading.take();
        let CounterReading {
            devices,
            incomplete,
        } = current?;
        let count = devices.len();
        let counters: HashMap<_, _> = devices
            .into_iter()
            .map(|row| {
                let key = previous
                    .as_ref()
                    .and_then(|p| p.devices.get(&row.id))
                    .filter(|(before, _)| row.continues(before))
                    .map_or_else(|| self.new_key(), |(_, key)| *key);
                (row.id, (row, key))
            })
            .collect();
        if counters.len() != count {
            return None;
        }
        let removed = previous
            .as_ref()
            .is_some_and(|before| before.devices.keys().any(|key| !counters.contains_key(key)));
        let mut devices = counters
            .values()
            .map(|(row, key)| {
                let (rates, diagnostics) = previous
                    .as_ref()
                    .and_then(|previous| {
                        let (before, before_key) = previous.devices.get(&row.id)?;
                        (key == before_key).then_some(())?;
                        let elapsed = at.checked_duration_since(previous.at)?.as_secs_f64();
                        (elapsed > 0.0).then_some(())?;
                        let rate = |new: Option<u64>, old: Option<u64>| {
                            Some(new?.checked_sub(old?)? as f64 / elapsed)
                        };
                        Some((
                            Rates {
                                incoming: rate(row.incoming, before.incoming),
                                outgoing: rate(row.outgoing, before.outgoing),
                            },
                            row.stats.interval(&before.stats, elapsed),
                        ))
                    })
                    .unwrap_or_else(|| {
                        (
                            Rates::default(),
                            Diagnostics {
                                interface: row.stats.interface,
                                ..Default::default()
                            },
                        )
                    });
                Device {
                    diagnostics,
                    key: *key,
                    name: row.name.clone(),
                    rates,
                }
            })
            .collect::<Vec<_>>();
        // Make the devices actually doing work visible without scrolling past
        // idle interfaces (there can be dozens on a laptop).
        let traffic = |device: &Device| {
            device.rates.incoming.unwrap_or_default() + device.rates.outgoing.unwrap_or_default()
        };
        devices.sort_unstable_by(|a, b| {
            traffic(b)
                .total_cmp(&traffic(a))
                .then_with(|| a.name.cmp(&b.name))
        });
        self.reading = Some(CounterSample {
            at,
            devices: counters,
        });
        Some(Observation::new(devices, incomplete || removed))
    }

    fn new_key(&mut self) -> DeviceKey {
        self.next_key += 1;
        DeviceKey(self.next_key)
    }
}

#[derive(Default)]
pub(super) struct Sampler {
    disk: Baseline,
    network: Baseline,
}

impl Sampler {
    pub fn sample(&mut self) -> Activity {
        let at = super::clock::now();
        let disk = self.disk.observe(at, platform::disks());
        let at = super::clock::now();
        let network = self.network.observe(at, platform::network());
        Activity { disk, network }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn record(name: &str, id: u64, input: u64, output: u64) -> Counters {
        Counters::observed(name.into(), Id(id, None), input, output)
    }

    fn sample(devices: Vec<Counters>) -> Option<CounterReading> {
        Some(CounterReading::complete(devices))
    }

    #[test]
    fn known_device_removal_makes_only_that_interval_incomplete() {
        let mut sampler = Baseline::default();
        let at = Instant::now();
        assert!(
            sampler
                .observe(
                    at,
                    sample(vec![record("en0", 1, 0, 0), record("en1", 2, 0, 0)])
                )
                .is_some()
        );
        let removed = sampler
            .observe(
                at + Duration::from_secs(1),
                sample(vec![record("en0", 1, 10, 20)]),
            )
            .unwrap();
        assert_eq!(removed.total.incoming, None);
        assert_eq!(removed.devices[0].rates.incoming, Some(10.0));
        let settled = sampler
            .observe(
                at + Duration::from_secs(2),
                sample(vec![record("en0", 1, 20, 40)]),
            )
            .unwrap();
        assert_eq!(settled.total.incoming, Some(10.0));
    }

    #[test]
    fn reappearance_never_bridges_a_missing_device_or_a_failed_scan() {
        let mut baseline = Baseline::default();
        let start = Instant::now();
        let mut observe = |t, rows| baseline.observe(start + Duration::from_secs(t), rows);
        let disk = |n| sample(vec![record("disk0", 1, n, n)]);
        let first = observe(0, disk(10)).unwrap();
        observe(1, sample(vec![]));
        let back = observe(2, disk(20)).unwrap();
        assert_ne!(first.devices[0].key, back.devices[0].key);
        assert_eq!(back.total.incoming, None);
        assert!(observe(3, None).is_none());
        let recovered = observe(4, disk(30)).unwrap();
        assert_ne!(back.devices[0].key, recovered.devices[0].key);
        assert_eq!(recovered.total.incoming, None);
        let later = observe(65, disk(152)).unwrap();
        assert_eq!(later.devices[0].key, recovered.devices[0].key);
        assert_eq!(later.total.incoming, Some(2.0));
    }

    #[test]
    fn rates_use_monotonic_elapsed_time_and_dont_turn_resets_into_spikes() {
        let mut sampler = Baseline::default();
        let at = Instant::now();
        let eth0 = |receive, send| sample(vec![record("eth0", 3, receive, send)]);
        let first = sampler.observe(at, eth0(100, 1000)).unwrap().devices;
        assert_eq!(first[0].rates.incoming, None);
        let next = sampler
            .observe(at + Duration::from_millis(500), eth0(110, 0))
            .unwrap()
            .devices;
        assert_eq!(next[0].rates.incoming, None);
        assert_eq!(next[0].rates.outgoing, None);
        assert_ne!(next[0].key, first[0].key);
        let next = sampler
            .observe(at + Duration::from_secs(2), eth0(110, 3))
            .unwrap()
            .devices;
        assert_eq!(next[0].rates.incoming, Some(0.0));
        assert_eq!(next[0].rates.outgoing, Some(2.0));
    }

    #[test]
    fn new_replaced_and_unreadable_devices_cant_reuse_a_baseline() {
        let mut sampler = Baseline::default();
        let at = Instant::now();
        for (t, sample) in [
            sample(vec![record("eth0", 3, 100, 100)]),
            sample(vec![record("eth0", 4, 200, 200)]),
            sample(vec![Counters::unavailable("eth0".into(), Id(4, None))]),
            sample(vec![record("eth0", 4, 400, 400)]),
            None,
            sample(vec![record("eth0", 4, 500, 500)]),
            sample(vec![record("eth1", 4, 600, 600)]),
        ]
        .into_iter()
        .enumerate()
        {
            let rows = sampler.observe(at + Duration::from_secs(t as u64), sample);
            assert!(rows.is_none_or(|rows| rows.devices[0].rates.incoming.is_none()));
        }
    }

    #[test]
    fn diagnostics_require_continuous_counters_and_completed_operations() {
        let mut baseline = Baseline::default();
        let start = Instant::now();
        let mut observe = |t, reads, ms| {
            let mut row = record("disk0", 1, 100, 100);
            row.stats.operations = [Some(reads), Some(0)];
            row.stats.time_ns = [Some(ms * 1_000_000), None];
            row.stats.busy_ms = Some(ms);
            baseline
                .observe(start + Duration::from_millis(t), sample(vec![row]))
                .unwrap()
                .devices
                .remove(0)
        };
        let first = observe(0, 10, 100);
        assert_eq!(first.diagnostics.busy_pct, None);
        let next = observe(500, 14, 200);
        assert_eq!(next.diagnostics.per_sec, [Some(8.), Some(0.)]);
        assert_eq!(next.diagnostics.latency_ms, [Some(25.), None]);
        assert_eq!(next.diagnostics.busy_pct, Some(20.));
        let reset = observe(1000, 1, 250);
        assert_ne!(reset.key, next.key);
        assert_eq!(reset.diagnostics.per_sec, [None, None]);
        assert_eq!(reset.diagnostics.busy_pct, None);
    }

    #[test]
    fn new_media_at_the_same_driver_and_name_starts_a_fresh_series() {
        let mut baseline = Baseline::default();
        let start = Instant::now();
        let mut observe = |t, media| {
            let row = Counters::observed("disk2".into(), Id(7, Some(media)), t * 100, 0);
            baseline
                .observe(start + Duration::from_secs(t), sample(vec![row]))
                .unwrap()
        };
        let first = observe(0, 10);
        let changed = observe(1, 11);
        assert_ne!(first.devices[0].key, changed.devices[0].key);
        assert_eq!(changed.total.incoming, None);
        assert_eq!(observe(2, 11).total.incoming, Some(100.));
    }

    #[test]
    fn interface_counter_resets_break_continuity_even_when_bytes_increase() {
        let mut baseline = Baseline::default();
        let start = Instant::now();
        let mut observe = |t, errors, drops| {
            let mut row = record("en0", 1, t * 100, t * 200);
            row.stats.interface.errors[0] = Some(errors);
            row.stats.interface.drops[1] = Some(drops);
            baseline
                .observe(start + Duration::from_secs(t), sample(vec![row]))
                .unwrap()
                .devices
                .remove(0)
        };
        let first = observe(0, 5, 9);
        let reset = observe(1, 0, 10);
        assert_ne!(reset.key, first.key);
        assert_eq!(reset.rates.incoming, None);
        assert_eq!(reset.diagnostics.interface.errors[0], Some(0));
        let dropped = observe(2, 1, 0);
        assert_ne!(dropped.key, reset.key);
        assert_eq!(dropped.rates.outgoing, None);
        let next = observe(3, 1, 0);
        assert_eq!(next.key, dropped.key);
        assert_eq!(next.rates.outgoing, Some(200.));
    }

    #[test]
    fn device_rows_put_active_devices_first() {
        let mut sampler = Baseline::default();
        let at = Instant::now();
        let interfaces =
            |receive| sample(vec![record("en1", 4, receive, 0), record("en0", 3, 0, 0)]);
        sampler.observe(at, interfaces(0));
        let rows = sampler
            .observe(at + Duration::from_secs(1), interfaces(1000))
            .unwrap();
        assert_eq!(rows.devices[0].name, "en1");
    }

    #[test]
    fn aggregate_does_not_treat_unknown_devices_as_idle() {
        let report = Activity {
            disk: Some(Observation::new(
                vec![
                    Device {
                        diagnostics: Diagnostics::default(),
                        key: DeviceKey(1),
                        name: "a".into(),
                        rates: Rates {
                            incoming: Some(1.0),
                            outgoing: None,
                        },
                    },
                    Device {
                        diagnostics: Diagnostics::default(),
                        key: DeviceKey(2),
                        name: "b".into(),
                        rates: Rates {
                            incoming: Some(2.0),
                            outgoing: Some(2.0),
                        },
                    },
                ],
                false,
            )),
            network: Some(Observation::new(Vec::new(), false)),
        };
        assert_eq!(report.rates(Resource::Disk).incoming, Some(3.0));
        assert_eq!(report.rates(Resource::Disk).outgoing, None);
        assert_eq!(report.rates(Resource::Network).incoming, None);
    }
}
