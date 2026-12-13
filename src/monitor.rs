//! The live dashboard owns terminal state; a single worker owns CPU baselines
//! and the history timeline, so a stalled terminal cannot drop observations.

mod activity;
mod gpu;
mod host;
#[cfg(target_os = "macos")]
mod io_kit;
mod state;
mod storage;
#[cfg(test)]
mod tests;
mod tree;
mod view;

use std::io::{self, IsTerminal, Stdout};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::cursor::{Hide, Show};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use stop::collector::{Request, Sampler};
use stop::error::StopError;
use stop::runtime::Cancellation;

use state::{App, CommandReading, CpuReadings, History, Identity, PERIOD, Reading, Supplement};
use storage::Filesystems;

const CAPACITY_PERIOD: Duration = Duration::from_secs(5);

#[derive(Clone, Default)]
enum ViewRequest {
    #[default]
    None,
    Command(Identity),
    Filesystems,
    Swap,
    Cpus,
}

pub fn run(cancel: &Cancellation) -> Result<(), StopError> {
    if !io::stdin().is_terminal()
        || !io::stdout().is_terminal()
        || std::env::var_os("TERM").is_some_and(|term| term == "dumb")
    {
        return Err(StopError::InvalidRequest(
            "the dashboard needs an interactive terminal; try stop top for a printed report".into(),
        ));
    }

    let latest = Mutex::new(None);
    let request = Mutex::new(ViewRequest::default());
    thread::scope(|scope| {
        let mut screen = Screen::open()?;
        let (stop, stopping) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("stop-collector".into())
            .spawn_scoped(scope, || collect(&latest, &request, stopping))?;

        let ui = interact(&mut screen.terminal, &latest, &request, cancel, || {
            worker.is_finished()
        });
        drop(stop);
        // Return the terminal before waiting for any collection already under way.
        let restore = screen.restore();
        let collected = worker
            .join()
            .map_err(|_| StopError::Operational("dashboard collector panicked".into()))
            .and_then(|result| result);
        ui.and(restore.map_err(StopError::from)).and(collected)
    })
}

fn collect(
    latest: &Mutex<Option<Reading>>,
    request: &Mutex<ViewRequest>,
    stopping: mpsc::Receiver<()>,
) -> Result<(), StopError> {
    let mut sampler = Sampler::new(Request {
        cpu: true,
        // The dashboard never reads unavailable annotations.
        report_unavailable: false,
        ..Request::default()
    });
    let mut traffic = activity::Sampler::default();
    let mut capacity: Option<(Instant, Filesystems)> = None;
    let mut gpu = gpu::Sampler::default();
    let mut timeline = History::default();
    let hostname = sysinfo::System::host_name().filter(|name| !name.is_empty());
    let mut next = Instant::now();
    loop {
        let at = Instant::now();
        let data = sampler.sample()?;
        let activity = traffic.sample();
        // Snapshot the request without holding the lock over native reads.
        let view = request
            .lock()
            .map_err(|_| io::Error::other("dashboard request lock poisoned"))?
            .clone();
        // CPU refresh already updates these counters with the aggregate. Copy
        // the current values so a resize can render them without a new sample.
        let load = |cpu: &sysinfo::Cpu| {
            let usage = cpu.cpu_usage();
            (data.system.cpu_percent.is_some() && (0.0..=100.0).contains(&usage)).then_some(usage)
        };
        let cpus = if matches!(view, ViewRequest::Cpus) {
            CpuReadings::Named(
                sampler
                    .cpus()
                    .iter()
                    .map(|cpu| (cpu.name().to_owned(), load(cpu)))
                    .collect(),
            )
        } else {
            CpuReadings::Loads(sampler.cpus().iter().map(load).collect())
        };
        let supplement = match view {
            ViewRequest::None | ViewRequest::Cpus => None,
            ViewRequest::Command(target) => Some(Supplement::Command(CommandReading {
                args: stop::collector::command_line(&target.scope, &target.process),
                target,
            })),
            ViewRequest::Filesystems => {
                if capacity
                    .as_ref()
                    .is_some_and(|(at, _)| at.elapsed() >= CAPACITY_PERIOD)
                {
                    capacity = None;
                }
                let (_, reading) = capacity.get_or_insert_with(|| {
                    let reading = Filesystems::sample();
                    (Instant::now(), reading)
                });
                Some(Supplement::Filesystems(reading.clone()))
            }
            ViewRequest::Swap => Some(Supplement::Swap(storage::swap())),
        };
        if !matches!(supplement, Some(Supplement::Filesystems(_))) {
            capacity = None;
        }
        let graphics = gpu.sample();
        timeline.push(at, &data, activity.clone(), graphics.clone());
        let host = host::Host::sample(hostname.clone());
        *latest
            .lock()
            .map_err(|_| io::Error::other("dashboard reading lock poisoned"))? = Some(Reading {
            at,
            data,
            activity,
            host,
            graphics,
            cpus,
            supplement,
            history: Arc::new(timeline.clone()),
        });
        next += PERIOD;
        let now = Instant::now();
        if next <= now {
            // Move to the next future slot, not a burst of catch-up readings.
            let skipped = now.duration_since(next).as_secs() + 1;
            next += Duration::from_secs(skipped);
        }
        if let Some(ready) = sampler.next_cpu_deadline() {
            next = next.max(ready);
        }
        if !matches!(
            stopping.recv_timeout(next.saturating_duration_since(Instant::now())),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            return Ok(());
        }
    }
}

type Dashboard = Terminal<CrosstermBackend<Stdout>>;

fn interact(
    terminal: &mut Dashboard,
    latest: &Mutex<Option<Reading>>,
    request: &Mutex<ViewRequest>,
    cancel: &Cancellation,
    worker_finished: impl Fn() -> bool,
) -> Result<(), StopError> {
    let color = std::env::var_os("NO_COLOR").is_none();
    let mut app = App::default();
    let mut changed = true;
    let mut scroll_end = 0;
    let started = Instant::now();
    loop {
        if cancel.interrupted() {
            return Err(StopError::Interrupted);
        }
        if worker_finished() {
            return Ok(());
        }
        let incoming = latest
            .lock()
            .map_err(|_| io::Error::other("dashboard reading lock poisoned"))?
            .take();
        if let Some(reading) = incoming {
            app.observe(reading);
            changed = true;
        }
        let stale = app.reading.as_ref().map_or(started, |r| r.at).elapsed() >= 3 * PERIOD;
        changed |= stale != app.stale;
        app.stale = stale;
        if changed {
            terminal.draw(|frame| scroll_end = view::render(frame, &app, color))?;
        }
        changed = false;
        if event::poll(Duration::from_millis(50))? {
            match event::read()? {
                Event::Resize(_, _) => changed = true,
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    if key.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(key.code, KeyCode::Char('c' | 'C'))
                    {
                        return Err(StopError::Interrupted);
                    }
                    if key.code == KeyCode::Char('q')
                        && key.modifiers.is_empty()
                        && !app.searching()
                    {
                        return Ok(());
                    }
                    changed = app.scroll(key, scroll_end) || app.key(key);
                    if changed {
                        let mut view = request
                            .lock()
                            .map_err(|_| io::Error::other("dashboard request lock poisoned"))?;
                        if let Some(target) = app.command_target() {
                            if !matches!(&*view, ViewRequest::Command(current) if current == target)
                            {
                                *view = ViewRequest::Command(target.clone());
                            }
                        } else {
                            *view = if app.filesystem_cursor().is_some() {
                                ViewRequest::Filesystems
                            } else if app.cpu_offset().is_some() {
                                ViewRequest::Cpus
                            } else if app.graphs() {
                                ViewRequest::Swap
                            } else {
                                ViewRequest::None
                            };
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

struct Screen {
    terminal: Dashboard,
    active: bool,
}

impl Screen {
    fn open() -> io::Result<Self> {
        let terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
        terminal::enable_raw_mode()?;
        let mut screen = Self {
            terminal,
            active: true,
        };
        // Arm cleanup before any escape sequence can be partially written.
        execute!(screen.terminal.backend_mut(), EnterAlternateScreen, Hide)?;
        screen.terminal.clear()?;
        Ok(screen)
    }

    fn restore(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        let screen = execute!(self.terminal.backend_mut(), LeaveAlternateScreen, Show);
        let raw = terminal::disable_raw_mode();
        self.active = screen.is_err() || raw.is_err();
        screen.and(raw)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}
