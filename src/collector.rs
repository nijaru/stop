//! Owns sysinfo state, native identity validation and CPU counter baselines.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use sysinfo::{MemoryRefreshKind, ProcessStatus, System};

use crate::cli::Filters;
use crate::error::StopError;
use crate::identity;
use crate::model::{CollectionMetadata, ProcessIdentity, ProcessInfo, SystemMetrics};
use crate::runtime::Cancellation;
use crate::timestamp::now_utc;

mod acquire;
mod users;
use users::UserNames;

pub struct Request {
    pub pid: Option<u32>,
    pub name: Option<String>,
    pub user: Option<String>,
    pub details: bool,
    /// Request native disk counters without command or path enrichment.
    pub disk_counters: bool,
    pub cpu: bool,
    /// Populate the `unavailable` explanation map. Report commands need it
    /// for their output contract; the live dashboard never reads it.
    pub report_unavailable: bool,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            pid: None,
            name: None,
            user: None,
            details: false,
            disk_counters: false,
            cpu: false,
            report_unavailable: true,
        }
    }
}

impl Request {
    fn name_matches(&self, name: &str) -> bool {
        self.name
            .as_ref()
            .is_none_or(|needle| crate::model::name_contains(name, needle))
    }

    fn matches(&self, name: &str, uid: Option<&str>, user: Option<&str>) -> bool {
        self.name_matches(name)
            && self
                .user
                .as_ref()
                .is_none_or(|needle| uid == Some(needle.as_str()) || user == Some(needle.as_str()))
    }

    pub fn query(query: &Filters, cpu: bool) -> Self {
        Self {
            pid: query.pid.map(Into::into),
            name: query.name.clone(),
            user: query.user.clone(),
            cpu,
            details: false,
            disk_counters: false,
            report_unavailable: true,
        }
    }
}

#[derive(Clone, Default)]
pub enum TargetObservation {
    #[default]
    NotObserved,
    Unavailable,
    Observed(ProcessIdentity),
}

#[derive(Clone)]
pub struct Collection {
    pub target: TargetObservation,
    pub metadata: CollectionMetadata,
    pub system: SystemMetrics,
    pub total_processes: usize,
    pub processes: Vec<ProcessInfo>,
}

impl Collection {
    // Inventory does not need a memory reading, but the system report
    // contract requires a measured percentage.
    pub fn require_system(self) -> Result<Self, StopError> {
        if self.system.memory_total_bytes == 0 {
            return Err(StopError::Operational(
                "total system memory unavailable".into(),
            ));
        }
        Ok(self)
    }
}

struct Baseline {
    birth_id: String,
    counter: u64,
    at: Instant,
}

pub struct Sampler {
    sys: System,
    request: Request,
    users: UserNames,
    baselines: HashMap<u32, Baseline>,
    system_baseline: Option<Instant>,
    scope_id: Option<String>,
}

impl Sampler {
    pub fn new(request: Request) -> Result<Self, StopError> {
        Ok(Self {
            sys: System::new()?,
            request,
            users: UserNames::new(),
            baselines: HashMap::new(),
            system_baseline: None,
            scope_id: identity::scope_id(),
        })
    }

    /// Earliest acquisition that can produce fresh counters for this sampler.
    pub fn next_cpu_deadline(&self) -> Option<Instant> {
        self.baselines
            .values()
            .map(|b| b.at)
            .chain(self.system_baseline)
            .max()
            .map(|at| at + sysinfo::MINIMUM_CPU_UPDATE_INTERVAL)
    }

    /// Logical CPU records from the same sysinfo refresh as the system total.
    pub fn cpus(&self) -> &[sysinfo::Cpu] {
        self.sys.cpus()
    }

    pub fn sample(&mut self) -> Result<Collection, StopError> {
        let start = Instant::now();
        let collection_started_at = now_utc();
        self.sys
            .refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
        let cpu_at = Instant::now();
        let cpu_interval = self.system_baseline.map(|prev| cpu_at.duration_since(prev));
        let refresh_cpu = self.request.cpu
            && cpu_interval.is_none_or(|d| d >= sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        let cpu_percent = if refresh_cpu {
            self.sys.refresh_cpu_usage();
            self.system_baseline = Some(cpu_at);
            cpu_interval.map(|_| self.sys.global_cpu_usage())
        } else {
            None
        };

        let acquire::Acquisition {
            records,
            total_processes,
            mut inaccessible_processes,
        } = acquire::acquire(&self.request, &mut self.users)?;
        let annotate = self.request.report_unavailable;
        let mut next_baselines = HashMap::with_capacity(self.baselines.len());
        let mut processes = Vec::with_capacity(records.len());
        let mut target = TargetObservation::NotObserved;
        for p in records {
            let id = p.pid;
            let birth_id = p.birth_after;
            if p.birth_before != birth_id {
                inaccessible_processes += 1;
                continue;
            }
            if self.request.pid == Some(id) {
                target = match (&self.scope_id, &birth_id) {
                    (Some(_), Some(birth_id)) => TargetObservation::Observed(ProcessIdentity {
                        pid: id,
                        birth_id: birth_id.clone(),
                    }),
                    _ => TargetObservation::Unavailable,
                };
            }
            let start_time = p.start_time.and_then(nonzero);
            let rss_bytes = p.rss_bytes.and_then(nonzero);
            let virtual_bytes = p.virtual_bytes.and_then(nonzero);
            if birth_id.is_none()
                || p.uid.is_none()
                || start_time.is_none()
                || rss_bytes.is_none()
                || virtual_bytes.is_none()
            {
                inaccessible_processes += 1;
            }
            let mut unavailable = BTreeMap::new();
            if annotate {
                for (field, missing) in [
                    ("start_time", start_time.is_none()),
                    ("rss_bytes", rss_bytes.is_none()),
                    ("virtual_bytes", virtual_bytes.is_none()),
                    ("ppid", p.ppid.is_none()),
                    ("uid", p.uid.is_none()),
                ] {
                    if missing {
                        unavailable.insert(field.into(), "unknown".into());
                    }
                }
                if birth_id.is_none() {
                    unavailable.insert("birth_id".into(), "unknown".into());
                }
            }
            let cpu_percent = if self.request.cpu {
                birth_id.as_ref().and_then(|birth| {
                    let previous = self.baselines.get(&id)?;
                    cpu_delta(previous, birth, p.cpu_counter?, p.cpu_at)
                })
            } else {
                None
            };
            if annotate && cpu_percent.is_none() {
                unavailable.insert(
                    "cpu_percent".into(),
                    if self.request.cpu {
                        "missing_baseline"
                    } else {
                        "not_requested"
                    }
                    .into(),
                );
            }
            // A sampler has one immutable observation scope. Without it,
            // even matching PID and birth tokens cannot form a baseline.
            if self.request.cpu
                && self.scope_id.is_some()
                && let Some(counter) = p.cpu_counter
                && let Some(birth) = &birth_id
            {
                next_baselines.insert(
                    id,
                    Baseline {
                        birth_id: birth.clone(),
                        counter,
                        at: p.cpu_at,
                    },
                );
            }
            let uid = p.uid.as_ref().map(|uid| uid.to_string());
            let user = p
                .uid
                .as_ref()
                .and_then(|id| self.users.name(id))
                .map(str::to_owned);
            let exe = p.exe;
            let cwd = p.cwd;
            let cmdline = p.cmdline;
            let threads = p.threads;
            // Native dashboard reads distinguish a measured zero from failure.
            // Keep the report contract for ambiguous zero counters.
            let counter = |value| {
                if self.request.disk_counters {
                    Some(value)
                } else {
                    nonzero(value)
                }
            };
            let io_read_bytes = p.io_read_bytes.and_then(counter);
            let io_written_bytes = p.io_written_bytes.and_then(counter);
            if annotate {
                for (field, missing) in [
                    ("exe", exe.is_none()),
                    ("cwd", cwd.is_none()),
                    ("cmdline", cmdline.is_empty()),
                    ("threads", threads.is_none()),
                    ("io_read_bytes", io_read_bytes.is_none()),
                    ("io_written_bytes", io_written_bytes.is_none()),
                ] {
                    if missing {
                        unavailable.insert(
                            field.into(),
                            if self.request.details {
                                if field == "threads" && cfg!(target_os = "macos") {
                                    "unsupported"
                                } else {
                                    "unknown"
                                }
                            } else {
                                "not_requested"
                            }
                            .into(),
                        );
                    }
                }
                if user.is_none() {
                    unavailable.insert("user".into(), "unknown".into());
                }
            }
            let process = ProcessInfo {
                pid: id,
                start_time,
                birth_id,
                unavailable,
                ppid: p.ppid,
                name: p.name,
                exe,
                cmdline,
                cwd,
                state: state_name(p.state).into(),
                user,
                uid,
                cpu_percent,
                rss_bytes,
                virtual_bytes,
                threads,
                io_read_bytes,
                io_written_bytes,
            };
            // Recheck selectors on the identity-validated facts, after binding the PID.
            if self.request.matches(
                &process.name,
                process.uid.as_deref(),
                process.user.as_deref(),
            ) {
                processes.push(process);
            }
        }
        self.baselines = next_baselines;
        let total = self.sys.total_memory();
        let used = self.sys.used_memory();
        Ok(Collection {
            target,
            metadata: CollectionMetadata {
                schema_version: crate::model::SCHEMA_VERSION,
                collection_started_at,
                collected_at: now_utc(),
                collection_duration_ms: millis(start.elapsed()),
                cpu_interval_ms: cpu_interval.filter(|_| self.request.cpu).map(millis),
                scope_id: self.scope_id.clone(),
                scope_pid: self.request.pid,
                inaccessible_processes,
            },
            system: SystemMetrics {
                cpu_percent,
                memory_total_bytes: total,
                memory_used_bytes: used,
                memory_used_percent: if total == 0 {
                    0.0
                } else {
                    (used as f64 / total as f64 * 100.0) as f32
                },
            },
            total_processes,
            processes,
        })
    }
}

/// Read argv for one already-observed process. Never return a replacement
/// process's arguments, even if its PID was recycled during the read.
pub fn command_line(scope: &str, process: &ProcessIdentity) -> Option<Vec<String>> {
    let pid = process.pid;
    let birth = &process.birth_id;
    if identity::scope_id().as_deref() != Some(scope) {
        return None;
    }

    #[cfg(target_os = "linux")]
    let args = {
        (identity::birth_id(pid).as_ref() == Some(birth)).then_some(())?;
        crate::process_args::read(pid)
    };
    #[cfg(target_os = "macos")]
    let args = {
        let before = identity::bsd_info(pid)?;
        (identity::bsd_birth_id(&before) == *birth).then_some(())?;
        crate::process_args::MacArgs::new()?
            .read(pid)?
            .argv(before.pbi_flags)
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let args: Vec<String> = Vec::new();

    (!args.is_empty() && identity::birth_id(pid).as_ref() == Some(birth)).then_some(args)
}

// The backend cannot distinguish inaccessible scalar counters from zero.
/// Read only for the selected dashboard process, never for inventory.
pub fn thread_count(scope: &str, process: &ProcessIdentity) -> Option<u32> {
    let matches = || identity::birth_id(process.pid).as_ref() == Some(&process.birth_id);
    if identity::scope_id().as_deref() != Some(scope) || !matches() {
        return None;
    }
    let count = acquire::thread_count(process.pid)?;
    (count > 0 && matches()).then_some(count)
}

fn nonzero(value: u64) -> Option<u64> {
    (value != 0).then_some(value)
}

fn cpu_delta(previous: &Baseline, birth: &str, counter: u64, at: Instant) -> Option<f32> {
    let elapsed = at.duration_since(previous.at);
    if previous.birth_id != birth || elapsed < sysinfo::MINIMUM_CPU_UPDATE_INTERVAL {
        return None;
    }
    let delta = counter.checked_sub(previous.counter)?;
    let value = delta as f64 / elapsed.as_secs_f64() / 10.0;
    value.is_finite().then_some(value as f32)
}

pub fn collect(
    request: Request,
    window: Option<Duration>,
    cancel: &Cancellation,
) -> Result<Collection, StopError> {
    let mut sampler = Sampler::new(request)?;
    if let Some(window) = window {
        sampler.sample()?;
        if !cancel.wait_until(Instant::now() + window)? {
            return Err(StopError::Interrupted);
        }
    }
    if cancel.interrupted() {
        return Err(StopError::Interrupted);
    }
    sampler.sample()
}

pub fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn state_name(status: ProcessStatus) -> &'static str {
    match status {
        ProcessStatus::Idle => "idle",
        ProcessStatus::Run => "run",
        ProcessStatus::Sleep => "sleep",
        ProcessStatus::Stop => "stop",
        ProcessStatus::Zombie => "zombie",
        ProcessStatus::Tracing => "tracing",
        ProcessStatus::Dead => "dead",
        ProcessStatus::Wakekill => "wakekill",
        ProcessStatus::Waking => "waking",
        ProcessStatus::Parked => "parked",
        ProcessStatus::LockBlocked => "lock_blocked",
        ProcessStatus::UninterruptibleDiskSleep => "disk_sleep",
        _ => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn system_reports_reject_missing_memory() {
        let mut data = Sampler::new(Request::default()).unwrap().sample().unwrap();
        data.system.memory_total_bytes = 0;
        assert!(matches!(
            data.require_system(),
            Err(StopError::Operational(_))
        ));
    }

    #[test]
    fn missing_scope_prevents_process_cpu_correlation() {
        let mut sampler = Sampler::new(Request {
            pid: Some(std::process::id()),
            cpu: true,
            ..Request::default()
        })
        .unwrap();
        sampler.scope_id = None;
        let data = sampler.sample().unwrap();
        assert!(data.processes[0].birth_id.is_some());
        assert!(matches!(data.target, TargetObservation::Unavailable));
        assert!(sampler.baselines.is_empty());
        assert!(sampler.system_baseline.is_some());
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn dashboard_counters_do_not_require_inspect_or_leak_into_inventory() {
        for disk_counters in [false, true] {
            let mut sampler = Sampler::new(Request {
                pid: Some(std::process::id()),
                disk_counters,
                ..Request::default()
            })
            .unwrap();
            let data = sampler.sample().unwrap();
            let p = &data.processes[0];
            assert_eq!(p.io_read_bytes.is_some(), disk_counters);
            assert_eq!(p.io_written_bytes.is_some(), disk_counters);
            assert!(
                p.exe.is_none() && p.cwd.is_none() && p.cmdline.is_empty() && p.threads.is_none()
            );
        }
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn unavailable_annotation_follows_the_request() {
        let mut sampler = Sampler::new(Request {
            report_unavailable: false,
            ..Request::default()
        })
        .unwrap();
        let collection = sampler.sample().unwrap();
        assert!(!collection.processes.is_empty());
        assert!(
            collection
                .processes
                .iter()
                .all(|p| p.unavailable.is_empty())
        );

        let mut sampler = Sampler::new(Request::default()).unwrap();
        let collection = sampler.sample().unwrap();
        assert!(
            collection
                .processes
                .iter()
                .all(|p| !p.unavailable.is_empty())
        );
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn command_line_requires_scope_and_birth_of_the_observed_process() {
        let pid = std::process::id();
        let birth_id = identity::birth_id(pid).expect("native test process");
        let target = ProcessIdentity { pid, birth_id };
        assert!(command_line("another scope", &target).is_none());
        assert!(thread_count("another scope", &target).is_none());
        // Unprivileged Linux runners can read their own argv and birth token
        // but not the namespace link for PID 1. Refuse the join in that case.
        let Some(scope) = identity::scope_id() else {
            assert!(command_line("", &target).is_none());
            return;
        };
        assert!(command_line(&scope, &target).is_some());
        assert!(thread_count(&scope, &target).is_some_and(|n| n > 0));
        let reused = ProcessIdentity {
            pid,
            birth_id: "another birth".into(),
        };
        assert!(command_line(&scope, &reused).is_none());
        assert!(thread_count(&scope, &reused).is_none());
    }

    #[test]
    fn cpu_requires_same_generation_and_nondecreasing_counter() {
        let at = Instant::now();
        let baseline = Baseline {
            birth_id: "one".into(),
            counter: 1000,
            at,
        };
        let later = at + Duration::from_secs(1);
        assert_eq!(cpu_delta(&baseline, "one", 1250, later), Some(25.0));
        assert_eq!(cpu_delta(&baseline, "one", 3000, later), Some(200.0));
        assert_eq!(cpu_delta(&baseline, "two", 1250, later), None);
        assert_eq!(cpu_delta(&baseline, "one", 999, later), None);
        assert_eq!(cpu_delta(&baseline, "one", 1250, at), None);
    }
}
