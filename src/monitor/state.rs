use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use stop::collector::Collection;
use stop::model::{ProcessIdentity, ProcessInfo, SortKey};

use super::activity::{Activity, Rates, Resource};

pub(super) const PERIOD: Duration = Duration::from_secs(1);
pub(super) const HISTORY_SECS: usize = 60;
const HISTORY: Duration = Duration::from_secs(HISTORY_SECS as u64);

pub(super) struct Reading {
    pub at: Instant,
    pub data: Collection,
    pub activity: Activity,
    pub command: Option<CommandReading>,
}

pub(super) struct CommandReading {
    pub target: Identity,
    pub args: Option<Vec<String>>,
}

pub(super) enum Command<'a> {
    Loading,
    Unavailable,
    Ready(&'a [String]),
}

#[derive(Clone, Copy)]
pub(super) enum Metric {
    Cpu,
    Ram,
    Incoming(Resource),
    Outgoing(Resource),
}

#[derive(Default)]
struct History(VecDeque<Point>);

struct Point {
    at: Instant,
    cpu: Option<f32>,
    ram: Option<f32>,
    disk: Rates,
    network: Rates,
}

impl History {
    fn push(&mut self, reading: &Reading) {
        while self
            .0
            .front()
            .is_some_and(|point| reading.at.duration_since(point.at) >= HISTORY)
        {
            self.0.pop_front();
        }
        let system = &reading.data.system;
        self.0.push_back(Point {
            at: reading.at,
            cpu: system.cpu_percent,
            ram: (system.memory_total_bytes > 0).then_some(system.memory_used_percent),
            disk: reading.activity.rates(Resource::Disk),
            network: reading.activity.rates(Resource::Network),
        });
    }

    fn peaks(&self, metric: Metric, count: usize) -> Vec<Option<f32>> {
        let mut bins: Vec<Option<f32>> = vec![None; count];
        let Some(latest) = self.0.back().filter(|_| count > 0) else {
            return bins;
        };
        for point in &self.0 {
            // Snap to the nearest collection slot so small scheduling jitter
            // doesn't turn consecutive observations into a gap and a peak.
            let age = latest.at.duration_since(point.at).as_nanos();
            let step = PERIOD.as_nanos();
            let slot_age = ((age + step / 2) / step) * step;
            let from_right = (slot_age * count as u128 / HISTORY.as_nanos()) as usize;
            let value = match metric {
                Metric::Cpu => point.cpu,
                Metric::Ram => point.ram,
                Metric::Incoming(Resource::Disk) => point.disk.incoming.map(|rate| rate as f32),
                Metric::Outgoing(Resource::Disk) => point.disk.outgoing.map(|rate| rate as f32),
                Metric::Incoming(Resource::Network) => {
                    point.network.incoming.map(|rate| rate as f32)
                }
                Metric::Outgoing(Resource::Network) => {
                    point.network.outgoing.map(|rate| rate as f32)
                }
            };
            if from_right < count
                && let Some(value) = value.filter(|n| n.is_finite())
            {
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
    fn new(data: &Collection, process: &ProcessInfo) -> Option<Self> {
        Some(Self {
            scope: data.metadata.scope_id.clone()?,
            process: ProcessIdentity {
                pid: process.pid,
                birth_id: process.birth_id.clone()?,
            },
        })
    }

    fn matches(&self, data: &Collection, process: &ProcessInfo) -> bool {
        data.metadata.scope_id.as_deref() == Some(self.scope.as_str())
            && process.pid == self.process.pid
            && process.birth_id.as_deref() == Some(self.process.birth_id.as_str())
    }
}

#[derive(Clone, Copy)]
pub(super) enum Detail<'a> {
    Live(&'a ProcessInfo),
    Frozen(&'a ProcessInfo),
    Gone(u32),
}

enum Target {
    Live(Identity),
    // When continuity cannot be verified, show only the explicitly selected reading.
    Frozen(Box<ProcessInfo>),
}

#[derive(Default)]
enum Focus {
    #[default]
    Overview,
    Graphs,
    Activity(Resource),
    Process(Target),
}

struct Search {
    filter: String,
    selection: Option<Identity>,
    cursor: Option<usize>,
}

pub(super) struct App {
    pub reading: Option<Reading>,
    pub visible: Vec<usize>,
    pub sort: SortKey,
    pub filter: String,
    pub stale: bool,
    pub activity_offset: usize,
    pub detail_offset: usize,
    history: History,
    focus: Focus,
    // Until the user moves, the first row always follows the ranking.
    cursor: Option<usize>,
    before_search: Option<Search>,
}

impl Default for App {
    fn default() -> Self {
        Self {
            reading: None,
            visible: Vec::new(),
            sort: SortKey::Cpu,
            filter: String::new(),
            stale: false,
            activity_offset: 0,
            detail_offset: 0,
            history: History::default(),
            focus: Focus::default(),
            cursor: None,
            before_search: None,
        }
    }
}

impl App {
    pub fn observe(&mut self, reading: Reading) {
        let selection = self.selection();
        self.history.push(&reading);
        self.reading = Some(reading);
        self.rebuild(selection);
        if let Some(resource) = self.active_resource() {
            self.scroll_devices(resource, self.activity_offset);
        }
    }

    pub fn activity(&self) -> Option<&Activity> {
        self.reading.as_ref().map(|reading| &reading.activity)
    }

    pub fn active_resource(&self) -> Option<Resource> {
        match self.focus {
            Focus::Activity(resource) => Some(resource),
            _ => None,
        }
    }

    fn open_resource(&mut self, resource: Resource) {
        if self.active_resource() != Some(resource) {
            self.activity_offset = 0;
            self.focus = Focus::Activity(resource);
        }
    }

    fn scroll_devices(&mut self, resource: Resource, offset: usize) {
        let len = self
            .activity()
            .and_then(|a| a.devices(resource))
            .map_or(0, |rows| rows.len());
        self.activity_offset = offset.min(len.saturating_sub(1));
    }

    fn selection(&self) -> Option<Identity> {
        let data = &self.reading.as_ref()?.data;
        let index = self.visible.get(self.cursor?)?;
        Identity::new(data, &data.processes[*index])
    }

    fn rebuild(&mut self, selection: Option<Identity>) {
        let Some(reading) = &mut self.reading else {
            return;
        };
        let data = &mut reading.data;
        self.sort.sort_processes(&mut data.processes);
        let filter = self.filter.to_lowercase();
        self.visible.clear();
        self.visible.extend(
            data.processes
                .iter()
                .enumerate()
                .filter(|(_, p)| filter.is_empty() || p.name.to_lowercase().contains(&filter))
                .map(|(i, _)| i),
        );
        if self.cursor.is_some() {
            self.cursor = selection
                .and_then(|id| {
                    self.visible
                        .iter()
                        .position(|&i| id.matches(data, &data.processes[i]))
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

    pub fn peaks(&self, metric: Metric, count: usize) -> Vec<Option<f32>> {
        self.history.peaks(metric, count)
    }

    pub fn searching(&self) -> bool {
        self.before_search.is_some()
    }

    pub fn graphs(&self) -> bool {
        matches!(self.focus, Focus::Graphs)
    }

    pub fn command_target(&self) -> Option<&Identity> {
        match &self.focus {
            Focus::Process(Target::Live(id)) => Some(id),
            _ => None,
        }
    }

    pub fn command(&self) -> Command<'_> {
        let Some(target) = self.command_target() else {
            return Command::Unavailable;
        };
        if let Some(command) = self
            .reading
            .as_ref()
            .and_then(|reading| reading.command.as_ref())
            && command.target == *target
        {
            return command
                .args
                .as_deref()
                .map_or(Command::Unavailable, Command::Ready);
        }
        Command::Loading
    }

    pub fn scroll_detail(&mut self, key: KeyEvent, max: usize) -> bool {
        if !matches!(self.focus, Focus::Process(_))
            || key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            return false;
        }
        let offset = self.detail_offset.min(max);
        self.detail_offset = match key.code {
            KeyCode::Up | KeyCode::Char('k') => offset.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => offset.saturating_add(1).min(max),
            KeyCode::Home => 0,
            KeyCode::End => max,
            _ => return false,
        };
        true
    }

    pub fn detail(&self) -> Option<Detail<'_>> {
        match &self.focus {
            Focus::Process(Target::Frozen(process)) => Some(Detail::Frozen(process)),
            Focus::Process(Target::Live(id)) => {
                let data = &self.reading.as_ref()?.data;
                Some(
                    data.processes
                        .iter()
                        .find(|p| id.matches(data, p))
                        .map_or(Detail::Gone(id.process.pid), Detail::Live),
                )
            }
            _ => None,
        }
    }

    pub fn cursor(&self) -> usize {
        self.cursor.unwrap_or(0)
    }

    fn move_to(&mut self, row: usize) {
        self.cursor = self.visible.len().checked_sub(1).map(|last| last.min(row));
    }

    fn filter_changed(&mut self) {
        self.cursor = None;
        self.rebuild(None);
    }

    pub fn key(&mut self, key: KeyEvent) -> bool {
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
                        self.rebuild(before.selection);
                    }
                }
                KeyCode::Up => self.move_to(self.cursor().saturating_sub(1)),
                KeyCode::Down => self.move_to(self.cursor().saturating_add(1)),
                KeyCode::Backspace => {
                    self.filter.pop();
                    self.filter_changed();
                }
                KeyCode::Char(c) if !c.is_control() && self.filter.len() < 256 => {
                    self.filter.push(c);
                    self.filter_changed();
                }
                _ => return false,
            }
            return true;
        }
        if let KeyCode::Char(key @ ('d' | 'n')) = key.code {
            self.open_resource(if key == 'd' {
                Resource::Disk
            } else {
                Resource::Network
            });
            return true;
        }
        if let Some(resource) = self.active_resource() {
            let offset = match key.code {
                KeyCode::Up | KeyCode::Char('k') => Some(self.activity_offset.saturating_sub(1)),
                KeyCode::Down | KeyCode::Char('j') => Some(self.activity_offset.saturating_add(1)),
                KeyCode::Home => Some(0),
                KeyCode::End => Some(usize::MAX),
                _ => None,
            };
            if let Some(offset) = offset {
                self.scroll_devices(resource, offset);
                return true;
            }
        }
        if !matches!(self.focus, Focus::Overview) {
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('b')) {
                self.focus = Focus::Overview;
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
            KeyCode::Char('g') => self.focus = Focus::Graphs,
            KeyCode::Char('s') => {
                let selection = self.selection();
                self.sort = match self.sort {
                    SortKey::Cpu => SortKey::Mem,
                    SortKey::Mem => SortKey::Pid,
                    _ => SortKey::Cpu,
                };
                self.rebuild(selection);
            }
            KeyCode::Up | KeyCode::Char('k') => self.move_to(self.cursor().saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.move_to(self.cursor().saturating_add(1)),
            KeyCode::Home => self.move_to(0),
            KeyCode::End => self.move_to(usize::MAX),
            KeyCode::Enter => {
                let Some(data) = self.reading.as_ref().map(|r| &r.data) else {
                    return false;
                };
                let Some(&index) = self.visible.get(self.cursor()) else {
                    return false;
                };
                let process = &data.processes[index];
                let target = match Identity::new(data, process) {
                    Some(id) => Target::Live(id),
                    None => Target::Frozen(Box::new(process.clone())),
                };
                self.move_to(self.cursor());
                self.detail_offset = 0;
                self.focus = Focus::Process(target);
            }
            _ => return false,
        }
        true
    }
}
