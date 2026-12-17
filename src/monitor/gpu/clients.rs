use std::collections::HashMap;
#[cfg(target_os = "linux")]
use stop::{collector::Collection, identity};

// NVML numbers clients in the host PID namespace. Matching the local
// procfs scope alone is insufficient inside a container.
#[cfg(target_os = "linux")]
fn host_scope(scope: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(ns) = std::fs::metadata("/proc/self/ns/pid") else {
        return false;
    };
    host_matches(scope, identity::scope_id().as_deref(), ns.dev(), ns.ino())
}

fn host_matches(scope: &str, current: Option<&str>, dev: u64, ino: u64) -> bool {
    const PROC_PID_INIT_INO: u64 = 0xefff_fffc;
    ino == PROC_PID_INIT_INO
        && scope.ends_with(&format!(":pidns:{dev}:{ino}"))
        && current == Some(scope)
}

fn same_birth(observed: Option<&str>, present: Option<&str>) -> bool {
    observed.is_some() && observed == present
}

pub(super) struct Window {
    scope: String,
    at: u64,
    births: HashMap<u32, String>,
}

impl Window {
    #[cfg(target_os = "linux")]
    pub(super) fn new(data: &Collection) -> Option<Self> {
        use std::time::{SystemTime, UNIX_EPOCH};
        let scope = data.metadata.scope_id.as_ref()?;
        if !host_scope(scope) {
            return None;
        }
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_micros()
            .try_into()
            .ok()?;
        let births = data
            .processes
            .iter()
            .filter_map(|p| Some((p.pid, p.birth_id.clone()?)))
            .collect();
        Some(Self {
            scope: scope.clone(),
            at,
            births,
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn read(
        &self,
        device: &nvml_wrapper::Device<'_>,
        data: &Collection,
        previous: Option<&Self>,
    ) -> Vec<super::Client> {
        use super::{Client, percent};
        use nvml_wrapper::enums::device::UsedGpuMemory;
        let mut memory = HashMap::new();
        for p in [
            device.running_compute_processes(),
            device.running_graphics_processes(),
        ]
        .into_iter()
        .flatten()
        .flatten()
        {
            let bytes = match p.used_gpu_memory {
                UsedGpuMemory::Used(n) if n != u64::MAX => Some(n),
                _ => None,
            };
            // Compute and graphics lists can describe the same allocation.
            memory
                .entry(p.pid)
                .and_modify(|prior| {
                    if *prior != bytes {
                        *prior = None
                    }
                })
                .or_insert(bytes);
        }
        let mut latest = HashMap::new();
        if let Some(prev) = previous.filter(|p| p.scope == self.scope && p.at < self.at) {
            for sample in device
                .process_utilization_stats(prev.at)
                .unwrap_or_default()
            {
                if self.accepts(prev, sample.pid, sample.timestamp) {
                    let entry = latest.entry(sample.pid).or_insert((0, None));
                    if sample.timestamp > entry.0 {
                        *entry = (sample.timestamp, percent(sample.sm_util.into()));
                    }
                }
            }
        }
        let mut clients: Vec<_> = data
            .processes
            .iter()
            .filter_map(|p| {
                let bytes = *memory.get(&p.pid)?;
                let sm = latest.get(&p.pid).and_then(|v| v.1);
                if (bytes.is_none() && sm.is_none())
                    || !same_birth(p.birth_id.as_deref(), identity::birth_id(p.pid).as_deref())
                {
                    return None;
                }
                Some(Client {
                    pid: p.pid,
                    name: p.name.clone(),
                    bytes,
                    sm,
                })
            })
            .collect();
        if !host_scope(&self.scope) {
            return vec![];
        }
        clients.sort_by_key(|p| (std::cmp::Reverse(p.bytes), std::cmp::Reverse(p.sm), p.pid));
        clients
    }

    // Buffered samples can predate the current owner of a reused PID.
    fn accepts(&self, prev: &Self, pid: u32, timestamp: u64) -> bool {
        self.scope == prev.scope
            && timestamp > prev.at
            && timestamp <= self.at
            && self
                .births
                .get(&pid)
                .is_some_and(|birth| prev.births.get(&pid) == Some(birth))
    }
}

#[test]
fn utilization_needs_a_known_generation_across_the_entire_window() {
    let window = |at| Window {
        scope: "host".into(),
        at,
        births: HashMap::from([(7, "a".into())]),
    };
    let prev = window(100);
    let mut now = window(200);
    assert!(now.accepts(&prev, 7, 200));
    assert!(!now.accepts(&prev, 7, 100));
    assert!(!now.accepts(&prev, 7, 201));
    assert!(!now.accepts(&prev, 8, 150));
    now.births.insert(7, "b".into());
    assert!(!now.accepts(&prev, 7, 150));
    now.births = prev.births.clone();
    now.scope = "other".into();
    assert!(!now.accepts(&prev, 7, 150));
}

#[test]
fn host_namespace_and_current_birth_are_both_required() {
    let host = "linux:boot:pidns:4:4026531836";
    let nested = "linux:boot:pidns:4:123";
    assert!(host_matches(host, Some(host), 4, 4026531836));
    assert!(!host_matches(nested, Some(nested), 4, 123));
    assert!(!host_matches(host, Some(host), 4, 123));
    assert!(!host_matches(host, Some(nested), 4, 4026531836));
    assert!(!host_matches(host, None, 4, 4026531836));
    assert!(same_birth(Some("a"), Some("a")));
    assert!(!same_birth(Some("a"), Some("b")));
    assert!(!same_birth(None, None));
    assert!(!same_birth(Some("a"), None));
}
