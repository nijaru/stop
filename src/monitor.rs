//! The live dashboard owns terminal state; a single worker owns CPU baselines
//! and the history timeline, so a stalled terminal cannot drop observations.

mod activity;
mod clock;
mod cpu_sensors;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod energy;
mod gpu;
mod host;
#[cfg(any(target_os = "linux", test))]
mod hwmon;
#[cfg(target_os = "macos")]
mod io_kit;
mod state;
mod storage;
#[cfg(test)]
mod tests;
mod tree;
mod view;

use std::io::{self, IsTerminal, Stdout};
use std::sync::{Mutex, mpsc};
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

use state::{App, CommandReading, CpuReadings, History, Identity, PERIOD, Reading};
use storage::Filesystems;

const CAPACITY_PERIOD: Duration = Duration::from_secs(5);

#[derive(Clone, Default)]
enum ViewRequest {
    #[default]
    Overview,
    None,
    Command(Identity),
    Graphs,
    Cpus,
    Gpu,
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

// Signal zero checks existence without sending a signal. Permission errors
// and other lookup failures are not evidence of exit.
fn pid_absent(pid: u32) -> bool {
    #[cfg(unix)]
    if let Ok(pid @ 1..) = libc::pid_t::try_from(pid) {
        // SAFETY: positive PID, no pointers, and signal zero has no delivery.
        return unsafe { libc::kill(pid, 0) } == -1
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
    }
    let _ = pid;
    false
}

fn collect(
    latest: &Mutex<Option<Reading>>,
    request: &Mutex<ViewRequest>,
    stopping: mpsc::Receiver<()>,
) -> Result<(), StopError> {
    let mut sampler = Sampler::new(Request {
        cpu: true,
        disk_counters: true,
        // The dashboard never reads unavailable annotations.
        report_unavailable: false,
        ..Request::default()
    })?;
    let mut traffic = activity::Sampler::default();
    let mut capacity = Filesystems::Unavailable;
    let mut refresh_capacity = clock::now();
    let mut gpu = gpu::Sampler::default();
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    let mut energy = energy::Subscription::new();
    let mut cpu_info = None;
    let mut topology: Option<(Vec<String>, Option<cpu_sensors::Groups>)> = None;
    let mut sensors = cpu_sensors::Sampler::default();
    let mut timeline = History::default();
    let mut swap = storage::SwapSampler::default();
    let hostname = sysinfo::System::host_name()
        .ok()
        .filter(|name| !name.is_empty());
    let mut next = Instant::now();
    loop {
        let at = clock::now();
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
            let usage = cpu.usage();
            (data.system.cpu_percent.is_some() && (0.0..=100.0).contains(&usage)).then_some(usage)
        };
        let cpus: CpuReadings = sampler
            .cpus()
            .iter()
            .map(|cpu| (cpu.name().to_owned(), load(cpu)))
            .collect();
        let graphs = matches!(view, ViewRequest::Graphs);
        let cpu_page = matches!(view, ViewRequest::Cpus);
        let cpu_details = graphs || cpu_page;
        let overview = matches!(view, ViewRequest::Overview | ViewRequest::Command(_));
        let mut cpu_sensors = if cpu_details {
            sensors.sample(cpu_page.then_some(&cpus))
        } else {
            sensors = Default::default();
            if overview {
                cpu_sensors::overview()
            } else {
                Default::default()
            }
        };
        // Publish topology even before the first CPU-page sample so that
        // opening the page doesn't move the charts as sensors arrive.
        if topology
            .as_ref()
            .is_none_or(|(names, _)| names.iter().ne(cpus.iter().map(|(name, _)| name)))
        {
            topology = Some((
                cpus.iter().map(|(name, _)| name.clone()).collect(),
                cpu_sensors::Groups::detect(&cpus),
            ));
            cpu_info = None;
        }
        cpu_sensors.groups = topology.as_ref().and_then(|(_, groups)| groups.clone());
        if let Some(cpu) = sampler.cpus().first() {
            cpu_sensors.info = Some(
                cpu_info
                    .get_or_insert_with(|| cpu_sensors::CpuInfo::new(cpu.brand(), cpus.len()))
                    .clone(),
            );
        }
        let gpu_details = matches!(view, ViewRequest::Gpu);
        let mut exited = None;
        let mut command = None;
        if let ViewRequest::Command(target) = view
            && data.metadata.scope_id.as_ref() == Some(&target.scope)
        {
            if let Some(index) = data.processes.iter().position(|p| target.matches(&data, p)) {
                let threads = stop::collector::thread_count(&target.scope, &target.process);
                let args = stop::collector::command_line(&target.scope, &target.process);
                if (threads.is_none() || args.is_none())
                    && (pid_absent(target.process.pid)
                        || stop::identity::birth_id(target.process.pid)
                            .is_some_and(|birth| birth != target.process.birth_id))
                {
                    exited = Some(target.clone());
                }
                command = Some(CommandReading {
                    index,
                    target,
                    threads,
                    args,
                });
            } else if pid_absent(target.process.pid) {
                exited = Some(target);
            }
        }
        if at >= refresh_capacity {
            capacity = Filesystems::sample();
            refresh_capacity = at + CAPACITY_PERIOD;
        }
        let (mut memory, counters) = storage::memory();
        memory.swap_rates = swap.update(clock::now(), counters);
        let gpu_sensors = if graphs || gpu_details {
            gpu::Telemetry::Detail
        } else if overview {
            gpu::Telemetry::Summary
        } else {
            gpu::Telemetry::Off
        };
        let graphics = gpu.sample(gpu_sensors, gpu_details.then_some(&data));
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let graphics = {
            let mut graphics = graphics;
            let power = energy
                .as_mut()
                .and_then(|s| s.sample(cpu_page, graphs || gpu_details));
            if let Some(power) = &power {
                cpu_sensors.cpu_mw = power.cpu_mw;
                cpu_sensors.performance_mhz = power.performance_mhz;
                cpu_sensors.efficiency_mhz = power.efficiency_mhz;
            }
            let smc = cpu_info
                .as_ref()
                .map(|info| {
                    io_kit::smc::sample(
                        &info.model,
                        overview || cpu_details,
                        (overview || graphs || gpu_details)
                            && matches!(&graphics, gpu::Reading::Devices(rows) if rows.len() == 1),
                        cpu_page,
                    )
                })
                .unwrap_or_default();
            cpu_sensors.system_mw = smc.system_mw;
            cpu_sensors.temp_c = smc.cpu;
            cpu_sensors.performance_c = smc.performance;
            cpu_sensors.efficiency_c = smc.efficiency;
            // IOReport and AppleSMC describe the whole chip, not an adapter.
            if let gpu::Reading::Devices(rows) = &mut graphics
                && let [device] = rows.as_mut_slice()
            {
                if let Some(power) = power {
                    device.sensors.power_mw = power.gpu_mw;
                    device.sensors.graphics_mhz = power.graphics_mhz;
                }
                device.sensors.temp_c = smc.gpu;
            }
            graphics
        };
        timeline.push(at, &data, &memory, activity, graphics, cpus);
        let host = host::Host::sample(hostname.clone());
        *latest
            .lock()
            .map_err(|_| io::Error::other("dashboard reading lock poisoned"))? = Some(Reading {
            at,
            data,
            host,
            cpu_sensors,
            command,
            exited,
            memory,
            filesystems: capacity.clone(),
            history: timeline.clone(),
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
    let mut scroll = state::Scroll::default();
    let started = clock::now();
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
        let stale = clock::now().duration_since(app.reading.as_ref().map_or(started, |r| r.at))
            >= 3 * PERIOD;
        changed |= stale != app.stale;
        app.stale = stale;
        if changed {
            let mut view = request
                .lock()
                .map_err(|_| io::Error::other("dashboard request lock poisoned"))?;
            if let Some(target) = app.command_target() {
                if !matches!(&*view, ViewRequest::Command(current) if current == target) {
                    *view = ViewRequest::Command(target.clone());
                }
            } else {
                *view = if app.cpu_offset().is_some() {
                    ViewRequest::Cpus
                } else if app.gpu_offset().is_some() {
                    ViewRequest::Gpu
                } else if app.graphs() {
                    ViewRequest::Graphs
                } else if app.at_overview() || app.detail().is_some() {
                    ViewRequest::Overview
                } else {
                    ViewRequest::None
                };
            }

            drop(view);
            terminal.draw(|frame| scroll = view::render(frame, &app, color))?;
        }
        changed = false;
        // Keys and resizes wake poll immediately. The timeout only bounds
        // how long a published reading or an external signal waits for us.
        let wait = if app.reading.is_some() { 200 } else { 50 };
        if event::poll(Duration::from_millis(wait))? {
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
                        && app.at_overview()
                    {
                        return Ok(());
                    }
                    changed = app.scroll(key, scroll) || app.key(key);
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
