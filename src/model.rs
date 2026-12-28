//! Process facts and report contracts. Byte quantities are raw bytes in JSON.

use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: u32 = 1;
use std::collections::BTreeMap;

/// Native process generation, meaningful within a collection's scope_id.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub birth_id: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ProcessInfo {
    pub pid: u32,
    /// Human-readable birth timestamp, not the native identity token.
    pub start_time: Option<u64>,
    pub birth_id: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unavailable: BTreeMap<String, String>,
    pub ppid: Option<u32>,
    pub name: String,
    pub exe: Option<String>,
    pub cmdline: Vec<String>,
    pub cwd: Option<String>,
    pub state: String,
    pub user: Option<String>,
    pub uid: Option<String>,
    /// Percent of one core. None when not requested or without a valid baseline.
    pub cpu_percent: Option<f32>,
    pub rss_bytes: Option<u64>,
    pub virtual_bytes: Option<u64>,
    pub threads: Option<u32>,
    pub io_read_bytes: Option<u64>,
    pub io_written_bytes: Option<u64>,
}

/// Case-insensitive substring check with an allocation-free ASCII fast path.
/// ASCII names dominate process lists, and this runs per process per sample
/// and per filter scan; non-ASCII text keeps full Unicode lowercase semantics.
pub(crate) fn name_contains(name: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if name.is_ascii() && needle.is_ascii() {
        return name
            .as_bytes()
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()));
    }
    name.to_lowercase().contains(&needle.to_lowercase())
}

/// Case-insensitive equality; see [`name_contains`] for the fast path.
pub(crate) fn name_eq_ignore_case(name: &str, target: &str) -> bool {
    if name.is_ascii() && target.is_ascii() {
        return name.eq_ignore_ascii_case(target);
    }
    name.to_lowercase() == target.to_lowercase()
}

impl ProcessInfo {
    pub fn name_matches(&self, needle: &str) -> bool {
        name_contains(&self.name, needle)
    }
    pub fn user_matches(&self, needle: &str) -> bool {
        self.user.as_deref() == Some(needle) || self.uid.as_deref() == Some(needle)
    }
}

#[derive(usage_rs::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Cpu,
    Mem,
    Pid,
    Name,
}

impl SortKey {
    pub fn sort_processes(self, processes: &mut [ProcessInfo]) {
        use std::cmp::Reverse;

        // PID-ordered inventories (including idle CPU ties) need no scratch space.
        // Otherwise sort compact keys and permute the large records just once.
        fn numeric<K: Ord>(rows: &mut [ProcessInfo], key: impl Fn(&ProcessInfo) -> K) {
            if !rows.is_sorted_by_key(&key) {
                rows.sort_by_cached_key(key);
            }
        }

        match self {
            Self::Cpu => numeric(processes, |p| {
                // Match f32::total_cmp, including negative zero and NaNs.
                let cpu = p.cpu_percent.map(|v| {
                    let bits = v.to_bits() as i32;
                    if bits < 0 { bits ^ i32::MAX } else { bits }
                });
                (Reverse(cpu), p.pid)
            }),
            Self::Mem => numeric(processes, |p| (Reverse(p.rss_bytes), p.pid)),
            Self::Pid => numeric(processes, |p| p.pid),
            Self::Name => processes.sort_by_cached_key(|p| (p.name.to_lowercase(), p.pid)),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SystemMetrics {
    /// Normalized across all cores (unlike process CPU).
    pub cpu_percent: Option<f32>,
    pub memory_total_bytes: u64,
    pub memory_used_bytes: u64,
    pub memory_used_percent: f32,
}

/// Acquisition is a window, not an atomic machine-wide snapshot.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CollectionMetadata {
    pub schema_version: u32,
    pub collection_started_at: String,
    pub collected_at: String,
    pub collection_duration_ms: u64,
    pub cpu_interval_ms: Option<u64>,
    pub scope_id: Option<String>,
    /// None means all visible PIDs; otherwise collection was scoped to this PID.
    pub scope_pid: Option<u32>,
    /// Processes with limited basic facts, or lost during identity-checked enrichment.
    pub inaccessible_processes: usize,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Snapshot {
    #[serde(flatten)]
    pub collection: CollectionMetadata,
    pub total_processes: usize,
    pub matched: usize,
    pub returned: usize,
    pub truncated: bool,
    pub processes: Vec<ProcessInfo>,
}

impl Snapshot {
    pub fn finish(
        collection: CollectionMetadata,
        total_processes: usize,
        mut matched: Vec<ProcessInfo>,
        limit: Option<usize>,
    ) -> Self {
        let matched_count = matched.len();
        if let Some(n) = limit {
            matched.truncate(n);
        }
        Self {
            collection,
            total_processes,
            matched: matched_count,
            returned: matched.len(),
            truncated: matched.len() < matched_count,
            processes: matched,
        }
    }
}

#[derive(Serialize, Deserialize, Debug)]
pub struct SamplePoint {
    pub index: usize,
    pub requested_count: usize,
    pub interval_ms: u64,
    pub skipped_intervals: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_status: Option<String>,
    #[serde(flatten)]
    pub snapshot: Snapshot,
    #[serde(flatten)]
    pub system: SystemMetrics,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct SampleReport {
    pub schema_version: u32,
    pub started_at: String,
    pub interval_ms: u64,
    pub requested_count: usize,
    pub count: usize,
    pub completed: bool,
    pub interrupted: bool,
    pub samples: Vec<SamplePoint>,
}

pub fn format_bytes_parts(bytes: u64) -> (String, String) {
    let mut value = bytes as f64;
    let units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < units.len() {
        value /= 1024.0;
        unit += 1;
    }
    (
        if unit == 0 {
            bytes.to_string()
        } else {
            format!("{value:.1}")
        },
        units[unit].into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, name: &str, cpu: Option<f32>, rss: u64) -> ProcessInfo {
        ProcessInfo {
            pid,
            start_time: Some(1),
            birth_id: Some(format!("test:{pid}")),
            unavailable: BTreeMap::new(),
            ppid: None,
            name: name.into(),
            exe: None,
            cmdline: vec![],
            cwd: None,
            state: "run".into(),
            user: None,
            uid: None,
            cpu_percent: cpu,
            rss_bytes: Some(rss),
            virtual_bytes: Some(0),
            threads: None,
            io_read_bytes: Some(0),
            io_written_bytes: Some(0),
        }
    }
    fn metadata() -> CollectionMetadata {
        CollectionMetadata {
            schema_version: SCHEMA_VERSION,
            collection_started_at: "t".into(),
            collected_at: "t".into(),
            collection_duration_ms: 0,
            cpu_interval_ms: None,
            scope_id: None,
            scope_pid: None,
            inaccessible_processes: 0,
        }
    }
    #[test]
    fn truncation_counts_are_before_limit() {
        for limit in [None, Some(1), Some(3), Some(5)] {
            let rows = (1..=3).map(|pid| process(pid, "p", None, 0)).collect();
            let snap = Snapshot::finish(metadata(), 7, rows, limit);
            assert_eq!(snap.total_processes, 7);
            assert_eq!(snap.matched, 3);
            assert_eq!(snap.returned, limit.unwrap_or(3).min(3));
            assert_eq!(snap.truncated, snap.returned < 3);
        }
    }
    #[test]
    fn sorting_is_deterministic_and_missing_cpu_is_last() {
        let mut rows = vec![
            process(40, "d", Some(90.0), 250),
            process(30, "b", None, 100),
            process(20, "c", Some(0.0), 200),
            process(10, "a", Some(0.0), 300),
        ];
        for (sort, expected) in [
            (SortKey::Cpu, vec![40, 10, 20, 30]),
            (SortKey::Mem, vec![10, 40, 20, 30]),
            (SortKey::Name, vec![10, 30, 20, 40]),
            (SortKey::Pid, vec![10, 20, 30, 40]),
        ] {
            sort.sort_processes(&mut rows);
            assert_eq!(rows.iter().map(|p| p.pid).collect::<Vec<_>>(), expected);
        }
    }
    #[test]
    fn cpu_sort_matches_total_order_even_for_signed_zero_and_nan() {
        let values = [0.0, -0.0, f32::NAN, -f32::NAN, -1., 3., f32::INFINITY];
        let mut rows: Vec<_> = values
            .into_iter()
            .enumerate()
            .map(|(i, v)| process(i as u32, "p", Some(v), 0))
            .collect();
        SortKey::Cpu.sort_processes(&mut rows);
        assert!(
            rows.iter()
                .map(|p| p.cpu_percent.unwrap())
                .is_sorted_by(|a, b| a.total_cmp(b).is_ge())
        );
    }

    #[test]
    fn name_sort_uses_whole_string_unicode_lowercase_then_pid() {
        let rows: Vec<_> = [
            (10, "ΟΣ"),
            (8, "beta"),
            (9, "İ"),
            (7, "οσ"),
            (6, "z"),
            (5, "ος"),
            (4, "i\u{307}"),
            (3, "Z"),
            (2, "BETA"),
            (1, ""),
        ]
        .into_iter()
        .map(|(pid, name)| process(pid, name, None, 0))
        .collect();
        for mut rows in [rows.clone(), rows.into_iter().rev().collect()] {
            SortKey::Name.sort_processes(&mut rows);
            assert_eq!(
                rows.iter().map(|p| p.pid).collect::<Vec<_>>(),
                [1, 2, 8, 4, 9, 3, 6, 5, 10, 7]
            );
        }
    }

    #[test]
    fn name_search_and_owner_matching() {
        let mut p = process(1, "PostgreSQL", None, 0);
        assert!(p.name_matches("SQL"));
        assert!(!p.name_matches("mysql"));
        p.user = Some("nick".into());
        p.uid = Some("501".into());
        assert!(p.user_matches("nick") && p.user_matches("501"));
        assert!(!p.user_matches("root"));
    }
    #[test]
    fn case_insensitive_helpers_preserve_unicode_semantics() {
        assert!(name_contains("PostgreSQL", "sql"));
        assert!(name_contains("PostgreSQL", ""));
        assert!(!name_contains("sql", "postgre"));
        assert!(name_contains("ΟΣ", "ο"));
        assert!(name_contains("i\u{307}", "İ"));
        assert!(!name_contains("mysql", "sql2"));
        assert!(name_eq_ignore_case("Sleep", "SLEEP"));
        assert!(name_eq_ignore_case("ΟΣ", "ος"));
        assert!(!name_eq_ignore_case("ΟΣ", "οσx"));
        assert!(!name_eq_ignore_case("abc", "abd"));
    }
    #[test]
    fn binary_units_are_explicit() {
        assert_eq!(format_bytes_parts(512), ("512".into(), "B".into()));
        assert_eq!(
            format_bytes_parts(2 * 1024 * 1024),
            ("2.0".into(), "MiB".into())
        );
    }
}
