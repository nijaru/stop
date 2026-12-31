use std::cell::RefCell;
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
    // Index in the incoming inventory, before the UI sorts it.
    pub index: usize,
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
    // Share the exact token, not an unchecked PID or a hash of the birth ID.
    birth_id: Arc<compact_str::CompactString>,
    cpu: Option<f32>,
    // Only graphs use historical RSS. The inventory keeps exact byte counts.
    rss: Option<f32>,
}

impl Point {
    fn process(&self, id: &Identity, hint: &mut Option<usize>) -> Option<&ProcPoint> {
        let index = self.lookup(&id.scope, id.process.pid, &id.process.birth_id, *hint)?;
        *hint = Some(index);
        self.procs.get(index)
    }

    fn lookup(&self, scope: &str, pid: u32, birth: &str, hint: Option<usize>) -> Option<usize> {
        if self.scope.as_deref() != Some(scope) {
            return None;
        }
        // Adjacent samples often have the same PID order. A position is
        // only a search hint; scope, PID and birth must still all match.
        let index = match hint {
            Some(i) if self.procs.get(i).is_some_and(|p| p.pid == pid) => i,
            _ => self.procs.binary_search_by_key(&pid, |p| p.pid).ok()?,
        };
        let process = &self.procs[index];
        (process.birth_id.as_str() == birth).then_some(index)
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
            let index = point.lookup(scope?, process.pid, process.birth_id.as_deref()?, None)?;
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
        // Merge the two PID-sorted samples to share unchanged birth strings.
        let mut previous = self
            .points
            .back()
            .filter(|point| point.scope.is_some() && point.scope == data.metadata.scope_id)
            .into_iter()
            .flat_map(|point| &point.procs)
            .peekable();
        let (procs, io): (Vec<_>, Vec<_>) = rows
            .into_iter()
            .map(|(p, birth)| {
                while previous.next_if(|old| old.pid < p.pid).is_some() {}
                let birth_id = previous
                    .next_if(|old| old.pid == p.pid && old.birth_id.as_str() == birth)
                    .map_or_else(|| Arc::new(birth.into()), |old| old.birth_id.clone());
                (
                    ProcPoint {
                        pid: p.pid,
                        birth_id,
                        cpu: p.cpu_percent,
                        rss: p.rss_bytes.map(|bytes| bytes as f32),
                    },
                    DiskCounters {
                        read: p.io_read_bytes,
                        written: p.io_written_bytes,
                    },
                )
            })
            .unzip();
        // Use each sample's capacity: macOS can grow swap during the window.
        let percent = |used: u64, total: u64| match total {
            0 => None,
            _ => Some(100. * used as f32 / total as f32),
        };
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
        let mut hint = None;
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
                Metric::ProcessCpu(id) => point.process(id, &mut hint)?.cpu,
                Metric::ProcessRam(id) => point.process(id, &mut hint)?.rss,
            },
        )
    }

    fn bin<T>(
        points: impl DoubleEndedIterator<Item = (Instant, T)>,
        count: usize,
        window_secs: usize,
        mut value: impl FnMut(T) -> Option<f32>,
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

    pub(super) fn matches(&self, data: &Collection, process: &ProcessInfo) -> bool {
        data.metadata.scope_id.as_deref() == Some(self.scope.as_str())
            && process.pid == self.process.pid
            && process.birth_id.as_deref() == Some(self.process.birth_id.as_str())
    }
}

pub(super) enum Status {
    Live(Identity),
    Unavailable(Identity),
    Exited,
    Frozen,
}

#[derive(Default)]
pub(super) struct WrappedCommand {
    pub width: usize,
    pub text: String,
    pub rows: usize,
}

pub(super) struct Detail {
    pub record: ProcessInfo,
    pub status: Status,
    pub rates: [Option<f64>; 2],
    pub runtime: Option<u64>,
    command: Option<CommandReading>,
    pub wrapped_command: RefCell<WrappedCommand>,
    // Retain only this process's trace when the live timeline moves on.
    trace: Vec<(Instant, [Option<f32>; 2])>,
}

impl Detail {
    fn new(process: &ProcessInfo, data: &Collection, history: &History) -> Self {
        let status = Identity::new(data, process).map_or(Status::Frozen, Status::Live);
        Self {
            record: process.clone(),
            status,
            rates: [SortKey::Read, SortKey::Write].map(|key| history.disk_rate(data, process, key)),
            runtime: process.start_time.and_then(|start| {
                let sampled = data.metadata.collected_at.parse::<jiff::Timestamp>().ok()?;
                u64::try_from(sampled.as_second()).ok()?.checked_sub(start)
            }),
            command: None,
            wrapped_command: RefCell::default(),
            trace: Vec::new(),
        }
    }

    fn target(&self) -> Option<&Identity> {
        match &self.status {
            Status::Live(id) | Status::Unavailable(id) => Some(id),
            Status::Exited | Status::Frozen => None,
        }
    }

    fn freeze(&mut self, history: &History, exited: bool) {
        if let Status::Live(id) = &self.status {
            let mut hint = None;
            self.trace = history
                .points
                .iter()
                .map(|point| {
                    let values = point
                        .process(id, &mut hint)
                        .map_or([None; 2], |p| [p.cpu, p.rss]);
                    (point.at, values)
                })
                .collect();
            if !exited {
                self.status = Status::Unavailable(id.clone());
            }
        }
        if exited {
            self.status = Status::Exited;
        }
    }

    fn observe(&mut self, reading: &mut Reading, previous: &History) {
        let Some(id) = self.target() else { return };
        let data = &reading.data;
        let confirmed = reading.exited.as_ref() == Some(id);
        let rows = &data.processes;
        let incoming = reading.command.take().filter(|c| &c.target == id);
        let row = incoming
            .as_ref()
            .and_then(|c| rows.get(c.index))
            .filter(|p| id.matches(data, p))
            .or_else(|| rows.iter().find(|p| p.pid == id.process.pid));
        let Some(process) = row.filter(|p| id.matches(data, p)) else {
            let reused = data.metadata.scope_id.as_ref() == Some(&id.scope)
                && row.is_some_and(|p| p.birth_id.is_some());
            self.freeze(previous, confirmed || reused);
            return;
        };
        let mut next = Self::new(process, data, &reading.history);
        next.command = incoming;
        if confirmed {
            // Exit between inventory and detail reads: keep any previously
            // observed fields that could no longer be read.
            if let Some(old) = self.command.take() {
                if let Some(new) = &mut next.command {
                    new.args = new.args.take().or(old.args);
                    new.threads = new.threads.or(old.threads);
                } else {
                    next.command = Some(old);
                }
            }
            next.freeze(&reading.history, true);
        }
        // A verified process can exec or rewrite its title between samples.
        // Reuse presentation only, never the previous command observation.
        if self.record.name == next.record.name
            && let (Command::Ready(old), Command::Ready(new)) = (self.command(), next.command())
            && old == new
        {
            next.wrapped_command = std::mem::take(&mut self.wrapped_command);
        }
        *self = next;
    }

    pub fn threads(&self) -> Option<u32> {
        self.command.as_ref()?.threads
    }

    pub fn command(&self) -> Command<'_> {
        match &self.command {
            Some(command) => command
                .args
                .as_deref()
                .map_or(Command::Unavailable, Command::Ready),
            None if matches!(self.status, Status::Live(_)) => Command::Loading,
            None => Command::Unavailable,
        }
    }

    pub fn peaks(&self, app: &App, cpu: bool, count: usize) -> Vec<Option<f32>> {
        if let Status::Live(id) = &self.status {
            return app.peaks(
                if cpu {
                    Metric::ProcessCpu(id)
                } else {
                    Metric::ProcessRam(id)
                },
                count,
            );
        }
        History::bin(
            self.trace.iter().copied(),
            count,
            app.window_secs,
            |values| values[usize::from(!cpu)],
        )
    }
}

#[derive(Default)]
pub(super) enum Focus {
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
    Process(Box<Detail>),
}

pub(super) struct ActivityFocus {
    from_graphs: bool,
    resource: Resource,
    selected: Option<(DeviceKey, String)>,
    // Keep the last observed rank so navigation can continue if a selected
    // device disappears without silently selecting its replacement.
    rank: usize,
}

impl ActivityFocus {
    pub fn series(&self) -> ActivitySeries {
        match &self.selected {
            Some((key, _)) => ActivitySeries::Device(self.resource, *key),
            None => ActivitySeries::Total(self.resource),
        }
    }
}

struct Search {
    finish_on_empty: bool,
    filter: String,
    selection: Option<Identity>,
    following: Option<Identity>,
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

/// Geometry of the last frame, in logical rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Scroll {
    pub max: usize,
    pub page: usize,
}

impl Scroll {
    pub fn lines(max: usize) -> Self {
        Self { max, page: 0 }
    }

    pub fn list(page: usize) -> Self {
        Self { max: 0, page }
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
    pub focus: Focus,
    pub following: Option<Identity>,
    follow_failed_at: Option<Instant>,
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
            following: None,
            follow_failed_at: None,
            before_search: None,
        }
    }
}

impl App {
    pub fn window_secs(&self) -> usize {
        self.window_secs
    }

    pub fn observe(&mut self, mut reading: Reading) {
        if let Focus::Process(detail) = &mut self.focus
            && let Some(previous) = &self.reading
        {
            detail.observe(&mut reading, &previous.history);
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
        self.reading = Some(reading);
        self.rank_and_project();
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

    #[cfg(test)]
    pub fn activity_series(&self) -> Option<ActivitySeries> {
        let Focus::Activity(focus) = &self.focus else {
            return None;
        };
        Some(focus.series())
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
        let row = self.visible.get(self.highlighted_row()?)?;
        Identity::new(data, &data.processes[row.index])
    }

    fn rank_and_project(&mut self) {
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
        self.project(None);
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
        let target = self
            .following
            .as_ref()
            .or(selection.as_ref())
            .or_else(|| self.command_target());
        if self.cursor.is_none() && target.is_none() && self.tree.enabled && !filter.is_empty() {
            // Start on the match, not the ancestor shown for context.
            self.cursor = self
                .visible
                .iter()
                .position(|row| filter.matches(&data.processes[row.index]));
        } else if self.cursor.is_some() || target.is_some() {
            let rank = target.and_then(|id| {
                self.visible
                    .iter()
                    .position(|row| id.matches(data, &data.processes[row.index]))
            });
            if rank.is_none() {
                self.following = None;
            }
            self.cursor = rank.or_else(|| {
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

    pub fn command_target(&self) -> Option<&Identity> {
        self.detail()?.target()
    }

    pub fn scroll(&mut self, key: KeyEvent, Scroll { max, page }: Scroll) -> bool {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            return false;
        }
        // Scroll runs before key dispatch. The editor owns j/k in details.
        if self.searching() && self.detail().is_some() {
            return false;
        }
        if self.at_overview() {
            if page == 0 || self.visible.is_empty() {
                return false;
            }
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
                Focus::Process(_) if matches!(key.code, KeyCode::Up | KeyCode::Down) => {
                    return false;
                }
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
            KeyCode::PageUp if page > 0 => current.saturating_sub(page),
            KeyCode::PageDown if page > 0 => current.saturating_add(page).min(max),
            KeyCode::Home => 0,
            KeyCode::End => max,
            _ => return false,
        };
        *offset != current
    }

    pub fn detail(&self) -> Option<&Detail> {
        match &self.focus {
            Focus::Process(detail) => Some(detail),
            _ => None,
        }
    }

    pub fn cursor(&self) -> usize {
        self.cursor.unwrap_or(0)
    }

    // A rank is enough to resume browsing, but never identifies the subject
    // of the detail panel after an exit, filter change or missed observation.
    pub fn highlighted_row(&self) -> Option<usize> {
        let rank = self.cursor();
        if let Some(detail) = self.detail() {
            let data = self.inventory()?;
            let row = self.visible.get(rank)?;
            if !detail.target()?.matches(data, &data.processes[row.index]) {
                return None;
            }
        }
        Some(rank)
    }

    pub fn follow_failed(&self) -> bool {
        self.follow_failed_at
            .is_some_and(|at| at.elapsed() < 2 * PERIOD)
    }

    fn move_to(&mut self, row: usize) {
        self.follow_failed_at = None;
        self.following = None;
        self.cursor = self.visible.len().checked_sub(1).map(|last| last.min(row));
    }

    fn inspect(&mut self, rank: usize) -> bool {
        let Some((data, history)) = self.table() else {
            return false;
        };
        let Some(row) = self.visible.get(rank) else {
            return false;
        };
        let mut detail = Detail::new(&data.processes[row.index], data, history);
        if let (Some((_, paused)), Some(current)) = (&self.paused, &mut self.reading) {
            detail.observe(current, paused);
        }
        self.cursor = Some(rank);
        self.detail_offset = 0;
        self.focus = Focus::Process(Box::new(detail));
        true
    }

    fn start_search(&mut self, key: KeyCode) -> bool {
        let erase = key == KeyCode::Backspace;
        self.before_search = Some(Search {
            finish_on_empty: erase,
            filter: self.filter.clone(),
            selection: self.selection(),
            following: self.following.clone(),
            cursor: self.cursor,
        });
        if erase {
            return self.edit_filter(key);
        }
        true
    }

    fn shorten_filter(&mut self, end: usize) {
        let selection = self.command_target().cloned().or_else(|| self.selection());
        self.filter.truncate(end);
        self.project(selection);
        // Only direct Backspace finishes on empty. An explicit editor can replace the query.
        if end == 0
            && self
                .before_search
                .as_ref()
                .is_some_and(|s| s.finish_on_empty)
        {
            self.before_search = None;
        }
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

    fn edit_filter(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Enter => self.before_search = None,
            KeyCode::Esc => {
                if let Some(before) = self.before_search.take() {
                    self.filter = before.filter;
                    self.following = before.following;
                    self.cursor = before.cursor;
                    self.project(before.selection);
                }
            }
            KeyCode::Up if self.at_overview() => self.move_to(self.cursor().saturating_sub(1)),
            KeyCode::Down if self.at_overview() => self.move_to(self.cursor().saturating_add(1)),
            KeyCode::Backspace => {
                if let Some((start, _)) = self.filter.grapheme_indices(true).next_back() {
                    self.shorten_filter(start);
                }
            }
            KeyCode::Char(c) if !c.is_control() && self.filter.len() + c.len_utf8() <= 256 => {
                self.filter.push(c);
                self.following = None;
                self.cursor = None;
                self.project(None);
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
        self.follow_failed_at = None;
        if self.searching() {
            return self.edit_filter(key.code);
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
        if matches!(self.focus, Focus::Overview | Focus::Process(_)) {
            match key.code {
                KeyCode::Char('/' | 'f') => return self.start_search(key.code),
                KeyCode::Backspace if !self.filter.is_empty() => {
                    return self.start_search(key.code);
                }
                _ => {}
            }
        }
        if self.detail().is_some() && matches!(key.code, KeyCode::Up | KeyCode::Down) {
            let rank = match (self.cursor, key.code) {
                (Some(row), KeyCode::Up) => row.checked_sub(1),
                (Some(row), _) => Some(row + 1),
                (None, KeyCode::Up) => self.visible.len().checked_sub(1),
                (None, _) => Some(0),
            };
            if rank.is_some_and(|row| self.inspect(row)) {
                self.following = None;
                return true;
            }
            return false;
        }
        if !matches!(self.focus, Focus::Overview) {
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('b')) {
                self.switch_view('b');
                return true;
            }
            return false;
        }
        match key.code {
            KeyCode::Esc if !self.filter.is_empty() => self.shorten_filter(0),
            KeyCode::Char('F') => {
                if self.following.take().is_none() && !self.visible.is_empty() {
                    self.move_to(self.cursor());
                    self.following = self.selection();
                    if self.following.is_none() {
                        self.follow_failed_at = Some(Instant::now());
                    }
                }
            }
            KeyCode::Char('t') => {
                self.cursor = (!self.visible.is_empty()).then_some(self.cursor());
                let selected = self.selection();
                self.tree.toggle();
                self.project(selected);
            }
            KeyCode::Left | KeyCode::Right if self.tree.enabled => {
                return self.tree_key(key.code);
            }
            KeyCode::Char('p') => {
                if self.paused.is_some() {
                    self.paused = None;
                    self.rank_and_project();
                } else if let Some(r) = &self.reading {
                    self.paused = Some((r.data.clone(), r.history.clone()));
                }
            }
            KeyCode::Char('r') => {
                self.reversed = !self.reversed;
                self.rank_and_project();
            }
            KeyCode::Char('s') => {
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
                self.rank_and_project();
            }
            KeyCode::Up | KeyCode::Char('k') => self.move_to(self.cursor().saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.move_to(self.cursor().saturating_add(1)),
            KeyCode::Home => self.move_to(0),
            KeyCode::End => self.move_to(usize::MAX),
            KeyCode::Enter => return self.inspect(self.cursor()),
            _ => return false,
        }
        true
    }
}
