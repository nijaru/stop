use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use stop::collector::Collection;
use stop::model::{ProcessIdentity, ProcessInfo, SortKey as ReportSort};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SortKey {
    Cpu,
    Mem,
    Pid,
    Read,
    Write,
}

use super::activity::{Activity, Device, DeviceKey, Rates, Resource};
use super::gpu;
use super::host::Host;
use super::storage::{Filesystems, Memory};
use super::tree::{Branch, Row, Tree};

pub(super) const PERIOD: Duration = Duration::from_secs(1);
const HISTORY_SECS: usize = 60;
const HISTORY: Duration = Duration::from_secs(HISTORY_SECS as u64);

pub(super) struct Reading {
    pub at: Instant,
    pub data: Collection,
    pub host: Host,
    pub cpu_sensors: super::cpu_sensors::Sensors,
    pub command: Option<CommandReading>,
    pub exited: Option<Identity>,
    pub memory: Memory,
    pub filesystems: Filesystems,
    /// Collector-owned timeline snapshot. It travels with the reading so a
    /// UI stall that drops readings cannot drop historical observations.
    pub history: History,
}

pub(super) type CpuReadings = Vec<(String, Option<f32>)>;

impl Reading {
    pub fn cpus(&self) -> &[(String, Option<f32>)] {
        self.history.points.back().map_or(&[], |point| &point.cpus)
    }
}

pub(super) struct CommandReading {
    pub target: Identity,
    pub args: Option<Vec<String>>,
    pub threads: Option<u32>,
}

pub(super) enum Command<'a> {
    Loading,
    Unavailable,
    Ready(&'a [String]),
}

#[derive(Clone, Copy)]
pub(super) enum Metric<'a> {
    Cpu,
    LogicalCpu(usize, &'a str),
    Ram,
    Cache,
    Swap,
    Gpu(&'a str, gpu::Counter),
    Incoming(ActivitySeries),
    Outgoing(ActivitySeries),
    ProcessCpu(&'a Identity),
    ProcessRam(&'a Identity),
}

#[derive(Clone, Copy)]
pub(super) enum ActivitySeries {
    Total(Resource),
    Device(Resource, DeviceKey),
}

impl ActivitySeries {
    pub fn resource(self) -> Resource {
        match self {
            Self::Total(resource) | Self::Device(resource, _) => resource,
        }
    }

    fn rates(self, activity: &Activity) -> Rates {
        match self {
            Self::Total(resource) => activity.rates(resource),
            Self::Device(resource, key) => activity
                .devices(resource)
                .and_then(|rows| rows.iter().find(|device| device.key == key))
                .map_or_else(Rates::default, |device| device.rates),
        }
    }
}

// Publishing a snapshot copies only handles, not devices or process lists.
#[derive(Clone, Default)]
pub(super) struct History {
    points: VecDeque<Arc<Point>>,
    // Only the last interval needs raw disk counters. Each slice follows
    // the corresponding point's PID order, including in paused snapshots.
    io: [Arc<[DiskCounters]>; 2],
}

struct DiskCounters {
    read: Option<u64>,
    written: Option<u64>,
}

struct Point {
    at: Instant,
    cpus: CpuReadings,
    cpu: Option<f32>,
    ram: Option<f32>,
    cache: Option<f32>,
    swap: Option<f32>,
    graphics: gpu::Reading,
    activity: Activity,
    scope: Option<String>,
    procs: Vec<ProcPoint>,
}

/// One process observation retained for detail history. Only processes with
/// a native birth ID are recorded: without one there is no identity to
/// correlate later readings against, so they stay absent rather than guess.
struct ProcPoint {
    pid: u32,
    // Native IDs usually fit inline. Longer tokens stay exact, never hashed or truncated.
    birth_id: compact_str::CompactString,
    cpu: Option<f32>,
    rss: Option<u64>,
}

impl Point {
    fn process(&self, id: &Identity) -> Option<&ProcPoint> {
        let index = self.lookup(&id.scope, id.process.pid, &id.process.birth_id)?;
        self.procs.get(index)
    }

    fn lookup(&self, scope: &str, pid: u32, birth: &str) -> Option<usize> {
        if self.scope.as_deref() != Some(scope) {
            return None;
        }
        let index = self.procs.binary_search_by_key(&pid, |p| p.pid).ok()?;
        let process = &self.procs[index];
        (process.birth_id == birth).then_some(index)
    }
}

#[cfg(test)]
impl History {
    pub(super) fn append_sample(&mut self, reading: &mut Reading) {
        let point = reading.history.points.pop_back().unwrap();
        self.append(point, reading.history.io[1].clone());
        reading.history = self.clone();
    }

    pub(super) fn set_cpus(&mut self, cpus: CpuReadings) {
        Arc::get_mut(self.points.back_mut().unwrap()).unwrap().cpus = cpus;
    }

    pub(super) fn activity_mut(&mut self) -> &mut Activity {
        &mut Arc::get_mut(self.points.back_mut().unwrap())
            .unwrap()
            .activity
    }

    pub(super) fn graphics_mut(&mut self) -> &mut gpu::Reading {
        &mut Arc::get_mut(self.points.back_mut().unwrap())
            .unwrap()
            .graphics
    }
}

impl History {
    // Both points come from the collector timeline, even on paused tables
    // or when the UI skipped a reading. All rows share the same interval.
    fn disk_delta(
        &self,
        scope: Option<&str>,
        process: &ProcessInfo,
        key: SortKey,
    ) -> Option<(u64, f64)> {
        let mut points = self.points.iter().rev();
        let now = points.next()?;
        let before = points.next()?;
        let elapsed = now.at.checked_duration_since(before.at)?.as_secs_f64();
        if elapsed == 0.0 {
            return None;
        }
        let counter = |point: &Point, io: &[DiskCounters]| {
            let index = point.lookup(scope?, process.pid, process.birth_id.as_deref()?)?;
            let p = io.get(index)?;
            match key {
                SortKey::Read => p.read,
                SortKey::Write => p.written,
                _ => None,
            }
        };
        Some((
            counter(now, &self.io[1])?.checked_sub(counter(before, &self.io[0])?)?,
            elapsed,
        ))
    }

    pub(super) fn disk_rate(
        &self,
        data: &Collection,
        process: &ProcessInfo,
        key: SortKey,
    ) -> Option<f64> {
        let (bytes, seconds) = self.disk_delta(data.metadata.scope_id.as_deref(), process, key)?;
        Some(bytes as f64 / seconds)
    }

    pub(super) fn push(
        &mut self,
        at: Instant,
        data: &Collection,
        memory: &Memory,
        activity: Activity,
        graphics: gpu::Reading,
        cpus: CpuReadings,
    ) {
        let system = &data.system;
        // One index per sample, shared by every visible process trace.
        let mut rows: Vec<_> = data
            .processes
            .iter()
            .filter_map(|p| Some((p, p.birth_id.as_deref()?)))
            .collect();
        rows.sort_unstable_by_key(|(p, _)| p.pid);
        let (procs, io): (Vec<_>, Vec<_>) = rows
            .into_iter()
            .map(|(p, birth)| {
                (
                    ProcPoint {
                        pid: p.pid,
                        birth_id: birth.into(),
                        cpu: p.cpu_percent,
                        rss: p.rss_bytes,
                    },
                    DiskCounters {
                        read: p.io_read_bytes,
                        written: p.io_written_bytes,
                    },
                )
            })
            .unzip();
        // Use each sample's capacity: macOS can grow swap during the window.
        let percent =
            |used: u64, total: u64| (total > 0).then(|| 100. * used as f32 / total as f32);
        self.append(
            Arc::new(Point {
                cache: memory
                    .cached
                    .and_then(|bytes| percent(bytes, system.memory_total_bytes)),
                swap: memory.swap.as_ref().and_then(|s| percent(s.used, s.total)),
                at,
                cpus,
                cpu: system.cpu_percent,
                ram: (system.memory_total_bytes > 0).then_some(system.memory_used_percent),
                graphics,
                activity,
                scope: data.metadata.scope_id.clone(),
                procs,
            }),
            io.into(),
        );
    }

    fn append(&mut self, next: Arc<Point>, io: Arc<[DiskCounters]>) {
        self.io[0] = std::mem::replace(&mut self.io[1], io);
        // Even after a long stall, the immediately preceding observation is
        // still the disk-counter baseline. Graph windows exclude it by age.
        while self.points.len() > 1 && next.at.duration_since(self.points[0].at) >= HISTORY {
            self.points.pop_front();
        }
        self.points.push_back(next);
    }

    pub(super) fn peaks(
        &self,
        metric: Metric<'_>,
        count: usize,
        window_secs: usize,
    ) -> Vec<Option<f32>> {
        Self::bin(
            self.points.iter().map(|point| (point.at, point)),
            count,
            window_secs,
            |point| match metric {
                Metric::Cpu => point.cpu,
                Metric::LogicalCpu(index, name) => point
                    .cpus
                    .get(index)
                    .filter(|(id, _)| id == name)
                    .or_else(|| point.cpus.iter().find(|(id, _)| id == name))
                    .and_then(|(_, load)| *load),
                Metric::Ram => point.ram,
                Metric::Cache => point.cache,
                Metric::Swap => point.swap,
                Metric::Gpu(id, counter) => point.graphics.percent(id, counter),
                Metric::Incoming(series) => series
                    .rates(&point.activity)
                    .incoming
                    .map(|rate| rate as f32),
                Metric::Outgoing(series) => series
                    .rates(&point.activity)
                    .outgoing
                    .map(|rate| rate as f32),
                Metric::ProcessCpu(id) => point.process(id).and_then(|p| p.cpu),
                Metric::ProcessRam(id) => point.process(id).and_then(|p| p.rss.map(|v| v as f32)),
            },
        )
    }

    fn bin<T>(
        points: impl DoubleEndedIterator<Item = (Instant, T)>,
        count: usize,
        window_secs: usize,
        value: impl Fn(T) -> Option<f32>,
    ) -> Vec<Option<f32>> {
        let count = count.min(window_secs);
        let window = Duration::from_secs(window_secs as u64);
        let mut bins: Vec<Option<f32>> = vec![None; count];
        let mut points = points.rev().peekable();
        let Some(latest) = points.peek().map(|(at, _)| *at).filter(|_| count > 0) else {
            return bins;
        };
        for (at, point) in points {
            // Snap to the nearest collection slot so small scheduling jitter
            // doesn't turn consecutive observations into a gap and a peak.
            let age = latest.duration_since(at).as_nanos();
            let step = PERIOD.as_nanos();
            let slot_age = ((age + step / 2) / step) * step;
            if slot_age >= window.as_nanos() {
                break;
            }
            let from_right = (slot_age * count as u128 / window.as_nanos()) as usize;
            if let Some(value) = value(point).filter(|n| n.is_finite()) {
                let bin = &mut bins[count - 1 - from_right];
                *bin = Some(bin.map_or(value, |prev| prev.max(value)));
            }
        }
        bins
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Identity {
    pub scope: String,
    pub process: ProcessIdentity,
}

impl Identity {
    pub(super) fn new(data: &Collection, process: &ProcessInfo) -> Option<Self> {
        Some(Self {
            scope: data.metadata.scope_id.clone()?,
            process: ProcessIdentity {
                pid: process.pid,
                birth_id: process.birth_id.clone()?,
            },
        })
    }

    pub(super) fn find<'a>(&self, data: &'a Collection) -> Option<&'a ProcessInfo> {
        data.processes.iter().find(|p| self.matches(data, p))
    }

    pub(super) fn matches(&self, data: &Collection, process: &ProcessInfo) -> bool {
        data.metadata.scope_id.as_deref() == Some(self.scope.as_str())
            && process.pid == self.process.pid
            && process.birth_id.as_deref() == Some(self.process.birth_id.as_str())
    }
}

#[derive(Clone, Copy)]
pub(super) enum Detail<'a> {
    Live(&'a ProcessInfo),
    Frozen(&'a ProcessInfo),
    Exited(&'a ProcessInfo),
    Unavailable(&'a ProcessInfo),
}

enum Target {
    Tracked(Identity, Option<Box<LastSeen>>),
    // When continuity cannot be verified, show only the explicitly selected reading.
    Frozen(Box<ProcessInfo>),
}

struct LastSeen {
    process: ProcessInfo,
    command: Option<CommandReading>,
    trace: Vec<(Instant, [Option<f32>; 2])>,
    rates: [Option<f64>; 2],
    collected_at: String,
    exited: bool,
}

impl LastSeen {
    fn capture(
        id: &Identity,
        process: &ProcessInfo,
        data: &Collection,
        history: &History,
        command: Option<CommandReading>,
    ) -> Box<Self> {
        let trace = history
            .points
            .iter()
            .map(|point| {
                let values = point
                    .process(id)
                    .map_or([None; 2], |p| [p.cpu, p.rss.map(|n| n as f32)]);
                (point.at, values)
            })
            .collect();
        Box::new(Self {
            process: process.clone(),
            command: command.filter(|c| c.target == *id),
            trace,
            rates: [SortKey::Read, SortKey::Write].map(|key| history.disk_rate(data, process, key)),
            collected_at: data.metadata.collected_at.clone(),
            exited: false,
        })
    }
}

impl Reading {
    fn confirms_exit(&self, id: &Identity) -> bool {
        self.exited.as_ref() == Some(id)
            || (self.data.metadata.scope_id.as_ref() == Some(&id.scope)
                && self.data.processes.iter().any(|p| {
                    p.pid == id.process.pid
                        && p.birth_id
                            .as_ref()
                            .is_some_and(|birth| birth != &id.process.birth_id)
                }))
    }
}

#[derive(Default)]
enum Focus {
    #[default]
    Overview,
    Graphs,
    Cpus {
        offset: usize,
        from_graphs: bool,
    },
    Gpu {
        offset: usize,
        from_graphs: bool,
    },
    Activity(ActivityFocus),
    Filesystems {
        disk: ActivityFocus,
        cursor: usize,
    },
    Process(Target),
}

struct ActivityFocus {
    from_graphs: bool,
    resource: Resource,
    selected: Option<(DeviceKey, String)>,
    // Keep the last observed rank so navigation can continue if a selected
    // device disappears without silently selecting its replacement.
    rank: usize,
}

struct Search {
    filter: String,
    selection: Option<Identity>,
    cursor: Option<usize>,
}

#[derive(Clone, Copy)]
pub(super) enum ProcessFilter<'a> {
    Name(&'a str),
    Pid(Option<u32>),
    User(&'a str),
}

impl<'a> ProcessFilter<'a> {
    fn parse(input: &'a str) -> Self {
        match input.split_once(':') {
            Some(("pid", pid)) => Self::Pid(pid.parse().ok()),
            Some(("user", user)) => Self::User(user),
            _ => Self::Name(input),
        }
    }

    pub fn is_empty(self) -> bool {
        matches!(self, Self::Name(""))
    }

    pub fn matches(self, process: &ProcessInfo) -> bool {
        match self {
            Self::Name("") => true,
            Self::Name(name) => process.name_matches(name),
            Self::Pid(pid) => pid == Some(process.pid),
            Self::User(user) => !user.is_empty() && process.user_matches(user),
        }
    }
}

pub(super) struct App {
    window_secs: usize,
    pub reading: Option<Reading>,
    pub visible: Vec<Row>,
    pub tree: Tree,
    pub sort: SortKey,
    pub reversed: bool,
    // Only the table is paused. Details and system graphs use the newest reading.
    pub paused: Option<(Collection, History)>,
    pub filter: String,
    pub stale: bool,
    pub detail_offset: usize,
    pub help_offset: Option<usize>,
    focus: Focus,
    hold_until: Option<Instant>,
    // Until the user moves, the first row always follows the ranking.
    cursor: Option<usize>,
    before_search: Option<Search>,
}

impl Default for App {
    fn default() -> Self {
        Self {
            reading: None,
            visible: Vec::new(),
            tree: Tree::default(),
            sort: SortKey::Cpu,
            reversed: false,
            paused: None,
            filter: String::new(),
            stale: false,
            detail_offset: 0,
            help_offset: None,
            window_secs: HISTORY_SECS,
            focus: Focus::default(),
            cursor: None,
            hold_until: None,
            before_search: None,
        }
    }
}

impl App {
    pub fn window_secs(&self) -> usize {
        self.window_secs
    }

    pub fn observe(&mut self, mut reading: Reading) {
        // Save only the selected record, and only when it disappears.
        if let Focus::Process(Target::Tracked(id, last)) = &mut self.focus
            && !last.as_ref().is_some_and(|snapshot| snapshot.exited)
        {
            if id.find(&reading.data).is_some() {
                *last = None;
            } else {
                if last.is_none()
                    && let Some(previous) = &mut self.reading
                    && let Some(process) = id.find(&previous.data)
                {
                    *last = Some(LastSeen::capture(
                        id,
                        process,
                        &previous.data,
                        &previous.history,
                        previous.command.take(),
                    ));
                }
                if let Some(snapshot) = last {
                    snapshot.exited = reading.confirms_exit(id);
                }
            }
        }
        let activity_focus = match &mut self.focus {
            Focus::Activity(focus) | Focus::Filesystems { disk: focus, .. } => Some(focus),
            _ => None,
        };
        if let Some(focus) = activity_focus
            && let Some((key, _)) = &focus.selected
            && let Some(point) = reading.history.points.back()
            && let Some(rank) = point
                .activity
                .devices(focus.resource)
                .and_then(|rows| rows.iter().position(|device| device.key == *key))
        {
            focus.rank = rank + 1;
        }
        if let Focus::Filesystems { cursor, .. } = &mut self.focus
            && let Filesystems::Ready(next) = &reading.filesystems
        {
            if let Some(Filesystems::Ready(previous)) =
                self.reading.as_ref().map(|r| &r.filesystems)
                && !std::sync::Arc::ptr_eq(previous, next)
                && let Some(selected) = previous.get(*cursor)
                && let Some(rank) = next.iter().position(|row| row.mount == selected.mount)
            {
                *cursor = rank;
            }
            *cursor = (*cursor).min(next.len().saturating_sub(1));
        }
        if self.paused.is_some() {
            self.reading = Some(reading);
            return;
        }
        let selection = self.selection();
        if self.hold_until.is_some_and(|until| reading.at < until)
            && let Some(old) = self.inventory()
            && old.metadata.scope_id.is_some()
            && old.metadata.scope_id == reading.data.metadata.scope_id
        {
            // Keep surviving generations in place, not their stale measurements.
            let ranks: std::collections::HashMap<_, _> = old
                .processes
                .iter()
                .enumerate()
                .filter_map(|(i, p)| Some(((p.pid, p.birth_id.as_deref()?), i)))
                .collect();
            reading.data.processes.sort_by_cached_key(|p| {
                p.birth_id
                    .as_deref()
                    .and_then(|birth| ranks.get(&(p.pid, birth)))
                    .copied()
                    .unwrap_or(usize::MAX)
            });
            self.reading = Some(reading);
            self.project(selection);
            return;
        }
        self.reading = Some(reading);
        self.rank_and_project(selection);
    }

    // Keep the overview slot during brief gaps, never the old counters.
    pub fn recent_gpus(&self) -> Option<(&[gpu::Gpu], bool)> {
        let points = &self.reading.as_ref()?.history.points;
        let latest = points.back()?;
        points
            .iter()
            .rev()
            .take_while(|p| latest.at.duration_since(p.at) <= 5 * PERIOD)
            .find_map(|p| match &p.graphics {
                gpu::Reading::Devices(devices) if !devices.is_empty() => {
                    Some((devices.as_slice(), Arc::ptr_eq(p, latest)))
                }
                _ => None,
            })
    }

    pub fn graphics(&self) -> Option<&gpu::Reading> {
        self.reading
            .as_ref()?
            .history
            .points
            .back()
            .map(|point| &point.graphics)
    }

    pub fn activity(&self) -> Option<&Activity> {
        self.reading
            .as_ref()?
            .history
            .points
            .back()
            .map(|point| &point.activity)
    }

    pub fn active_resource(&self) -> Option<Resource> {
        match &self.focus {
            Focus::Activity(focus) => Some(focus.resource),
            _ => None,
        }
    }

    pub fn devices(&self, resource: Resource) -> Option<&[Device]> {
        self.activity()?.devices(resource)
    }

    pub fn activity_series(&self) -> Option<ActivitySeries> {
        let Focus::Activity(focus) = &self.focus else {
            return None;
        };
        Some(match &focus.selected {
            Some((key, _)) => ActivitySeries::Device(focus.resource, *key),
            None => ActivitySeries::Total(focus.resource),
        })
    }

    pub fn activity_name(&self) -> Option<&str> {
        let Focus::Activity(focus) = &self.focus else {
            return None;
        };
        focus.selected.as_ref().map(|(_, name)| name.as_str())
    }

    pub fn activity_rates(&self, series: ActivitySeries) -> Rates {
        self.activity()
            .map_or_else(Rates::default, |activity| series.rates(activity))
    }

    fn switch_view(&mut self, key: char) {
        // Switching between peers keeps one return destination, not a back stack.
        let return_to_graphs = match &self.focus {
            Focus::Cpus { from_graphs, .. } | Focus::Gpu { from_graphs, .. } => *from_graphs,
            Focus::Activity(focus) | Focus::Filesystems { disk: focus, .. } => focus.from_graphs,
            _ => false,
        };
        let from_graphs = self.graphs() || return_to_graphs;
        let back = if return_to_graphs {
            Focus::Graphs
        } else {
            Focus::Overview
        };
        self.focus = match key {
            'g' if !self.graphs() => Focus::Graphs,
            'c' if self.cpu_offset().is_none() => Focus::Cpus {
                offset: 0,
                from_graphs,
            },
            'v' if self.gpu_offset().is_none() => Focus::Gpu {
                offset: 0,
                from_graphs,
            },
            'd' | 'n' => {
                let resource = if key == 'd' {
                    Resource::Disk
                } else {
                    Resource::Network
                };
                if self.active_resource() == Some(resource) {
                    back
                } else {
                    Focus::Activity(ActivityFocus {
                        resource,
                        selected: None,
                        rank: 0,
                        from_graphs,
                    })
                }
            }
            _ => back,
        };
    }

    fn move_device(&mut self, key: KeyCode) -> bool {
        let Focus::Activity(focus) = &self.focus else {
            return false;
        };
        let devices = self.devices(focus.resource).unwrap_or_default();
        let rank = match key {
            KeyCode::Up | KeyCode::Char('k') => focus.rank.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => focus.rank.saturating_add(1),
            KeyCode::Home | KeyCode::Char('a') => 0,
            KeyCode::End => devices.len(),
            _ => return false,
        }
        .min(devices.len());
        let selected = rank.checked_sub(1).map(|index| {
            let device = &devices[index];
            (device.key, device.name.clone())
        });
        self.focus = Focus::Activity(ActivityFocus {
            resource: focus.resource,
            from_graphs: focus.from_graphs,
            selected,
            rank,
        });
        true
    }

    pub fn table(&self) -> Option<(&Collection, &History)> {
        match &self.paused {
            Some((data, history)) => Some((data, history)),
            None => self.reading.as_ref().map(|r| (&r.data, &r.history)),
        }
    }

    fn inventory(&self) -> Option<&Collection> {
        self.table().map(|(data, _)| data)
    }

    fn selection(&self) -> Option<Identity> {
        let data = self.inventory()?;
        let row = self.visible.get(self.cursor?)?;
        Identity::new(data, &data.processes[row.index])
    }

    fn rank_and_project(&mut self, selection: Option<Identity>) {
        self.hold_until = None;
        let data = self
            .paused
            .as_mut()
            .map(|(data, history)| (data, &*history))
            .or_else(|| self.reading.as_mut().map(|r| (&mut r.data, &r.history)));
        if let Some((data, history)) = data {
            let scope = data.metadata.scope_id.as_deref();
            // Equal intervals: rank exact byte deltas, not rounded display rates.
            let delta = |p: &ProcessInfo| {
                history
                    .disk_delta(scope, p, self.sort)
                    .map(|(bytes, _)| bytes)
            };
            let rows = &mut data.processes;
            match self.sort {
                SortKey::Cpu => ReportSort::Cpu.sort_processes(rows),
                SortKey::Mem => ReportSort::Mem.sort_processes(rows),
                SortKey::Pid => ReportSort::Pid.sort_processes(rows),
                SortKey::Read | SortKey::Write => {
                    rows.sort_by_cached_key(|p| (std::cmp::Reverse(delta(p)), p.pid));
                }
            }
            if self.reversed {
                // Unknown measurements stay last in either direction.
                let known = rows.partition_point(|p| match self.sort {
                    SortKey::Cpu => p.cpu_percent.is_some(),
                    SortKey::Mem => p.rss_bytes.is_some(),
                    SortKey::Read | SortKey::Write => delta(p).is_some(),
                    SortKey::Pid => true,
                });
                rows[..known].reverse();
            }
        }
        self.project(selection);
    }

    // Filtering and tree changes only project the last ranking. Reorder the
    // inventory on a new observation or when the sort key itself changes.
    fn project(&mut self, selection: Option<Identity>) {
        let Some(reading) = &self.reading else {
            return;
        };
        let data = self.paused.as_ref().map_or(&reading.data, |p| &p.0);
        let filter = ProcessFilter::parse(&self.filter);
        self.visible.clear();
        if self.tree.enabled {
            self.tree.project(data, filter, &mut self.visible);
        } else {
            self.visible.extend(
                data.processes
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| filter.matches(p))
                    .map(|(index, _)| Row::flat(index)),
            );
        }
        if self.cursor.is_none() && self.tree.enabled && !filter.is_empty() {
            // Start on the match, not the ancestor shown for context.
            self.cursor = self
                .visible
                .iter()
                .position(|row| filter.matches(&data.processes[row.index]));
        } else if self.cursor.is_some() {
            self.cursor = selection
                .and_then(|id| {
                    self.visible
                        .iter()
                        .position(|row| id.matches(data, &data.processes[row.index]))
                })
                .or_else(|| {
                    // This is a screen position, not continuity of an unverified process.
                    self.visible
                        .len()
                        .checked_sub(1)
                        .zip(self.cursor)
                        .map(|(last, old)| last.min(old))
                });
        }
    }

    pub fn peaks(&self, metric: Metric<'_>, count: usize) -> Vec<Option<f32>> {
        self.reading.as_ref().map_or_else(
            || vec![None; count.min(self.window_secs)],
            |reading| reading.history.peaks(metric, count, self.window_secs),
        )
    }

    pub fn searching(&self) -> bool {
        self.before_search.is_some()
    }

    pub fn graphs(&self) -> bool {
        matches!(self.focus, Focus::Graphs)
    }

    pub fn cpu_offset(&self) -> Option<usize> {
        match self.focus {
            Focus::Cpus { offset, .. } => Some(offset),
            _ => None,
        }
    }

    pub fn gpu_offset(&self) -> Option<usize> {
        match self.focus {
            Focus::Gpu { offset, .. } => Some(offset),
            _ => None,
        }
    }

    pub fn filesystem_cursor(&self) -> Option<usize> {
        match self.focus {
            Focus::Filesystems { cursor, .. } => Some(cursor),
            _ => None,
        }
    }

    pub fn command_target(&self) -> Option<&Identity> {
        match &self.focus {
            Focus::Process(Target::Tracked(id, last))
                if !last.as_ref().is_some_and(|s| s.exited) =>
            {
                Some(id)
            }
            _ => None,
        }
    }

    fn last_seen(&self) -> Option<&LastSeen> {
        match &self.focus {
            Focus::Process(Target::Tracked(_, last)) => last.as_deref(),
            _ => None,
        }
    }

    pub fn process_peaks(&self, cpu: bool, count: usize) -> Vec<Option<f32>> {
        if let Some(last) = self.last_seen() {
            return History::bin(
                last.trace.iter().copied(),
                count,
                self.window_secs,
                |values| values[usize::from(!cpu)],
            );
        }
        let Some(id) = self.command_target() else {
            return vec![];
        };
        self.peaks(
            if cpu {
                Metric::ProcessCpu(id)
            } else {
                Metric::ProcessRam(id)
            },
            count,
        )
    }

    pub fn process_rates(&self, process: &ProcessInfo) -> [Option<f64>; 2] {
        if let Some(last) = self.last_seen() {
            return last.rates;
        }
        [SortKey::Read, SortKey::Write].map(|key| {
            let reading = self.reading.as_ref()?;
            reading.history.disk_rate(&reading.data, process, key)
        })
    }

    pub fn runtime(&self, start: Option<u64>) -> Option<u64> {
        let start = start?;
        let sampled = match self.last_seen() {
            Some(last) => &last.collected_at,
            None => &self.reading.as_ref()?.data.metadata.collected_at,
        };
        let timestamp = sampled.parse::<jiff::Timestamp>().ok()?;
        u64::try_from(timestamp.as_second())
            .ok()?
            .checked_sub(start)
    }

    fn command_reading(&self) -> Option<&CommandReading> {
        if let Some(last) = self.last_seen() {
            return last.command.as_ref();
        }
        let target = self.command_target()?;
        self.reading
            .as_ref()?
            .command
            .as_ref()
            .filter(|c| &c.target == target)
    }

    pub fn threads(&self) -> Option<u32> {
        self.command_reading()?.threads
    }

    pub fn command(&self) -> Command<'_> {
        match self.command_reading() {
            Some(command) => command
                .args
                .as_deref()
                .map_or(Command::Unavailable, Command::Ready),
            None if matches!(self.focus, Focus::Process(Target::Tracked(_, None))) => {
                Command::Loading
            }
            None => Command::Unavailable,
        }
    }

    pub fn scroll(&mut self, key: KeyEvent, max: usize) -> bool {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            return false;
        }
        if self.at_overview() {
            if max == 0 {
                return false;
            }
            let page = max;
            let row = match key.code {
                KeyCode::PageUp => self.cursor().saturating_sub(page),
                KeyCode::PageDown => self.cursor().saturating_add(page),
                _ => return false,
            };
            self.move_to(row);
            return true;
        }
        let offset = if let Some(offset) = &mut self.help_offset {
            offset
        } else {
            match &mut self.focus {
                Focus::Process(_) => &mut self.detail_offset,
                Focus::Filesystems { cursor, .. } => cursor,
                Focus::Cpus { offset, .. } | Focus::Gpu { offset, .. } => offset,
                _ => return false,
            }
        };
        let current = (*offset).min(max);
        *offset = match key.code {
            KeyCode::Up | KeyCode::Char('k') => current.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => current.saturating_add(1).min(max),
            KeyCode::Home => 0,
            KeyCode::End => max,
            _ => return false,
        };
        true
    }

    pub fn detail(&self) -> Option<Detail<'_>> {
        match &self.focus {
            Focus::Process(Target::Frozen(process)) => Some(Detail::Frozen(process)),
            Focus::Process(Target::Tracked(_, Some(last))) => Some(if last.exited {
                Detail::Exited(&last.process)
            } else {
                Detail::Unavailable(&last.process)
            }),
            Focus::Process(Target::Tracked(id, None)) => {
                let data = &self.reading.as_ref()?.data;
                id.find(data).map(Detail::Live)
            }
            _ => None,
        }
    }

    pub fn cursor(&self) -> usize {
        self.cursor.unwrap_or(0)
    }

    fn move_to(&mut self, row: usize) {
        self.hold_until = Some(Instant::now() + Duration::from_millis(1500));
        self.cursor = self.visible.len().checked_sub(1).map(|last| last.min(row));
    }

    fn filter_changed(&mut self) {
        self.hold_until = None;
        self.cursor = None;
        self.project(None);
    }

    fn tree_key(&mut self, key: KeyCode) -> bool {
        let Some(data) = self.inventory() else {
            return false;
        };
        let Some(row) = self.visible.get(self.cursor()).copied() else {
            return false;
        };
        let process = &data.processes[row.index];
        if key == KeyCode::Left
            && row.branch == Branch::Open
            && self.filter.is_empty()
            && let Some(id) = Identity::new(data, process)
        {
            self.tree.close(id.clone());
            self.move_to(self.cursor());
            self.project(Some(id));
            return true;
        }
        match (key, row.branch) {
            (KeyCode::Right, Branch::Open) => self.move_to(self.cursor() + 1),
            (KeyCode::Right, Branch::Closed(_)) => {
                let selection = Identity::new(data, process);
                self.tree.open(process.pid);
                self.move_to(self.cursor());
                self.project(selection);
            }
            (KeyCode::Left, _) => {
                let Some(parent) = row.parent else {
                    return false;
                };
                self.move_to(parent);
            }
            _ => return false,
        }
        true
    }

    pub fn at_overview(&self) -> bool {
        self.help_offset.is_none() && matches!(self.focus, Focus::Overview)
    }

    pub fn key(&mut self, mut key: KeyEvent) -> bool {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            return false;
        }
        if self.searching() {
            match key.code {
                KeyCode::Enter => self.before_search = None,
                KeyCode::Esc => {
                    if let Some(before) = self.before_search.take() {
                        self.filter = before.filter;
                        self.cursor = before.cursor;
                        self.project(before.selection);
                    }
                }
                KeyCode::Up => self.move_to(self.cursor().saturating_sub(1)),
                KeyCode::Down => self.move_to(self.cursor().saturating_add(1)),
                KeyCode::Backspace => {
                    if let Some((start, _)) = self.filter.grapheme_indices(true).next_back() {
                        self.filter.truncate(start);
                        self.filter_changed();
                    }
                }
                KeyCode::Char(c) if !c.is_control() && self.filter.len() + c.len_utf8() <= 256 => {
                    self.filter.push(c);
                    self.filter_changed();
                }
                _ => return false,
            }
            return true;
        }
        if key.code == KeyCode::Char('q') && key.modifiers.is_empty() {
            key.code = KeyCode::Char('b');
        }
        if self.help_offset.is_some() {
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('?' | 'b')) {
                self.help_offset = None;
                return true;
            }
            return false;
        }
        if key.code == KeyCode::Char('h') {
            self.window_secs = match self.window_secs {
                HISTORY_SECS => 15,
                15 => 30,
                _ => HISTORY_SECS,
            };
            return true;
        }
        if key.code == KeyCode::Char('?') {
            // Help overlays the current focus; collection and selection stay live.
            self.help_offset = Some(0);
            return true;
        }
        match (&self.focus, key.code) {
            (Focus::Filesystems { .. }, KeyCode::Esc | KeyCode::Char('b' | 'd' | 'f')) => {
                if let Focus::Filesystems { disk, .. } = std::mem::take(&mut self.focus) {
                    self.focus = Focus::Activity(disk);
                }
                return true;
            }
            (Focus::Activity(focus), KeyCode::Char('f')) if focus.resource == Resource::Disk => {
                if let Focus::Activity(disk) = std::mem::take(&mut self.focus) {
                    self.focus = Focus::Filesystems { disk, cursor: 0 };
                }
                return true;
            }
            _ => {}
        }
        if let KeyCode::Char(view @ ('g' | 'c' | 'v' | 'd' | 'n')) = key.code {
            self.switch_view(view);
            return true;
        }
        if self.move_device(key.code) {
            return true;
        }
        if !matches!(self.focus, Focus::Overview) {
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('b')) {
                self.switch_view('b');
                return true;
            }
            return false;
        }
        match key.code {
            KeyCode::Char('/') => {
                self.before_search = Some(Search {
                    filter: self.filter.clone(),
                    selection: self.selection(),
                    cursor: self.cursor,
                });
            }
            KeyCode::Esc if !self.filter.is_empty() => {
                self.filter.clear();
                self.filter_changed();
            }
            KeyCode::Char('t') => {
                self.move_to(self.cursor());
                let selected = self.selection();
                self.tree.toggle();
                self.project(selected);
            }
            KeyCode::Left | KeyCode::Right if self.tree.enabled => {
                return self.tree_key(key.code);
            }
            KeyCode::Char('p') => {
                if self.paused.is_some() {
                    let selected = self.selection();
                    self.paused = None;
                    self.rank_and_project(selected);
                } else if let Some(r) = &self.reading {
                    self.paused = Some((r.data.clone(), r.history.clone()));
                }
            }
            KeyCode::Char('r') => {
                let selection = self.selection();
                self.reversed = !self.reversed;
                self.rank_and_project(selection);
            }
            KeyCode::Char('s') => {
                let selection = self.selection();
                self.reversed = false;
                self.sort = match self.sort {
                    SortKey::Cpu => SortKey::Mem,
                    SortKey::Mem => SortKey::Pid,
                    SortKey::Pid if cfg!(any(target_os = "linux", target_os = "macos")) => {
                        SortKey::Read
                    }
                    SortKey::Read => SortKey::Write,
                    _ => SortKey::Cpu,
                };
                self.rank_and_project(selection);
            }
            KeyCode::Up | KeyCode::Char('k') => self.move_to(self.cursor().saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.move_to(self.cursor().saturating_add(1)),
            KeyCode::Home => self.move_to(0),
            KeyCode::End => self.move_to(usize::MAX),
            KeyCode::Enter => {
                let Some(data) = self.inventory() else {
                    return false;
                };
                let Some(row) = self.visible.get(self.cursor()) else {
                    return false;
                };
                let process = &data.processes[row.index];
                let target = match Identity::new(data, process) {
                    Some(id) => {
                        // A paused row may already be absent from the current reading.
                        let last = self.paused.as_ref().and_then(|(_, history)| {
                            let current = self.reading.as_ref()?;
                            id.find(&current.data).is_none().then(|| {
                                let mut snapshot =
                                    LastSeen::capture(&id, process, data, history, None);
                                snapshot.exited = current.confirms_exit(&id);
                                snapshot
                            })
                        });
                        Target::Tracked(id, last)
                    }
                    None => Target::Frozen(Box::new(process.clone())),
                };
                self.move_to(self.cursor());
                self.detail_offset = 0;
                self.hold_until = None;
                self.focus = Focus::Process(target);
            }
            _ => return false,
        }
        true
    }
}
