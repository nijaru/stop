use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};
use stop::collector::{Collection, TargetObservation};
use stop::model::{CollectionMetadata, ProcessInfo, SCHEMA_VERSION, SystemMetrics};

use super::activity::{Activity, Device, DeviceKey, Observation, Rates, Resource};
use super::state::{
    ActivitySeries, App, Command, CommandReading, History, Metric, Reading, Scroll, SortKey, Status,
};
use super::storage::{Filesystem, Filesystems, Space, Swap};
use super::view;

#[test]
fn stalled_ui_skips_superseded_readings_and_wakes_for_staleness_and_close() {
    let app = App::default();
    let (request, _demand) = tokio::sync::watch::channel(super::Demand::for_app(&app));
    let (publish, readings) = async_channel::bounded(1);
    let mut frames = vec![];
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        let cancel = stop::runtime::Cancellation::default();
        let ui = super::interact(
            app,
            futures_util::stream::pending(),
            readings,
            request,
            &cancel,
            |app| {
                let value = app.reading.as_ref().and_then(|r| r.data.system.cpu_percent);
                frames.push((value, app.stale));
                match frames.len() {
                    1 => {
                        // Use the full freshness interval: a busy test runner
                        // shouldn't have to present the first frame within 100 ms.
                        let at = super::clock::now();
                        for cpu in [10., 20.] {
                            publish.force_send(reading(at, Some(cpu), vec![])).unwrap();
                        }
                    }
                    3 => {
                        publish
                            .force_send(reading(super::clock::now(), Some(30.), vec![]))
                            .unwrap();
                        publish.close();
                    }
                    _ => {}
                }
                Ok(Scroll::default())
            },
        );
        tokio::time::timeout(10 * super::PERIOD, ui)
            .await
            .unwrap()
            .unwrap();
    });
    assert_eq!(
        frames,
        [
            (None, false),
            (Some(20.), false),
            (Some(20.), true),
            (Some(30.), false)
        ]
    );
}

#[test]
fn queued_keys_keep_order_and_use_the_current_page_size() {
    use KeyCode::{Backspace, Char, Down, Enter, PageDown};
    let mut app = App::default();
    app.observe(reading(
        super::clock::now(),
        Some(20.),
        (1..=200).map(|pid| process(pid, "job", 1.)).collect(),
    ));
    let (request, _demand) = tokio::sync::watch::channel(super::Demand::for_app(&app));
    let (_publish, readings) = async_channel::bounded(1);
    // Start editing, type a literal q, then clear the empty result and
    // page through the matches before returning to the normal layout.
    let key = |code| Ok(super::Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    let events = futures_util::stream::iter(
        [
            key(Char('/')),
            key(Char('q')),
            Ok(super::Event::Resize(24, 9)),
        ]
        .into_iter()
        .chain([Backspace, PageDown, Enter, PageDown].map(key))
        .chain(std::iter::repeat_n(Down, 130).map(key))
        .chain([Char('?'), Char('q'), Char('q')].map(key)),
    );
    let mut frames = Vec::new();
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(super::interact(
            app,
            events,
            readings,
            request,
            &Default::default(),
            |app| {
                frames.push((app.cursor(), app.at_overview()));
                Ok(draw_with_scroll(app, 24, 9).1)
            },
        ))
        .unwrap();
    // At 24×9 the editor fits five process rows; the overview fits three.
    assert!(frames.contains(&(138, false)), "{frames:?}");
    assert_eq!(frames.last(), Some(&(138, true)));
    assert!(frames.len() < 20, "redrew intermediate selections");
}

#[test]
fn demand_tracks_resources_and_verified_command_not_terminal_size() {
    use super::{CpuTelemetry as Cpu, Demand, gpu::Telemetry as Gpu};
    let mut app = App::default();
    app.observe(reading(
        Instant::now(),
        Some(20.),
        vec![process(42, "job", 10.)],
    ));
    key(&mut app, KeyCode::Enter);
    let demand = Demand::for_app(&app);
    assert_eq!(demand.command.as_ref().unwrap().process.pid, 42);
    draw(&app, 24, 9);
    draw(&app, 120, 36);
    assert!(Demand::for_app(&app) == demand);
    key(&mut app, KeyCode::Esc);
    for (shortcut, cpu, gpu) in [
        ('g', Cpu::Package, Gpu::Detail),
        ('c', Cpu::Cores, Gpu::Off),
        ('v', Cpu::Off, Gpu::Clients),
        ('n', Cpu::Off, Gpu::Off),
    ] {
        key(&mut app, KeyCode::Char(shortcut));
        let demand = Demand::for_app(&app);
        assert!(demand.cpu == cpu && demand.gpu == gpu && demand.command.is_none());
    }
}

fn process(pid: u32, name: &str, cpu: f32) -> ProcessInfo {
    ProcessInfo {
        pid,
        birth_id: Some(format!("{pid}:1")),
        start_time: None,
        unavailable: Default::default(),
        ppid: Some(1),
        name: name.into(),
        exe: None,
        cmdline: vec![],
        cwd: None,
        state: "running".into(),
        user: Some("owner".into()),
        uid: Some("1000".into()),
        cpu_percent: Some(cpu),
        rss_bytes: Some(u64::from(pid) * 1024 * 1024),
        virtual_bytes: None,
        threads: None,
        io_read_bytes: None,
        io_written_bytes: None,
    }
}

fn reading(at: Instant, cpu: Option<f32>, processes: Vec<ProcessInfo>) -> Reading {
    let data = Collection {
        target: TargetObservation::NotObserved,
        metadata: CollectionMetadata {
            schema_version: SCHEMA_VERSION,
            collection_started_at: String::new(),
            collected_at: String::new(),
            collection_duration_ms: 0,
            cpu_interval_ms: Some(1000),
            scope_id: Some("scope".into()),
            scope_pid: None,
            inaccessible_processes: 0,
        },
        system: SystemMetrics {
            cpu_percent: cpu,
            memory_total_bytes: 16 << 30,
            memory_used_bytes: 12 << 30,
            memory_used_percent: 75.0,
        },
        total_processes: processes.len(),
        processes,
    };
    let graphics = super::gpu::Reading::Unavailable;
    let mut history = History::default();
    history.push(
        at,
        &data,
        &Default::default(),
        Activity::default(),
        graphics,
        vec![],
    );
    Reading {
        at,
        host: Default::default(),
        cpu_sensors: Default::default(),
        command: None,
        exited: None,
        filesystems: Filesystems::Unavailable,
        memory: Default::default(),
        history,
        data,
    }
}

/// Mirrors the collector thread: each observed reading appends one timeline
/// point, and the reading carries the accumulated snapshot.
#[derive(Default)]
struct Timeline {
    history: History,
}

impl Timeline {
    fn observe(&mut self, app: &mut App, mut reading: Reading) {
        self.history.append_sample(&mut reading);
        app.observe(reading);
    }
}

fn key(app: &mut App, code: KeyCode) {
    assert!(app.key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn focused_pid(app: &App) -> u32 {
    app.table().unwrap().0.processes[app.visible[app.cursor()].index].pid
}

#[test]
fn history_distinguishes_birth_ids_beyond_inline_capacity() {
    let mut timeline = Timeline::default();
    let mut app = App::default();
    let start = Instant::now();
    for (second, suffix) in ["old", "new"].into_iter().enumerate() {
        let mut worker = process(7, "worker", 25.);
        worker.birth_id = Some(format!("{}:{suffix}", "x".repeat(64)));
        timeline.observe(
            &mut app,
            reading(
                start + Duration::from_secs(second as u64),
                None,
                vec![worker],
            ),
        );
    }
    key(&mut app, KeyCode::Enter);
    let target = app.command_target().unwrap();
    assert_eq!(
        &app.peaks(Metric::ProcessCpu(target), 60)[58..],
        &[None, Some(25.)]
    );
}

#[test]
fn process_filters_apply_to_flat_and_tree_rows() {
    for query in ["pid:42", "user:Case", "user:123", "WORK"] {
        for tree in [false, true] {
            let mut app = App::default();
            let mut child = process(42, "worker", 10.);
            child.user = Some("Case".into());
            child.uid = Some("123".into());
            app.observe(reading(
                Instant::now(),
                None,
                vec![process(1, "init", 20.), child, process(420, "other", 30.)],
            ));
            if tree {
                key(&mut app, KeyCode::Char('t'));
            }
            for c in "/".chars().chain(query.chars()) {
                key(&mut app, KeyCode::Char(c));
            }
            assert_eq!(focused_pid(&app), 42);
            assert_eq!(app.visible.len(), if tree { 2 } else { 1 });
            key(&mut app, KeyCode::Esc);
            assert_eq!(app.visible.len(), 3);
        }
    }
}

#[test]
fn disk_rates_require_consecutive_scoped_births_and_independent_counters() {
    let at = Instant::now();
    let mut p = process(7, "worker", 0.);
    p.io_read_bytes = Some(100);
    p.io_written_bytes = Some(0);
    let mut data = reading(at, None, vec![p]).data;
    let mut history = History::default();
    let mut sample = |secs, data: &Collection| {
        history.push(
            at + Duration::from_secs(secs),
            data,
            &Default::default(),
            Activity::default(),
            super::gpu::Reading::Unavailable,
            vec![],
        );
        [SortKey::Read, SortKey::Write].map(|key| history.disk_rate(data, &data.processes[0], key))
    };
    assert_eq!(sample(0, &data), [None, None]);
    assert_eq!(sample(0, &data), [None, None]);
    data.processes[0].io_read_bytes = Some(1);
    data.processes[0].io_written_bytes = Some(100);
    assert_eq!(sample(2, &data), [None, Some(50.)]);
    data.processes[0].io_written_bytes = None;
    assert_eq!(sample(3, &data), [Some(0.), None]);
    data.processes[0].io_written_bytes = Some(200);
    assert_eq!(sample(4, &data), [Some(0.), None]);
    data.processes[0].birth_id = Some("new".into());
    assert_eq!(sample(5, &data), [None, None]);
    data.metadata.scope_id = Some("other".into());
    assert_eq!(sample(6, &data), [None, None]);
    data.metadata.scope_id = None;
    assert_eq!(sample(7, &data), [None, None]);
    assert_eq!(sample(8, &data), [None, None]);
}

#[test]
fn disk_counters_follow_identity_when_rows_move_between_samples() {
    let at = Instant::now();
    let mut timeline = Timeline::default();
    let mut app = App::default();
    for (second, rows) in [
        vec![(9, 100), (4, 800)],
        vec![(2, 300), (9, 110), (4, 850)],
        vec![(9, 130)],
    ]
    .into_iter()
    .enumerate()
    {
        let processes = rows
            .into_iter()
            .map(|(pid, bytes)| {
                let mut p = process(pid, "worker", 0.);
                p.io_read_bytes = Some(bytes);
                p
            })
            .collect();
        timeline.observe(
            &mut app,
            reading(at + Duration::from_secs(second as u64), None, processes),
        );
        let sample = app.reading.as_ref().unwrap();
        let worker = sample.data.processes.iter().find(|p| p.pid == 9).unwrap();
        assert_eq!(
            sample
                .history
                .disk_rate(&sample.data, worker, SortKey::Read),
            [None, Some(10.), Some(20.)][second]
        );
    }
}

#[test]
fn disk_interval_survives_graph_expiry_without_showing_false_zero() {
    let mut app = App::default();
    let mut timeline = Timeline::default();
    let at = Instant::now();
    for (ms, bytes, cpu) in [(0, 0, 90.), (60_500, 1, 10.)] {
        let mut p = process(7, "worker", cpu);
        p.io_read_bytes = Some(bytes);
        p.io_written_bytes = Some(0);
        timeline.observe(
            &mut app,
            reading(at + Duration::from_millis(ms), Some(cpu), vec![p]),
        );
    }
    let (data, history) = app.table().unwrap();
    assert_eq!(
        history.disk_rate(data, &data.processes[0], SortKey::Read),
        Some(1. / 60.5)
    );
    assert_eq!(app.peaks(Metric::Cpu, 1), [Some(10.)]);
    let screen = draw(&app, 200, 30).join("\n");
    let row = screen.lines().find(|line| line.contains("worker")).unwrap();
    assert!(row.contains("<1B") && row.contains("0B"), "{row}");
}

#[test]
fn disk_sort_uses_paused_timeline_and_keeps_unknowns_last() {
    let mut app = App::default();
    let mut timeline = Timeline::default();
    let at = Instant::now();
    let mut rows: Vec<_> = (1..=3).map(|pid| process(pid, "worker", 0.)).collect();
    for p in &mut rows {
        p.io_read_bytes = Some(0);
        p.io_written_bytes = Some(0);
    }
    timeline.observe(&mut app, reading(at, None, rows.clone()));
    rows[0].io_read_bytes = None;
    rows[1].io_written_bytes = Some(200);
    rows[2].io_read_bytes = Some(4096);
    timeline.observe(
        &mut app,
        reading(at + Duration::from_secs(2), None, rows.clone()),
    );
    key(&mut app, KeyCode::Char('p'));
    timeline.observe(&mut app, reading(at + Duration::from_secs(3), None, rows));
    for _ in 0..3 {
        key(&mut app, KeyCode::Char('s'));
    }
    let order = |app: &App| {
        app.table()
            .unwrap()
            .0
            .processes
            .iter()
            .map(|p| p.pid)
            .collect::<Vec<_>>()
    };
    assert_eq!(order(&app), [3, 2, 1]);
    let screen = draw(&app, 24, 9).join("\n");
    assert!(
        screen.contains("READ/s") && screen.contains("2.0K") && screen.contains("0B"),
        "{screen}"
    );
    key(&mut app, KeyCode::Char('r'));
    assert_eq!(order(&app), [2, 3, 1]);
    key(&mut app, KeyCode::Char('s'));
    assert_eq!(order(&app), [2, 1, 3]);
    let screen = draw(&app, 24, 9).join("\n");
    assert!(
        screen.contains("WRITE/s") && screen.contains("100B"),
        "{screen}"
    );
}

#[test]
fn paging_tracks_layout_and_reverse_sort_keeps_unknowns_last() {
    let mut app = App::default();
    let mut rows: Vec<_> = (1..=40)
        .map(|pid| process(pid, "test", pid as f32))
        .collect();
    rows[3].cpu_percent = None;
    app.observe(reading(Instant::now(), None, rows));
    key(&mut app, KeyCode::Char('r'));
    assert_eq!(focused_pid(&app), 1);
    assert!(draw(&app, 24, 9).join("\n").contains("CPU ↑"));
    let page = draw_with_scroll(&app, 24, 9).1;
    assert_eq!(page.page, 3);
    assert!(app.scroll(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE), page));
    assert_eq!(app.cursor(), 3);
    let bigger = draw_with_scroll(&app, 45, 37).1;
    assert!(bigger.page > page.page);
    assert!(app.scroll(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE), bigger));
    assert_eq!(app.cursor(), 0);
    key(&mut app, KeyCode::End);
    assert_eq!(focused_pid(&app), 4);
    key(&mut app, KeyCode::Char('F'));
    key(&mut app, KeyCode::Char('s'));
    assert!(!app.reversed);
    assert_eq!(focused_pid(&app), 4);
}

#[test]
fn paused_table_survives_resize_but_details_never_follow_a_reused_pid() {
    let mut app = App::default();
    let mut timeline = Timeline::default();
    let now = Instant::now();
    timeline.observe(
        &mut app,
        reading(
            now,
            Some(20.),
            vec![process(12, "old", 70.), process(13, "kept", 10.)],
        ),
    );
    key(&mut app, KeyCode::Char('p'));
    let before = draw(&app, 140, 40);
    let mut reused = process(12, "new", 99.);
    reused.birth_id = Some("replacement".into());
    timeline.observe(
        &mut app,
        reading(
            now + Duration::from_secs(1),
            Some(90.),
            vec![reused, process(13, "kept", 20.)],
        ),
    );
    assert_eq!(app.peaks(Metric::Cpu, 60)[59], Some(90.));
    let compact = draw(&app, 24, 9).join("\n");
    assert!(compact.contains("Paused") && compact.contains("old") && !compact.contains("new"));
    let after = draw(&app, 140, 40);
    let table = |lines: &[String]| {
        lines
            .iter()
            .find(|row| row.contains("old"))
            .unwrap()
            .split("│ ")
            .last()
            .unwrap()
            .to_owned()
    };
    assert_eq!(table(&before), table(&after));
    key(&mut app, KeyCode::Enter);
    assert!(
        matches!(app.detail(), Some(d) if matches!(d.status, Status::Exited) && d.record.pid == 12)
    );
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char('F'));
    key(&mut app, KeyCode::Char('r'));
    assert_eq!(focused_pid(&app), 13);
    key(&mut app, KeyCode::Char('p'));
    assert_eq!(focused_pid(&app), 13);
    assert!(draw(&app, 45, 37).join("\n").contains("new"));
}

#[test]
fn nested_folds_sum_each_process_once_and_preserve_unknown_metrics() {
    let now = Instant::now();
    let mut app = App::default();
    let mut child = process(3, "child", 20.0);
    child.ppid = Some(2);
    let mut records = vec![process(1, "root", 1.0), process(2, "worker", 30.0), child];
    app.observe(reading(now, None, records.clone()));
    key(&mut app, KeyCode::Char('t'));
    key(&mut app, KeyCode::Left);
    let totals = app.visible[app.cursor()].branch.totals().unwrap();
    assert_eq!(
        (totals.count, totals.cpu, totals.rss),
        (2, Some(50.0), Some(5 << 20))
    );
    for width in [24, 45, 140] {
        let screen = draw(&app, width, 16);
        let row = screen.iter().find(|row| row.contains("Σ work")).unwrap();
        assert!(row.contains("50.0") && row.contains("5.0M"), "{row}");
    }
    key(&mut app, KeyCode::Left);
    key(&mut app, KeyCode::Left);
    let totals = app.visible[0].branch.totals().unwrap();
    assert_eq!(
        (totals.count, totals.cpu, totals.rss),
        (3, Some(51.0), Some(6 << 20))
    );
    records[2].cpu_percent = None;
    app.observe(reading(now + Duration::from_secs(1), None, records));
    let totals = app.visible[0].branch.totals().unwrap();
    assert_eq!((totals.cpu, totals.rss), (None, Some(6 << 20)));
    key(&mut app, KeyCode::Right);
    assert!(app.visible[0].branch.totals().is_none());
    assert_eq!(app.visible[1].branch.totals().unwrap().count, 2);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Right);
    assert!(app.visible.iter().all(|row| row.branch.totals().is_none()));
}

#[test]
fn folded_counts_never_lose_digits_in_the_trace_column() {
    let mut app = App::default();
    app.observe(reading(
        Instant::now(),
        None,
        vec![process(1, "root", 20.0), process(2, "worker", 10.0)],
    ));
    key(&mut app, KeyCode::Char('t'));
    key(&mut app, KeyCode::Left);
    for (count, expected) in [
        (999, "Σ 999"),
        (1234, "Σ1234"),
        (12345, "12345"),
        (123456, ">99k"),
    ] {
        let super::tree::Branch::Closed(totals) = &mut app.visible[0].branch else {
            panic!("root should be folded");
        };
        totals.count = count;
        for (width, expected) in [(45, expected.to_owned()), (80, format!("Σ {count}"))] {
            let rows = draw(&app, width, 24);
            let row = rows.iter().find(|row| row.contains("Σ root")).unwrap();
            assert!(row.contains(&expected), "{row}");
        }
    }
}

#[test]
fn tree_filter_finds_a_folded_child_and_folds_do_not_survive_pid_reuse() {
    use super::tree::Branch;

    let now = Instant::now();
    let processes = || {
        let root = process(1, "service-root", 0.0);
        let worker = process(2, "job-worker", 30.0);
        let mut helper = process(3, "helper", 20.0);
        helper.ppid = Some(2);
        vec![root, worker, helper, process(4, "other", 10.0)]
    };
    let mut app = App::default();
    app.observe(reading(now, None, processes()));
    assert_eq!(focused_pid(&app), 2);
    key(&mut app, KeyCode::Char('t'));
    assert_eq!(focused_pid(&app), 2);
    let screen = draw(&app, 32, 16).join("\n");
    assert!(screen.contains("Tree 4/4") && screen.contains("job-worker"));
    key(&mut app, KeyCode::Left);
    assert_eq!(app.visible.len(), 3);
    assert!(matches!(
        app.visible[app.cursor()].branch,
        Branch::Closed(_)
    ));
    key(&mut app, KeyCode::Char('/'));
    for c in "helper".chars() {
        key(&mut app, KeyCode::Char(c));
    }
    assert_eq!(focused_pid(&app), 3);
    let pids = |app: &App| {
        let data = &app.reading.as_ref().unwrap().data;
        app.visible
            .iter()
            .map(|row| data.processes[row.index].pid)
            .collect::<Vec<_>>()
    };
    assert_eq!(pids(&app), [1, 2, 3]);
    key(&mut app, KeyCode::Esc);
    assert_eq!(focused_pid(&app), 2);
    assert_eq!(pids(&app), [1, 2, 4]);

    let mut replacement = processes();
    replacement[1].birth_id = Some("new generation".into());
    app.observe(reading(now + Duration::from_secs(1), None, replacement));
    assert_eq!(pids(&app), [1, 2, 3, 4]);
    key(&mut app, KeyCode::Right);
    assert_eq!(focused_pid(&app), 3);
    key(&mut app, KeyCode::Enter);
    assert!(
        app.command_target()
            .is_some_and(|target| target.process.pid == 3)
    );
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Char('t'));
    assert_eq!(focused_pid(&app), 3);
}

#[test]
fn a_committed_filter_projects_new_rankings_and_keeps_selection() {
    let mut app = App::default();
    app.observe(reading(
        Instant::now(),
        None,
        vec![
            process(40, "job-big", 3.0),
            process(5, "job-hot", 9.0),
            process(20, "other", 12.0),
        ],
    ));
    key(&mut app, KeyCode::Char('f'));
    assert!(app.searching());
    for c in "job".chars() {
        key(&mut app, KeyCode::Char(c));
    }
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Down);
    assert_eq!(focused_pid(&app), 40);
    key(&mut app, KeyCode::Char('F'));

    key(&mut app, KeyCode::Char('s'));
    assert_eq!(app.sort, SortKey::Mem);
    assert_eq!(app.cursor(), 0);
    assert_eq!(focused_pid(&app), 40);
    key(&mut app, KeyCode::Char('t'));
    assert_eq!(focused_pid(&app), 40);
    key(&mut app, KeyCode::Char('t'));
    assert_eq!(focused_pid(&app), 40);

    key(&mut app, KeyCode::Char('s'));
    assert_eq!(app.sort, SortKey::Pid);
    assert_eq!(app.cursor(), 1);
    assert_eq!(focused_pid(&app), 40);
    assert_eq!(app.visible.len(), 2);
}

#[test]
fn tree_rejects_newer_parents_and_breaks_cycles_without_dropping_rows() {
    let (mut a, b, mut c) = (
        process(1, "a", 0.0),
        process(2, "b", 0.0),
        process(3, "c", 0.0),
    );
    a.ppid = Some(2);
    c.ppid = Some(1);
    a.start_time = Some(20);
    c.start_time = Some(10);
    let mut app = App::default();
    app.observe(reading(Instant::now(), None, vec![a, b, c]));
    key(&mut app, KeyCode::Char('t'));
    let data = &app.reading.as_ref().unwrap().data;
    let rows: Vec<_> = app
        .visible
        .iter()
        .map(|row| (data.processes[row.index].pid, row.depth))
        .collect();
    assert_eq!(rows, [(3, 0), (1, 0), (2, 1)]);
}

#[test]
fn process_modes_prioritize_the_return_action_and_keep_the_sort_visible() {
    let mut app = App::default();
    app.observe(reading(
        Instant::now(),
        Some(50.),
        vec![process(1729, "worker", 180.)],
    ));
    let overview = draw(&app, 45, 37).join("\n");
    assert!(overview.contains("100% = 1 core  CPU ↓"), "{overview}");
    for (toggle, action) in [('p', "p resume"), ('F', "F unfollow")] {
        key(&mut app, KeyCode::Char(toggle));
        for width in [24, 45, 140] {
            let rows = draw(&app, width, 16);
            let footer = rows.last().unwrap();
            assert!(
                footer.starts_with(action) && footer.ends_with("q quit"),
                "{footer}"
            );
            let screen = rows.join("\n");
            assert!(screen.contains("CPU ↓"), "{screen}");
            if toggle == 'F' && width >= 45 {
                assert!(screen.contains("Follow PID 1729"), "{screen}");
            }
        }
        key(&mut app, KeyCode::Char(toggle));
    }
}

#[test]
fn ranking_keeps_the_row_unless_explicitly_following() {
    let mut app = App::default();
    let now = Instant::now();
    app.observe(reading(
        now,
        None,
        vec![process(1, "a", 3.0), process(2, "b", 2.0)],
    ));
    assert_eq!(focused_pid(&app), 1);
    app.observe(reading(
        now + Duration::from_secs(1),
        None,
        vec![process(1, "a", 3.0), process(2, "b", 4.0)],
    ));
    assert_eq!(focused_pid(&app), 2);
    key(&mut app, KeyCode::Down);
    assert_eq!(focused_pid(&app), 1);
    app.observe(reading(
        now + Duration::from_millis(1100),
        None,
        vec![process(1, "a", 6.0), process(2, "b", 4.0)],
    ));
    assert_eq!(app.cursor(), 1);
    assert_eq!(focused_pid(&app), 2);
    key(&mut app, KeyCode::Char('r'));
    assert_eq!(app.cursor(), 1);
    assert_eq!(focused_pid(&app), 1);
    key(&mut app, KeyCode::Char('r'));
    key(&mut app, KeyCode::Char('F'));
    assert!(draw(&app, 45, 37).join("\n").contains("Follow"));
    app.observe(reading(
        now + Duration::from_secs(3),
        None,
        vec![process(1, "a", 1.0), process(2, "b", 4.0)],
    ));
    assert_eq!(app.cursor(), 0);
    assert_eq!(focused_pid(&app), 2);
    key(&mut app, KeyCode::Char('F'));
    assert!(app.following.is_none());
    key(&mut app, KeyCode::Char('F'));
    key(&mut app, KeyCode::Down);
    assert!(app.following.is_none());
    key(&mut app, KeyCode::Char('F'));
    let mut reused = process(1, "replacement", 2.0);
    reused.birth_id = Some("replacement".into());
    app.observe(reading(now + Duration::from_secs(4), None, vec![reused]));
    assert!(app.following.is_none());
    let mut unknown = process(1, "unknown", 2.0);
    unknown.birth_id = None;
    app.observe(reading(now + Duration::from_secs(5), None, vec![unknown]));
    key(&mut app, KeyCode::Char('F'));
    assert!(app.following.is_none());
    for width in [24, 45, 120] {
        assert!(
            draw(&app, width, 9)
                .last()
                .unwrap()
                .contains("F: ID unverified")
        );
    }
    key(&mut app, KeyCode::Home);
    assert!(!draw(&app, 24, 9).last().unwrap().contains("unverified"));
}

#[test]
fn filter_backspace_removes_one_visible_character_and_preserves_empty_selection() {
    let mut app = App::default();
    app.observe(reading(
        Instant::now(),
        None,
        vec![process(1, "first", 20.0), process(2, "second", 10.0)],
    ));
    key(&mut app, KeyCode::Char('/'));
    for cluster in ["e\u{301}", "👩‍💻", "🇨🇦"] {
        for c in cluster.chars() {
            key(&mut app, KeyCode::Char(c));
        }
        assert!(draw(&app, 24, 6).last().unwrap().contains('▏'));
        key(&mut app, KeyCode::Backspace);
        assert!(app.filter.is_empty());
    }
    key(&mut app, KeyCode::Down);
    assert_eq!(focused_pid(&app), 2);
    key(&mut app, KeyCode::Backspace);
    assert_eq!(focused_pid(&app), 2);
}

#[test]
fn filter_byte_limit_accounts_for_the_entire_character() {
    let mut app = App::default();
    key(&mut app, KeyCode::Char('/'));
    for _ in 0..254 {
        key(&mut app, KeyCode::Char('a'));
    }
    assert!(!app.key(KeyEvent::new(KeyCode::Char('界'), KeyModifiers::NONE)));
    key(&mut app, KeyCode::Char('é'));
    assert_eq!(app.filter.len(), 256);
    let screen = draw(&app, 24, 6).join("\n");
    assert!(screen.contains("/…") && screen.contains("é▏"), "{screen}");
}

#[test]
fn filter_can_move_among_results_and_cancel_restores_selection_after_reordering() {
    let mut app = App::default();
    let now = Instant::now();
    app.observe(reading(
        now,
        None,
        vec![process(17, "worker-a", 30.0), process(18, "worker-b", 20.0)],
    ));
    key(&mut app, KeyCode::Down);
    assert_eq!(focused_pid(&app), 18);
    key(&mut app, KeyCode::Char('/'));
    key(&mut app, KeyCode::Char('w'));
    key(&mut app, KeyCode::Down);
    assert_eq!(focused_pid(&app), 18);
    app.observe(reading(
        now + Duration::from_secs(3),
        None,
        vec![process(17, "worker-a", 20.0), process(18, "worker-b", 30.0)],
    ));
    key(&mut app, KeyCode::Down);
    assert_eq!(focused_pid(&app), 17);
    key(&mut app, KeyCode::Esc);
    assert_eq!(focused_pid(&app), 18);
    assert!(app.filter.is_empty());
}

#[test]
fn process_detail_recovers_from_missing_identity_and_stops_on_confirmed_exit() {
    let mut app = App::default();
    let now = Instant::now();
    let mut history = History::default();
    let mut sample = |seconds, mut p: ProcessInfo| {
        p.io_read_bytes = Some(100 * seconds);
        let mut sample = reading(now + Duration::from_secs(seconds), None, vec![p]);
        history.append_sample(&mut sample);
        sample
    };
    app.observe(sample(0, process(17, "worker", 10.0)));
    key(&mut app, KeyCode::Enter);
    let target = app.command_target().unwrap().clone();
    let mut unknown = process(17, "unverified", 90.0);
    unknown.birth_id = None;
    app.observe(sample(1, unknown));
    assert!(
        matches!(app.detail(), Some(d) if matches!(d.status, Status::Unavailable(_)) && d.record.name == "worker")
    );
    for size in [(24, 9), (120, 36)] {
        let screen = draw(&app, size.0, size.1).join("\n");
        assert!(
            screen.contains("Unavailable") && !screen.contains("Exited"),
            "{screen}"
        );
    }
    app.observe(sample(2, process(17, "worker", 30.0)));
    app.observe(sample(3, process(17, "worker", 50.0)));
    assert!(matches!(app.detail(), Some(d) if matches!(d.status, Status::Live(_))));
    let peaks = app.detail().unwrap().peaks(&app, true, 60);
    assert_eq!(&peaks[56..], &[Some(10.), None, Some(30.), Some(50.)]);
    let mut ended = reading(now + Duration::from_secs(4), None, vec![]);
    ended.exited = Some(target);
    app.observe(ended);
    app.observe(reading(now + Duration::from_secs(75), None, vec![]));
    assert!(app.command_target().is_none());
    let Some(detail) = app.detail().filter(|d| matches!(d.status, Status::Exited)) else {
        panic!("expected confirmed exit")
    };
    assert_eq!(detail.rates[0], Some(100.));
    assert_eq!(app.detail().unwrap().peaks(&app, true, 60), peaks);
}

#[test]
fn process_exit_between_inventory_and_detail_reads_preserves_available_fields() {
    let now = Instant::now();
    let mut app = App::default();
    let sample = |secs, cpu| {
        reading(
            now + Duration::from_secs(secs),
            None,
            vec![process(17, "worker", cpu)],
        )
    };
    app.observe(sample(0, 10.));
    key(&mut app, KeyCode::Enter);
    let target = app.command_target().unwrap().clone();
    let mut live = sample(1, 20.);
    live.command = Some(CommandReading {
        index: 0,
        target: target.clone(),
        args: Some(vec!["/bin/worker".into()]),
        threads: Some(3),
    });
    app.observe(live);
    let mut final_sample = sample(2, 30.);
    final_sample.exited = Some(target.clone());
    final_sample.command = Some(CommandReading {
        index: 0,
        target,
        args: None,
        threads: Some(4),
    });
    app.observe(final_sample);
    let detail = app.detail().unwrap();
    assert!(matches!(detail.status, Status::Exited));
    assert_eq!(detail.record.cpu_percent, Some(30.));
    assert_eq!(detail.threads(), Some(4));
    assert!(matches!(detail.command(), Command::Ready(args) if args == ["/bin/worker"]));
    assert_eq!(detail.peaks(&app, true, 60)[59], Some(30.));
    assert!(app.command_target().is_none());
}

#[test]
fn narrow_detail_keeps_the_full_pid_when_identity_is_unavailable() {
    let now = Instant::now();
    let mut app = App::default();
    app.observe(reading(now, None, vec![process(1234567, "worker", 10.)]));
    key(&mut app, KeyCode::Enter);
    app.observe(reading(now + Duration::from_secs(1), None, vec![]));
    for height in [4, 9] {
        let screen = draw(&app, 24, height);
        assert!(
            screen
                .iter()
                .any(|line| line.contains("Unavailable") && line.contains("1234567")),
            "{screen:?}"
        );
    }
}

#[test]
fn detail_highlight_recovers_after_an_empty_inventory() {
    let mut app = App::default();
    let now = Instant::now();
    app.observe(reading(now, None, vec![process(17, "worker", 1.0)]));
    key(&mut app, KeyCode::Enter);
    app.observe(reading(now + Duration::from_secs(1), None, vec![]));
    app.observe(reading(
        now + Duration::from_secs(2),
        None,
        vec![process(23, "busy", 80.0), process(17, "worker", 2.0)],
    ));
    let rows = draw(&app, 120, 36);
    assert!(
        rows.iter()
            .any(|row| row.contains('›') && row.contains("worker")),
        "{rows:?}"
    );
    key(&mut app, KeyCode::Esc);
    assert_eq!(focused_pid(&app), 17);
}

#[test]
fn process_details_never_rebind_to_a_reused_pid() {
    let mut app = App::default();
    let now = Instant::now();
    app.observe(reading(now, None, vec![process(1, "first", 10.0)]));
    key(&mut app, KeyCode::Enter);
    assert!(
        matches!(app.detail(), Some(d) if matches!(d.status, Status::Live(_)) && d.record.name == "first")
    );
    let mut updated = reading(
        now + Duration::from_millis(500),
        None,
        vec![process(1, "updated", 30.0)],
    );
    updated.data.metadata.collected_at = "2026-01-01T00:01:05Z".into();
    updated.data.processes[0].start_time = Some(1767225600);
    updated.command = Some(CommandReading {
        index: 0,
        target: app.command_target().unwrap().clone(),
        args: Some(vec!["/bin/updated".into()]),
        threads: Some(3),
    });
    app.observe(updated);
    let before = draw(&app, 45, 37);
    app.observe(reading(now + Duration::from_millis(750), None, vec![]));
    assert!(matches!(app.detail(), Some(d) if matches!(d.status, Status::Unavailable(_))));
    assert!(app.command_target().is_some());
    let mut replacement = process(1, "replacement", 80.0);
    replacement.birth_id = Some("1:2".into());
    app.observe(reading(
        now + Duration::from_secs(1),
        None,
        vec![replacement],
    ));
    assert!(
        matches!(app.detail(), Some(d) if matches!(d.status, Status::Exited) && d.record.name == "updated")
    );
    let desktop = draw(&app, 120, 36).join("\n");
    assert!(
        desktop.contains("replacement") && !desktop.contains('›'),
        "{desktop}"
    );
    let after = draw(&app, 45, 37);
    let snapshot = after.join("\n");
    for fact in [
        "/bin/updated",
        "Threads: 3",
        "Runtime: 0h 01m 05s",
        "State: Exited",
    ] {
        assert!(snapshot.contains(fact), "{snapshot}");
    }
    assert!(!snapshot.contains("State: running"));
    let runtime = after
        .iter()
        .find(|line| line.starts_with("Runtime:"))
        .unwrap();
    assert_eq!(runtime.find("Threads: 3"), Some(22));
    let narrow = draw(&app, 24, 37);
    assert!(narrow.iter().any(|line| line.starts_with("Threads: 3")));
    for line in before
        .iter()
        .filter(|line| line.starts_with("CPU ") || line.starts_with("RAM "))
    {
        assert!(after.contains(line), "{line}\n{snapshot}");
    }
    for (width, height) in [(24, 4), (24, 9), (120, 36)] {
        let screen = draw(&app, width, height).join("\n");
        assert!(
            screen.contains("Exited ·") && screen.contains("updated"),
            "{screen}"
        );
    }
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Enter);
    assert!(
        matches!(app.detail(), Some(d) if matches!(d.status, Status::Live(_)) && d.record.name == "replacement")
    );
}

#[test]
fn rewritten_process_title_is_clean_at_every_detail_size() {
    let mut app = App::default();
    let now = Instant::now();
    let procs = || vec![process(20555, "node", 41.2)];
    app.observe(reading(now, None, procs()));
    key(&mut app, KeyCode::Enter);
    let mut updated = reading(now + Duration::from_secs(1), None, procs());
    updated.command = Some(CommandReading {
        index: 0,
        threads: Some(13),
        target: app.command_target().unwrap().clone(),
        args: Some(vec!["pi".into(), "".into(), "".into()]),
    });
    app.observe(updated);
    for (width, height) in [(24, 6), (24, 9), (45, 37), (120, 36)] {
        let screen = draw(&app, width, height).join("\n");
        assert!(
            screen.contains("node") && screen.contains("CPU 41.2%") && screen.contains("RAM 20.1"),
            "{screen}"
        );
        // Ignore the independent monitoring column beside wide process details.
        let (before, after) = screen.split_once("Command").unwrap();
        let column = before.rsplit('\n').next().unwrap().chars().count();
        let command: String = after.lines().nth(1).unwrap().chars().skip(column).collect();
        assert_eq!(command.trim_matches([' ', '│']), "pi", "{screen}");
    }
    for executable in ["node", "/usr/bin/node"] {
        let mut updated = reading(now + Duration::from_secs(2), None, procs());
        updated.command = Some(CommandReading {
            index: 0,
            threads: Some(13),
            target: app.command_target().unwrap().clone(),
            args: Some(vec![executable.into(), "".into(), "".into()]),
        });
        app.observe(updated);
        let screen = draw(&app, 24, 6).join("\n");
        assert!(
            screen.contains(&format!("{executable} \"\" \"\"")),
            "{screen}"
        );
    }
}

#[test]
fn detail_rewraps_when_the_executable_or_arguments_change() {
    let mut app = App::default();
    let now = Instant::now();
    app.observe(reading(now, None, vec![process(17, "node", 30.0)]));
    key(&mut app, KeyCode::Enter);
    for (i, (name, arg, expected)) in [
        ("node", "pi", "pi"),
        ("node", "pi", "pi"),
        ("pi", "pi", r#"pi """#),
        ("pi", "worker", "worker"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut sample = reading(
            now + Duration::from_secs(i as u64 + 1),
            None,
            vec![process(17, name, 30.0)],
        );
        sample.command = Some(CommandReading {
            index: 0,
            threads: Some(7),
            target: app.command_target().unwrap().clone(),
            args: Some(vec![arg.into(), String::new()]),
        });
        app.observe(sample);
        let rows = draw(&app, 45, 37);
        let heading = rows.iter().position(|row| row.trim() == "Command").unwrap();
        assert_eq!(rows[heading + 1].trim(), expected);
    }
}

#[test]
fn inspector_arrows_browse_filtered_paused_rows_without_wrapping() {
    let mut app = App::default();
    let now = Instant::now();
    app.observe(reading(
        now,
        None,
        vec![
            process(1, "worker", 30.),
            process(2, "other", 20.),
            process(3, "worker", 10.),
        ],
    ));
    for c in "/worker".chars() {
        key(&mut app, KeyCode::Char(c));
    }
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char('F'));
    key(&mut app, KeyCode::Char('p'));
    key(&mut app, KeyCode::Enter);
    let mut replacement = process(3, "replacement", 50.);
    replacement.birth_id = Some("new".into());
    app.observe(reading(
        now + Duration::from_secs(1),
        None,
        vec![replacement, process(1, "worker", 5.)],
    ));
    for (width, height) in [(24, 9), (45, 37), (110, 30)] {
        let (_, scroll) = draw_with_scroll(&app, width, height);
        let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
        assert!(!app.scroll(down, scroll));
        assert!(app.key(down));
        assert!(app.following.is_none());
        let detail = app.detail().unwrap();
        assert_eq!(detail.record.pid, 3);
        assert!(matches!(detail.status, Status::Exited));
        assert!(!app.key(down));
        key(&mut app, KeyCode::Up);
        assert_eq!(app.detail().unwrap().record.pid, 1);
    }
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Esc);
    assert_eq!(focused_pid(&app), 3);
}

#[test]
fn process_command_wraps_and_scrolls_and_old_results_do_not_cross_selections() {
    let mut app = App::default();
    let now = Instant::now();
    let procs = || vec![process(17, "python", 30.0), process(18, "python", 20.0)];
    app.observe(reading(now, None, procs()));
    key(&mut app, KeyCode::Enter);
    assert!(matches!(app.detail().unwrap().command(), Command::Loading));
    let mut updated = reading(now + Duration::from_secs(1), None, procs());
    updated.command = Some(CommandReading {
        index: 0,
        threads: Some(7),
        target: app.command_target().unwrap().clone(),
        args: Some(vec![
            "python".into(),
            "/srv/api/worker.py".into(),
            "".into(),
            "\u{1b}[31m".into(),
            "nonbreaking-".repeat(40),
            "last-argument".into(),
        ]),
    });
    app.observe(updated);
    let phone = draw(&app, 24, 9);
    assert_eq!(phone[8], "↑↓ pick · jk more q back");
    let (first, end) = draw_with_scroll(&app, 32, 16);
    assert!(end.max > 0);
    assert_eq!(end.page, 11);
    assert!(app.scroll(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE), end));
    assert_eq!(app.detail_offset, end.page.min(end.max));
    assert!(app.scroll(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE), end));
    assert_eq!(app.detail_offset, 0);
    let screen = first.join("\n");
    assert!(screen.contains("/srv/api/worker.py") && screen.contains(r#""""#));
    assert!(screen.contains("RAM 17.0 MiB"));
    let keyboard_detail = draw(&app, 32, 6).join("\n");
    assert!(
        keyboard_detail.contains("Process 17") && keyboard_detail.contains("/srv/api/worker.py")
    );
    assert!(!screen.contains('\u{1b}'));
    for _ in 0..end.max {
        assert!(app.scroll(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE), end));
        let screen = draw(&app, 32, 16).join("\n");
        assert!(screen.contains("Process 17"));
    }
    assert_eq!(app.detail_offset, end.max);
    assert!(!app.scroll(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE), end));
    let (wide, panel) = draw_with_scroll(&app, 110, 30);
    let wide = wide.join("\n");
    assert_eq!(panel.page, 12);
    assert!(wide.contains("last-argument") && wide.contains("Virtual:"));
    assert!(wide.contains("Threads: 7") && wide.contains("Runtime: —"));
    let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
    assert!(!app.scroll(down, panel));
    assert!(app.key(down));
    assert!(matches!(app.detail().unwrap().command(), Command::Loading));
    assert_eq!(app.detail_offset, 0);
    let fresh = draw(&app, 32, 16).join("\n");
    assert!(fresh.contains("Process 18") && !fresh.contains("worker.py"));
    assert_eq!(app.detail().unwrap().threads(), None);
}

#[test]
fn monitoring_shortcuts_switch_directly_and_toggle_back() {
    let mut app = App::default();
    for _ in 0..2 {
        key(&mut app, KeyCode::Char('g'));
    }
    assert!(app.at_overview());
    for origin in [false, true] {
        for page in ['c', 'v', 'n', 'd'] {
            let mut app = App::default();
            if origin {
                key(&mut app, KeyCode::Char('g'));
            }
            for shortcut in ['n', 'c', 'd', 'v'].into_iter().filter(|&key| key != page) {
                key(&mut app, KeyCode::Char(shortcut));
            }
            key(&mut app, KeyCode::Char(page));
            match page {
                'n' => assert_eq!(app.active_resource(), Some(Resource::Network)),
                'd' => assert_eq!(app.active_resource(), Some(Resource::Disk)),
                'c' => assert!(app.cpu_offset().is_some()),
                _ => assert!(app.gpu_offset().is_some()),
            }
            key(&mut app, KeyCode::Char(page));
            assert_eq!(app.graphs(), origin);
            assert_eq!(app.at_overview(), !origin);
        }
    }
}

#[test]
fn key_guide_scrolls_at_keyboard_height_without_replacing_the_current_view() {
    let mut app = App::default();
    let now = Instant::now();
    let procs = || vec![process(17, "worker?", 30.0), process(18, "worker", 20.0)];
    app.observe(reading(now, None, procs()));
    for c in ['/', '?'] {
        key(&mut app, KeyCode::Char(c));
    }
    assert_eq!(app.filter, "?");
    assert!(app.help_offset.is_none());
    key(&mut app, KeyCode::Enter);
    assert!(draw(&app, 24, 9)[8].contains('?'));
    key(&mut app, KeyCode::Enter);
    let target = app.command_target().unwrap().clone();
    let (_, detail_end) = draw_with_scroll(&app, 24, 6);
    assert!(app.scroll(
        KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE),
        detail_end
    ));
    assert_eq!(app.detail_offset, 1);

    key(&mut app, KeyCode::Char('?'));
    let (first, end) = draw_with_scroll(&app, 24, 6);
    assert!(first[0].contains("stop · keys"));
    assert!(first.iter().any(|row| row.ends_with("Inspect process")));
    assert!(first[5].contains("Esc/b back"));
    for width in [24, 52] {
        let guide = draw(&app, width, 44).join("\n");
        for action in [
            "Cycle sort key",
            "15/30/60s span",
            "Switch process",
            "Scroll down/up",
            "Back or quit",
        ] {
            assert!(guide.contains(action), "{guide}");
        }
    }
    assert!(app.scroll(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), end));
    let last = draw(&app, 24, 6).join("\n");
    assert!(last.contains("Toggle help") && last.contains("Quit"));
    let (wide, wide_end) = draw_with_scroll(&app, 110, 30);
    assert_eq!(wide_end.max, 0);
    assert!(wide.iter().any(|row| row.contains("Disk / network")));
    assert!(!app.key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE)));
    app.observe(reading(now + Duration::from_secs(1), None, procs()));
    key(&mut app, KeyCode::Esc);
    assert!(app.command_target() == Some(&target));
    assert_eq!(app.detail_offset, 1);
    key(&mut app, KeyCode::Char('b'));
    assert_eq!(app.filter, "?");
    assert_eq!(focused_pid(&app), 17);
}

#[test]
fn unavailable_scope_keeps_only_the_selected_reading() {
    let mut app = App::default();
    let now = Instant::now();
    let mut first = reading(now, None, vec![process(1, "first", 10.0)]);
    first.data.metadata.scope_id = None;
    app.observe(first);
    key(&mut app, KeyCode::Enter);
    app.observe(reading(
        now + Duration::from_secs(1),
        None,
        vec![process(1, "later", 50.0)],
    ));
    assert!(
        matches!(app.detail(), Some(d) if matches!(d.status, Status::Frozen) && d.record.name == "first")
    );
    let screen = draw(&app, 45, 37).join("\n");
    assert!(screen.contains("Snapshot · PID 1"), "{screen}");
    assert!(screen.contains("State: running"), "{screen}");
}

#[test]
fn history_window_projects_the_same_reading_across_views() {
    let mut app = App::default();
    let mut timeline = Timeline::default();
    let now = Instant::now();
    for (sec, cpu) in [(0, 90.), (15, 70.), (30, 50.), (45, 10.)] {
        timeline.observe(
            &mut app,
            reading(now + Duration::from_secs(sec), Some(cpu), vec![]),
        );
    }
    for (seconds, peak) in [(15, 10.), (30, 50.), (60, 90.)] {
        key(&mut app, KeyCode::Char('h'));
        assert_eq!(app.peaks(Metric::Cpu, 1), [Some(peak)]);
        assert_eq!(app.peaks(Metric::Cpu, 120).len(), seconds);
        assert!(draw(&app, 24, 9)[0].contains(&format!("{seconds}s")));
        let wide = draw(&app, 160, 50).join("\n");
        assert!(wide.contains(&format!("{seconds}s → now")));
        if seconds != 60 {
            assert!(!wide.contains("60s"));
        }
    }
    key(&mut app, KeyCode::Char('/'));
    key(&mut app, KeyCode::Char('h'));
    assert_eq!(app.filter, "h");
    assert_eq!(app.window_secs(), 60);
}

#[test]
fn history_coalesces_peaks_without_turning_a_missing_reading_into_zero() {
    let mut app = App::default();
    let mut timeline = Timeline::default();
    let now = Instant::now();
    for (ms, cpu) in [
        (0, Some(30.0)),
        (1010, Some(70.0)),
        (1995, Some(45.0)),
        (4000, Some(0.0)),
    ] {
        timeline.observe(
            &mut app,
            reading(now + Duration::from_millis(ms), cpu, vec![]),
        );
    }
    let full = app.peaks(Metric::Cpu, 60);
    assert_eq!(
        &full[55..],
        &[Some(30.0), Some(70.0), Some(45.0), None, Some(0.0)]
    );
    let compact = app.peaks(Metric::Cpu, 30);
    assert_eq!(&compact[27..], &[Some(30.0), Some(70.0), Some(0.0)]);
    timeline.observe(
        &mut app,
        reading(now + Duration::from_secs(64), None, vec![]),
    );
    assert_eq!(app.peaks(Metric::Cpu, 60), vec![None; 60]);
}

#[test]
fn peaks_come_from_the_readings_timeline_not_from_observe_calls() {
    // The collector owns the timeline: points from readings the UI never
    // consumed still appear once a later reading carrying them is observed.
    let mut timeline = Timeline::default();
    let now = Instant::now();
    let mut last = None;
    for (seconds, cpu) in [(0, 30.0), (1, 70.0), (2, 45.0)] {
        let mut reading = reading(now + Duration::from_secs(seconds), Some(cpu), vec![]);
        timeline.history.append_sample(&mut reading);
        last = Some(reading);
    }
    let mut app = App::default();
    app.observe(last.unwrap());
    assert_eq!(
        &app.peaks(Metric::Cpu, 60)[57..],
        &[Some(30.0), Some(70.0), Some(45.0)]
    );
}

#[test]
fn process_peaks_follow_pid_across_shifting_history_rows() {
    let mut timeline = Timeline::default();
    let mut app = App::default();
    let start = Instant::now();
    let mut neighbor = process(8, "neighbor", 90.);
    // Birth tokens need only distinguish generations of the same PID.
    neighbor.birth_id = Some("7:1".into());
    for (second, rows) in [
        vec![process(7, "worker", 10.)],
        vec![process(3, "other", 0.), process(7, "worker", 20.)],
        vec![process(7, "worker", 30.), neighbor],
        vec![process(3, "other", 0.), process(7, "worker", 40.)],
    ]
    .into_iter()
    .enumerate()
    {
        timeline.observe(
            &mut app,
            reading(start + Duration::from_secs(second as u64), None, rows),
        );
    }
    key(&mut app, KeyCode::Enter);
    let target = app.command_target().unwrap();
    assert_eq!(
        &app.peaks(Metric::ProcessCpu(target), 60)[56..],
        &[Some(10.), Some(20.), Some(30.), Some(40.)]
    );
}

#[test]
fn process_peaks_join_only_the_same_birth_and_keep_missing_samples() {
    use stop::model::ProcessIdentity;

    use super::state::Identity;

    let mut history = History::default();
    let now = Instant::now();
    for (seconds, cpu, rss, birth, scope) in [
        (0, 10.0, Some(100), "7:1", "scope"),
        (1, 50.0, Some(200), "7:1", "scope"),
        (2, 99.0, Some(300), "7:2", "scope"),
        (3, 80.0, Some(400), "7:1", "other"),
        (4, 30.0, None, "7:1", "scope"),
    ] {
        let mut p = process(7, "worker", cpu);
        p.rss_bytes = rss;
        p.birth_id = Some(birth.into());
        let mut data = reading(now, None, vec![p]).data;
        data.metadata.scope_id = Some(scope.into());
        if seconds == 1 {
            data.processes.push(process(2, "neighbor", 20.));
        }
        history.push(
            now + Duration::from_secs(seconds),
            &data,
            &Default::default(),
            Activity::default(),
            super::gpu::Reading::Unavailable,
            vec![],
        );
    }
    let id = Identity {
        scope: "scope".into(),
        process: ProcessIdentity {
            pid: 7,
            birth_id: "7:1".into(),
        },
    };
    assert_eq!(
        &history.peaks(Metric::ProcessCpu(&id), 60, 60)[55..],
        &[Some(10.0), Some(50.0), None, None, Some(30.)]
    );
    assert_eq!(
        &history.peaks(Metric::ProcessRam(&id), 60, 60)[55..],
        &[Some(100.0), Some(200.0), None, None, None]
    );
}

#[test]
fn process_sparklines_preserve_multicore_peaks_and_measured_zero() {
    let mut app = App::default();
    let mut timeline = Timeline::default();
    let start = Instant::now();
    for (second, cpu) in [200.0, 800.0].into_iter().enumerate() {
        let mut p = process(7, "worker", cpu);
        p.rss_bytes = Some(0);
        timeline.observe(
            &mut app,
            reading(start + Duration::from_secs(second as u64), None, vec![p]),
        );
    }
    key(&mut app, KeyCode::Enter);
    // 30 cells for 60 samples: the final cell contains both observations.
    let rows = draw(&app, 34, 24);
    assert!(
        rows.iter()
            .any(|row| row.starts_with("CPU ") && row.ends_with('⣸'))
    );
    assert!(
        rows.iter()
            .any(|row| row.starts_with("RAM ") && row.ends_with('⣀'))
    );
    // Wider plots repeat bins instead of inserting gaps between samples.
    let wide = draw(&app, 64, 24);
    assert!(
        wide.iter()
            .any(|row| row.starts_with("CPU ") && row.ends_with("⣀⣿"))
    );
}

#[test]
fn process_detail_shows_cpu_and_ram_history_when_there_is_room() {
    let mut timeline = Timeline::default();
    let mut app = App::default();
    let start = Instant::now();
    for second in 0..5u32 {
        let mut p = process(7, "worker", 20.0 + second as f32 * 10.0);
        p.rss_bytes = Some(100 << 20);
        p.io_read_bytes = Some(u64::from(second) << 20);
        timeline.observe(
            &mut app,
            reading(
                start + Duration::from_secs(u64::from(second)),
                Some(25.0),
                vec![p],
            ),
        );
    }
    key(&mut app, KeyCode::Enter);
    let portrait = draw(&app, 45, 37).join("\n");
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let summary = portrait.split_once("Command").unwrap().0;
        assert!(summary.contains("Read 1.0M/s · Write —"), "{portrait}");
        assert!(
            draw(&app, 24, 9)
                .join("\n")
                .contains("Read 1.0M/s · Write —")
        );
    }
    let cpu_line = portrait
        .lines()
        .find(|line| line.starts_with("CPU ") && line.chars().any(braille))
        .unwrap();
    assert!(!cpu_line.contains('▁'), "{cpu_line}");
    let ram_line = portrait
        .lines()
        .find(|line| line.starts_with("RAM "))
        .unwrap();
    assert!(ram_line.chars().any(braille), "{ram_line}");
    assert!(
        portrait.contains("Processes")
            && portrait.contains("›")
            && portrait.lines().filter(|s| s.chars().any(braille)).count() > 2,
        "{portrait}"
    );
    // At keyboard height the command keeps priority over history.
    let keyboard = draw(&app, 32, 6).join("\n");
    assert!(
        !keyboard.lines().any(|line| line.starts_with("RAM ")),
        "{keyboard}"
    );
}

#[test]
fn footer_only_shows_labeled_shortcuts() {
    for sequence in ["", "g", "c", "v", "d", "df", "n", "t"] {
        let mut app = App::default();
        for c in sequence.chars() {
            key(&mut app, KeyCode::Char(c));
        }
        for width in [24, 32, 45, 80, 110, 140] {
            let rows = draw(&app, width, 16);
            let footer = rows.last().unwrap();
            let (actions, end) = footer.split_once("? keys").unwrap();
            assert_eq!(
                end,
                if app.at_overview() {
                    " · q quit"
                } else {
                    " · q back"
                }
            );
            for pair in actions.trim().split(" · ") {
                let (key, action) = pair.split_once(' ').unwrap_or_else(|| panic!("{footer}"));
                assert!(key.chars().count() <= 2 && action.len() >= 3, "{footer}");
            }
            if width == 110 && sequence.is_empty() {
                assert!(
                    footer.contains("s sort · p pause · t tree · F follow · r reverse"),
                    "{footer}"
                );
                assert!(footer.contains("g graphs · h span"), "{footer}");
            }
        }
    }
}

#[test]
fn filtered_overview_keeps_query_at_keyboard_height() {
    let mut app = App::default();
    for c in "/worker".chars() {
        key(&mut app, KeyCode::Char(c));
    }
    key(&mut app, KeyCode::Enter);
    for width in [24, 25, 26, 32, 45, 120] {
        let rows = draw(&app, width, 4);
        let footer = rows.last().unwrap();
        assert!(
            footer.starts_with("/worker")
                && footer.contains("⌫ edit")
                && footer.contains("Esc clear"),
            "{footer}"
        );
        if width >= 45 {
            assert!(
                footer.contains("↵ info") && footer.ends_with("? keys"),
                "{footer}"
            );
        }
    }
}

#[test]
fn editing_an_applied_filter_keeps_the_inspector_and_its_scroll_position() {
    let mut app = App::default();
    app.observe(reading(
        Instant::now(),
        None,
        vec![
            process(1, "other", 30.0),
            process(2, "store", 20.0),
            process(3, "stop", 10.0),
        ],
    ));
    for c in "/stop".chars() {
        key(&mut app, KeyCode::Char(c));
    }
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Enter);
    let target = app.command_target().unwrap().clone();
    app.detail_offset = 1;
    for (width, height) in [(24, 4), (45, 37), (110, 30)] {
        let rows = draw(&app, width, height);
        let footer = rows.last().unwrap();
        assert!(
            footer.starts_with("/stop") && footer.contains("⌫ edit") && footer.ends_with("q back"),
            "{footer}"
        );
    }
    key(&mut app, KeyCode::Backspace);
    assert_eq!(app.filter, "sto");
    assert!(app.searching());
    assert_eq!(focused_pid(&app), 3);
    assert!(draw(&app, 45, 37).last().unwrap().contains("2 rows"));
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.filter, "stop");
    key(&mut app, KeyCode::Char('/'));
    for c in ['j', 'k'] {
        let event = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        assert!(!app.scroll(event, Scroll::lines(10)));
        assert!(app.key(event));
    }
    assert_eq!(app.filter, "stopjk");
    assert!(app.visible.is_empty());
    key(&mut app, KeyCode::Enter);
    for query in ["stopj", "stop", "sto", "st", "s", ""] {
        key(&mut app, KeyCode::Backspace);
        assert_eq!(app.filter, query);
        assert_eq!(app.searching(), !query.is_empty());
        assert!(app.command_target() == Some(&target));
        assert_eq!(app.detail_offset, 1);
    }
    assert_eq!(app.visible.len(), 3);
    assert_eq!(app.highlighted_row(), Some(2));
    key(&mut app, KeyCode::Esc);
    assert!(app.at_overview());
    assert_eq!(focused_pid(&app), 3);
}

#[test]
fn explicitly_replacing_a_filter_keeps_shortcuts_as_text() {
    for edit in ['/', 'f'] {
        let mut app = App::default();
        for c in "/stop".chars() {
            key(&mut app, KeyCode::Char(c));
        }
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Char(edit));
        for _ in 0..4 {
            key(&mut app, KeyCode::Backspace);
        }
        assert!(app.searching() && app.filter.is_empty());
        for c in "quick".chars() {
            key(&mut app, KeyCode::Char(c));
        }
        assert_eq!(app.filter, "quick");
        key(&mut app, KeyCode::Esc);
        assert_eq!(app.filter, "stop");
    }
}

#[test]
fn filtered_footer_keeps_the_same_prefix_when_opening_details() {
    for query in ["stop", "long-process-name-for-clipping"] {
        let mut app = App::default();
        app.observe(reading(Instant::now(), None, vec![process(1, query, 1.0)]));
        key(&mut app, KeyCode::Char('/'));
        for c in query.chars() {
            key(&mut app, KeyCode::Char(c));
        }
        key(&mut app, KeyCode::Enter);
        let prefixes = |app: &App| {
            (24..=45)
                .map(|width| {
                    let rows = draw(app, width, 9);
                    rows.last()
                        .unwrap()
                        .split_once("⌫ edit")
                        .unwrap()
                        .0
                        .to_owned()
                })
                .collect::<Vec<_>>()
        };
        let list = prefixes(&app);
        key(&mut app, KeyCode::Enter);
        assert!(app.detail().is_some());
        assert_eq!(prefixes(&app), list);
    }
}

#[test]
fn erasing_or_clearing_a_list_filter_keeps_the_selected_match() {
    for clear in [KeyCode::Esc, KeyCode::Backspace] {
        let mut app = App::default();
        app.observe(reading(
            Instant::now(),
            None,
            vec![
                process(1, "other", 30.0),
                process(2, "a", 20.0),
                process(3, "ab", 10.0),
            ],
        ));
        key(&mut app, KeyCode::Char('/'));
        key(&mut app, KeyCode::Char('a'));
        key(&mut app, KeyCode::Enter);
        // The first match is highlighted without an explicit cursor movement.
        assert_eq!(focused_pid(&app), 2);
        key(&mut app, clear);
        assert!(!app.searching() && app.filter.is_empty());
        assert_eq!(focused_pid(&app), 2);
        key(&mut app, KeyCode::Char('/'));
        key(&mut app, KeyCode::Char('a'));
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Down);
        key(&mut app, clear);
        assert!(!app.searching() && app.filter.is_empty());
        assert_eq!(focused_pid(&app), 3);
        assert!(!app.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE)));
    }
}

#[test]
fn process_detail_signals_share_dashboard_colors_and_respect_monochrome() {
    let mut app = App::default();
    app.observe(reading(
        Instant::now(),
        None,
        vec![process(1, "stop", 30.0)],
    ));
    key(&mut app, KeyCode::Enter);
    for (width, height) in [(45, 37), (110, 30)] {
        for color in [true, false] {
            let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
            term.draw(|frame| {
                view::render(frame, &app, color);
            })
            .unwrap();
            let buffer = term.backend().buffer();
            let mut cpu = vec![];
            let mut ram = vec![];
            let mut left = None;
            for row in buffer.content().chunks_exact(width as usize) {
                let text: String = row.iter().map(|c| c.symbol()).collect();
                if let Some((prefix, _)) = text.split_once("Process 1") {
                    left = Some(prefix.chars().count());
                }
                let Some(left) = left else { continue };
                if text.contains("Command") {
                    break;
                }
                for cells in row[left..].windows(4) {
                    let label: String = cells.iter().map(|cell| cell.symbol()).collect();
                    match label.as_str() {
                        "CPU " => cpu.push(cells[0].fg),
                        "RAM " => ram.push(cells[0].fg),
                        _ => {}
                    }
                }
            }
            assert_eq!(cpu.len(), 2);
            assert_eq!(ram.len(), 2);
            assert_eq!(cpu[0], cpu[1]);
            assert_eq!(ram[0], ram[1]);
            assert_eq!(cpu != ram, color);
        }
    }
}

#[test]
fn active_view_key_is_highlighted_without_color() {
    let mut app = App::default();
    for c in ['g', 'c', 'v', 'd', 'f', 'n'] {
        key(&mut app, KeyCode::Char(c));
        for width in [45, 60, 120] {
            let mut term = Terminal::new(TestBackend::new(width, 16)).unwrap();
            term.draw(|frame| {
                super::view::render(frame, &app, false);
            })
            .unwrap();
            let buf = term.backend().buffer();
            let highlighted: String = (0..width)
                .map(|x| &buf[(x, 15)])
                .filter(|cell| cell.modifier.contains(ratatui::style::Modifier::REVERSED))
                .map(|cell| cell.symbol())
                .collect();
            assert_eq!(highlighted, if c == 'f' { 'd' } else { c }.to_string());
            let footer: String = (0..width).map(|x| buf[(x, 15)].symbol()).collect();
            if c != 'g' {
                assert!(!footer.contains("g graphs"), "{footer}");
            }
            if c != 'f' && width >= 60 {
                assert!(footer.contains("h span"), "{footer}");
            }
        }
    }
}

#[test]
fn overview_footer_keeps_quit_whole_across_spacing_changes() {
    let app = App::default();
    for width in [24, 37, 38, 45, 90, 91, 101, 102] {
        let rows = draw(&app, width, 9);
        let footer = rows.last().unwrap().trim_end();
        assert!(
            footer.starts_with("/ find") && footer.ends_with("? keys · q quit"),
            "{footer}"
        );
    }
}

#[test]
fn compact_pid_tracks_selection_and_inspection_keeps_the_same_neighbours() {
    let mut app = App::default();
    app.observe(reading(
        Instant::now(),
        Some(25.),
        vec![process(420, "worker", 50.), process(421, "worker", 20.)],
    ));
    assert!(draw(&app, 24, 9).join("\n").contains("PID 420  1/2"));
    key(&mut app, KeyCode::Down);
    assert!(draw(&app, 24, 9).join("\n").contains("PID 421  2/2"));
    key(&mut app, KeyCode::Enter);
    for (w, h) in [(45, 37), (80, 24), (140, 42)] {
        let rows = draw(&app, w, h);
        assert!(rows.iter().any(|r| r.contains("Process 421")));
        assert!(rows.iter().any(|r| r.contains("420 worker")));
        assert!(
            rows.iter()
                .any(|r| r.contains("›") && r.contains("421 worker"))
        );
    }
    assert!(!draw(&app, 24, 7).join("\n").contains("Processes"));
    key(&mut app, KeyCode::Up);
    assert!(
        draw(&app, 45, 37)
            .iter()
            .any(|r| r.contains("›") && r.contains("420 worker"))
    );
}

#[test]
fn narrow_process_heading_keeps_sort_direction_with_large_counts() {
    let mut app = App::default();
    let mut sample = reading(Instant::now(), None, vec![process(17, "worker", 10.)]);
    sample.data.total_processes = 12345;
    app.observe(sample);
    for c in ['/', 'w'] {
        key(&mut app, KeyCode::Char(c));
    }
    key(&mut app, KeyCode::Enter);
    app.sort = SortKey::Write;
    for c in ['t', 'p', 'r'] {
        key(&mut app, KeyCode::Char(c));
    }
    for width in [24, 45, 24] {
        let rows = draw(&app, width, 9);
        let heading = rows.iter().find(|row| row.starts_with("Paused")).unwrap();
        assert!(
            heading.contains("1/12345") && heading.ends_with("Write ↑"),
            "{heading}"
        );
    }
}

#[test]
fn grouped_cpu_spacing_uses_only_spare_plot_rows() {
    let mut app = App::default();
    let mut sample = reading(Instant::now(), Some(25.), vec![]);
    sample
        .history
        .set_cpus((0..16).map(|i| (format!("cpu{i}"), Some(25.))).collect());
    sample.cpu_sensors.groups = Some(super::cpu_sensors::Groups {
        performance: (4..16).collect(),
        efficiency: (0..4).collect(),
    });
    app.observe(sample);
    key(&mut app, KeyCode::Char('c'));
    for (width, height, plot, gap) in [(112, 48, 2, 0), (112, 49, 2, 1), (45, 37, 1, 0)] {
        let rows = draw(&app, width, height);
        let at = |label: &str| rows.iter().position(|row| row.contains(label)).unwrap();
        assert_eq!(at("cpu4 ") - at("Performance"), plot);
        assert_eq!(at("Efficiency") - at("cpu15 "), 1 + gap);
        assert_eq!(at("cpu0 ") - at("Efficiency"), plot);
        if gap == 1 {
            assert_eq!(rows[at("Efficiency") - 1].trim_matches('│').trim(), "");
        }
    }
}

#[test]
fn grouped_cpu_scroll_range_survives_phone_resize() {
    let mut app = App::default();
    let mut sample = reading(Instant::now(), Some(100.), vec![]);
    sample
        .history
        .set_cpus((0..16).map(|i| (format!("cpu{i}"), Some(100.))).collect());
    sample.cpu_sensors.groups = Some(super::cpu_sensors::Groups {
        performance: (0..12).collect(),
        efficiency: (12..16).collect(),
    });
    sample.cpu_sensors.performance_mhz = Some(3500);
    app.observe(sample);
    key(&mut app, KeyCode::Char('c'));
    for width in [24, 30, 45, 24] {
        let rows = draw(&app, width, 9);
        let heading = rows.iter().find(|row| row.contains("3500MHz")).unwrap();
        assert!(
            heading.contains("100.0%") && heading.ends_with("1–4/12"),
            "{heading}"
        );
        assert!(rows[7].starts_with("cpu3"), "{rows:?}");
    }
    let end = draw_with_scroll(&app, 24, 9).1;
    for offset in 1..=end.max {
        assert!(app.scroll(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), end));
        let rows = draw(&app, 24, 9);
        let names: Vec<_> = rows
            .iter()
            .filter_map(|row| {
                row.strip_prefix("cpu")?
                    .split_whitespace()
                    .next()?
                    .parse::<usize>()
                    .ok()
            })
            .collect();
        assert!(
            names.starts_with(&[offset, offset + 1, offset + 2]),
            "{rows:?}"
        );
    }
    let rows = draw(&app, 24, 9);
    assert!(rows[7].starts_with("cpu15"), "{rows:?}");
}

#[test]
fn long_command_keeps_pid_and_scroll_position_at_phone_width() {
    let mut app = App::default();
    let now = Instant::now();
    let sample = |at| reading(at, None, vec![process(1234567, "worker", 10.)]);
    app.observe(sample(now));
    key(&mut app, KeyCode::Enter);
    let mut updated = sample(now + Duration::from_secs(1));
    updated.command = Some(CommandReading {
        index: 0,
        threads: None,
        target: app.command_target().unwrap().clone(),
        args: Some(vec!["x".repeat(3000)]),
    });
    app.observe(updated);
    let (_, end) = draw_with_scroll(&app, 24, 9);
    assert!(app.scroll(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), end));
    let rows = draw(&app, 24, 9);
    assert!(
        rows[1].contains("1234567") && rows[1].ends_with(&format!("/{}", end.max + 4)),
        "{}",
        rows[1]
    );
}

fn draw(app: &App, width: u16, height: u16) -> Vec<String> {
    draw_with_scroll(app, width, height).0
}

fn draw_with_scroll(app: &App, width: u16, height: u16) -> (Vec<String>, Scroll) {
    let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut scroll_end = Scroll::default();
    term.draw(|frame| scroll_end = view::render(frame, app, false))
        .unwrap();
    let rows = term
        .backend()
        .buffer()
        .content()
        .chunks_exact(usize::from(width))
        .map(|row| row.iter().map(|cell| cell.symbol()).collect())
        .collect();
    (rows, scroll_end)
}

#[test]
fn both_graphs_and_process_rows_fit_on_a_phone_sized_terminal() {
    let mut app = App::default();
    let procs = (1..=12)
        .map(|pid| process(pid, &format!("background-worker-{pid:02}"), 10.0))
        .collect();
    app.observe(reading(Instant::now(), Some(80.0), procs));
    let screen = draw(&app, 32, 16);
    assert!(screen[0].contains("60s"), "{screen:?}");
    assert!(
        screen[1].starts_with("CPU  80.0%") && screen[2].ends_with(braille),
        "{screen:?}"
    );
    assert!(
        screen[3].starts_with("RAM  75.0%  12.0 / 16.0 GiB") && screen[4].ends_with(braille),
        "{screen:?}"
    );
    let rows = |screen: &[String]| {
        screen
            .iter()
            .filter(|line| line.contains("background"))
            .count()
    };
    assert_eq!(rows(&screen), 6);
    assert!(screen[15].contains("? keys · q quit"));
    assert_eq!(rows(&draw(&app, 30, 13)), 3);
    let compact = draw(&app, 24, 9);
    assert!(compact[8].contains("? keys · q quit"));
    assert!(
        compact[1].contains("CPU") && compact[2].contains("RAM"),
        "{compact:?}"
    );
    assert!(
        !compact.iter().any(|line| line.starts_with("Disk ")),
        "{compact:?}"
    );
    assert!(
        compact[4].contains("NAME") && !compact[4].contains("PID"),
        "{compact:?}"
    );
    assert_eq!(
        compact[5..8]
            .iter()
            .filter(|r| r.contains("backgro"))
            .count(),
        3
    );
    // When a keyboard leaves too few rows for the overview, the process list
    // and filter still work. At less than four rows, at least keep the input.
    assert!(draw(&app, 24, 3)[0].contains("Resize to 24 × 9"));
    key(&mut app, KeyCode::Char('/'));
    key(&mut app, KeyCode::Char('w'));
    let with_keyboard = draw(&app, 24, 6);
    assert!(with_keyboard[5].contains("/w▏") && with_keyboard[5].contains("apply"));
    assert!(with_keyboard[2].starts_with("›backgro"));
    assert!(draw(&app, 24, 3)[2].contains("/w▏"));
    for c in "orker-with-a-long-name".chars() {
        key(&mut app, KeyCode::Char(c));
    }
    let short = draw(&app, 24, 6).join("\n");
    assert!(
        short.contains("No matching processes") && short.contains("/…") && short.contains("name▏")
    );
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::End);
    let end = draw(&app, 32, 16);
    assert!(
        end.iter()
            .any(|line| line.starts_with("›background") && line.ends_with("12.0M"))
    );
    key(&mut app, KeyCode::Char('s'));
    let ranked_by_ram = draw(&app, 32, 16);
    assert!(ranked_by_ram.iter().any(|line| line.contains("RAM ↓")));
    assert!(
        ranked_by_ram
            .iter()
            .any(|line| line.contains("CPU%") && line.ends_with("RAM"))
    );
    key(&mut app, KeyCode::Char('s'));
    let ranked_by_pid = draw(&app, 32, 16);
    assert!(
        ranked_by_pid
            .iter()
            .any(|line| line.starts_with("›     12"))
    );
    assert!(
        ranked_by_pid
            .iter()
            .any(|line| line.contains("PID") && line.contains("NAME") && !line.contains("RAM"))
    );
}

fn braille(c: char) -> bool {
    ('\u{2801}'..='\u{28ff}').contains(&c)
}

#[test]
fn cpu_history_precedes_focus_and_follows_names_across_reordering() {
    let now = Instant::now();
    let mut timeline = Timeline::default();
    let mut app = App::default();
    for (second, loads) in [
        vec![("cpu0".into(), Some(10.0)), ("cpu1".into(), Some(75.0))],
        vec![("cpu0".into(), Some(25.0))],
        vec![("cpu1".into(), Some(100.0)), ("cpu0".into(), None)],
    ]
    .into_iter()
    .enumerate()
    {
        let mut sample = reading(now + Duration::from_secs(second as u64), Some(50.0), vec![]);
        sample.history.set_cpus(loads);
        sample.cpu_sensors.temp_c = Some(81);
        sample.cpu_sensors.mhz = vec![Some(3750), None];
        sample.cpu_sensors.cores = vec![Some(72), None];
        timeline.observe(&mut app, sample);
    }
    key(&mut app, KeyCode::Char('g'));
    key(&mut app, KeyCode::Char('c'));
    let history = app.peaks(Metric::LogicalCpu(0, "cpu1"), 60);
    assert_eq!(&history[57..], &[Some(75.0), None, Some(100.0)]);
    let phone = draw(&app, 45, 37);
    assert!(phone[0].contains("60s"));
    let header = phone
        .iter()
        .position(|row| row.starts_with("╭─Logical CPUs"))
        .unwrap();
    assert!(phone.join("\n").contains("Temp 81°C"));
    assert!(phone[header + 1].contains(braille));
    let core = phone.iter().find(|row| row.starts_with("│ cpu1 ")).unwrap();
    assert!(
        core.contains("3750MHz") && core.ends_with("100.0%  72°C │"),
        "{phone:?}"
    );
    assert!(phone[34].starts_with("│ cpu0") && phone[34].ends_with("— │"));
    assert!(phone[35].starts_with("╰─"));
    let tiny = draw(&app, 24, 4);
    assert!(
        tiny[1].contains("100.0%") && tiny[1].ends_with("72°C"),
        "{tiny:?}"
    );
    let wide = draw(&app, 140, 40);
    let core = wide.iter().find(|row| row.starts_with("│ cpu1 ")).unwrap();
    assert!(core.contains(braille) && core.contains("100.0%"));
    assert!(!core.contains(['█', '·']));
    assert_eq!(draw(&app, 45, 37), phone);
}

#[test]
fn cpu_sensor_arrival_does_not_reflow_either_graph() {
    let mut app = App::default();
    let sample = || {
        let mut reading = reading(Instant::now(), Some(25.), vec![]);
        reading
            .history
            .set_cpus((0..16).map(|n| (format!("cpu{n}"), Some(10.))).collect());
        reading
    };
    key(&mut app, KeyCode::Char('c'));
    let positions = |app: &App| {
        [(24, 9), (45, 37), (80, 24), (140, 40)].map(|(width, height)| {
            let (rows, end) = draw_with_scroll(app, width, height);
            let cores: Vec<_> = rows
                .iter()
                .enumerate()
                .filter_map(|(i, row)| row.contains("cpu").then_some(i))
                .collect();
            assert!(!cores.is_empty());
            let graph: Vec<_> = rows
                .iter()
                .enumerate()
                .filter(|(_, row)| {
                    row.contains(braille) || row.contains("CPU  ") || row.starts_with('╰')
                })
                .map(|(i, row)| (i, row.clone()))
                .collect();
            (cores, graph, end)
        })
    };
    app.observe(sample());
    let opening = positions(&app);
    let mut live = sample();
    live.cpu_sensors.thermal = Some("nominal");
    live.cpu_sensors.system_mw = Some(14250);
    live.cpu_sensors.battery = Some(super::cpu_sensors::Battery {
        percent: Some(75),
        status: Some("discharging"),
    });
    app.observe(live);
    assert_eq!(positions(&app), opening);
    app.observe(sample());
    assert_eq!(positions(&app), opening);
}

#[test]
fn cpu_page_separates_chip_power_from_system_power_and_shows_topology() {
    let mut app = App::default();
    let mut sample = reading(Instant::now(), Some(25.), vec![]);
    sample
        .history
        .set_cpus((0..16).map(|n| (format!("cpu{n}"), Some(10.))).collect());
    sample.cpu_sensors.info = Some(super::cpu_sensors::CpuInfo {
        model: "Apple M3 Max".into(),
        topology: Some("12P + 4E".into()),
    });
    sample.cpu_sensors.cpu_mw = Some(479);
    sample.cpu_sensors.system_mw = Some(25200);
    sample.host.load = Some([1., 2., 3.]);
    app.observe(sample);
    assert!(draw(&app, 140, 40)[1].contains("0.48W"));
    key(&mut app, KeyCode::Char('c'));
    let narrow = draw(&app, 24, 9);
    assert!(narrow[0].starts_with("12P + 4E · 60s"));
    assert!(narrow[8].starts_with("↑↓ more"));
    for width in [45, 110] {
        let rows = draw(&app, width, 37);
        assert!(rows[0].contains("Apple M3 Max · 12P + 4E · 60s"));
        let screen = rows.join("\n");
        assert!(
            screen.contains("CPU 0.48W")
                && screen.contains("System 25.2W")
                && !screen.contains("s ago")
        );
        if width == 110 {
            assert!(screen.contains("Load 1.00 2.00 3.00"));
        }
    }
}

#[test]
fn thermal_pressure_does_not_move_load_or_emphasize_other_fields() {
    use ratatui::style::Modifier;

    let mut app = App::default();
    let mut sample = reading(Instant::now(), Some(25.), vec![]);
    sample.history.set_cpus(vec![("cpu0".into(), Some(25.))]);
    sample.host.load = Some([10.72, 8.84, 7.63]);
    let s = &mut sample.cpu_sensors;
    s.user_system = Some((57.4, 19.2));
    s.temp_c = Some(78);
    s.cpu_mw = Some(32300);
    s.system_mw = Some(76600);
    s.battery = Some(super::cpu_sensors::Battery {
        percent: Some(80),
        status: Some("plugged"),
    });
    app.observe(sample);
    key(&mut app, KeyCode::Char('c'));
    let mut term = Terminal::new(TestBackend::new(45, 37)).unwrap();
    let mut load_row = None;
    for (state, label) in [
        ("nominal", ""),
        ("fair", ""),
        ("serious", "! Thermal serious"),
        ("critical", "! Thermal critical"),
    ] {
        app.reading.as_mut().unwrap().cpu_sensors.thermal = Some(state);
        term.draw(|frame| {
            view::render(frame, &app, false);
        })
        .unwrap();
        let (y, row) = term
            .backend()
            .buffer()
            .content()
            .as_chunks::<45>()
            .0
            .iter()
            .enumerate()
            .find(|(_, row)| row[0].symbol() == "L")
            .unwrap();
        assert_eq!(*load_row.get_or_insert(y), y);
        let line: String = row.iter().map(|cell| cell.symbol()).collect();
        let suffix = line.strip_prefix("Load 10.72 8.84 7.63").unwrap();
        assert_eq!(suffix.trim(), label);
        assert!(!row[0].modifier.contains(Modifier::BOLD));
        assert_eq!(row[44].modifier.contains(Modifier::BOLD), !label.is_empty());
    }
}

#[test]
fn cpu_groups_follow_native_slots_and_keep_unknowns() {
    let mut app = App::default();
    let mut sample = reading(Instant::now(), Some(25.), vec![]);
    sample.history.set_cpus(vec![
        ("cpu0".into(), None),
        ("cpu1".into(), Some(30.)),
        ("cpu2".into(), Some(70.)),
    ]);
    let s = &mut sample.cpu_sensors;
    s.groups = Some(super::cpu_sensors::Groups {
        performance: vec![1, 2],
        efficiency: vec![0],
    });
    s.performance_mhz = Some(3500);
    s.efficiency_mhz = Some(900);
    s.user_system = Some((20., 5.));
    s.temp_c = Some(63);
    s.performance_c = Some(68);
    s.efficiency_c = Some(54);
    s.thermal = Some("serious");
    app.observe(sample);
    key(&mut app, KeyCode::Char('c'));
    let screen = draw(&app, 45, 37).join("\n");
    for field in [
        "! Thermal serious",
        "Temp 63°C",
        "User 20.0%",
        "Sys 5.0%",
        "Performance  50.0%  3500MHz  68°C",
        "Efficiency  —  900MHz  54°C",
    ] {
        assert!(screen.contains(field), "{screen}");
    }
    assert!(screen.find("cpu2").unwrap() < screen.find("cpu0").unwrap());
    assert!(screen.contains("├─Efficiency") && !screen.contains("1–2/2"));
    let (_, end) = draw_with_scroll(&app, 24, 9);
    assert_eq!(
        app.scroll(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), end),
        end.max > 0
    );
    assert!(draw(&app, 24, 9).join("\n").contains("cpu0"));
}

#[test]
fn cpu_detail_distinguishes_system_power_and_keeps_a_core_visible() {
    let mut app = App::default();
    let mut sample = reading(Instant::now(), Some(25.0), vec![]);
    sample.history.set_cpus(vec![("cpu0".into(), Some(50.0))]);
    sample.cpu_sensors.system_mw = Some(14250);
    sample.cpu_sensors.thermal = Some("nominal");
    sample.cpu_sensors.battery = Some(super::cpu_sensors::Battery {
        percent: None,
        status: Some("charging"),
    });
    app.observe(sample);
    key(&mut app, KeyCode::Char('c'));
    let rows = draw(&app, 24, 9).join("\n");
    assert!(
        rows.contains("System 14.2W") && !rows.contains("CPU packages"),
        "{rows}"
    );
    assert!(!rows.contains("nominal") && rows.contains("Bat —  charging"));
    assert!(draw(&app, 24, 4).join("\n").contains("cpu0"));
}

#[test]
fn roomy_graphs_pair_system_and_io_histories_without_requiring_core_data() {
    let mut app = App::default();
    key(&mut app, KeyCode::Char('g'));
    for (count, width) in [(0, 74), (16, 110), (256, 146)] {
        let mut sample = reading(Instant::now(), Some(25.), vec![]);
        sample
            .history
            .set_cpus((0..count).map(|i| (format!("cpu{i}"), Some(50.))).collect());
        app.observe(sample);
        let rows = draw(&app, width, 30);
        assert!(
            rows[1].starts_with("╭─CPU")
                && rows[1]
                    .chars()
                    .skip(width as usize / 2 + 1)
                    .collect::<String>()
                    .starts_with("╭─Disk")
        );
        let screen = rows.join("\n");
        for label in ["╭─RAM", "╭─Network", "Read", "Write", "RX", "TX"] {
            assert!(screen.contains(label), "{screen}");
        }
        assert!(!screen.contains("Logical CPUs"));
    }
}

#[test]
fn core_plots_have_equal_height_and_direct_shortcuts_return_to_overview() {
    let mut app = App::default();
    let mut sample = reading(Instant::now(), Some(20.), vec![]);
    sample
        .history
        .set_cpus((0..16).map(|i| (format!("cpu{i}"), Some(100.))).collect());
    app.observe(sample);
    key(&mut app, KeyCode::Char('c'));
    for (w, h) in [(80, 24), (110, 68), (110, 30), (140, 40)] {
        let screen = draw(&app, w, h);
        let positions: Vec<_> = screen
            .iter()
            .enumerate()
            .filter_map(|(i, line)| {
                line.trim_start_matches("│ ")
                    .starts_with("cpu")
                    .then_some(i)
            })
            .collect();
        assert!(!positions.is_empty());
        for core in 0..16 {
            assert!(
                screen
                    .iter()
                    .any(|row| row.contains(&format!("cpu{core} ")))
            );
        }
        assert!(positions.windows(3).all(|p| p[1] - p[0] == p[2] - p[1]));
    }
    key(&mut app, KeyCode::Char('q'));
    assert!(app.at_overview());
    for shortcut in ['g', 'v'] {
        key(&mut app, KeyCode::Char(shortcut));
        key(&mut app, KeyCode::Char('q'));
        assert!(app.at_overview());
    }
}

#[test]
fn cpu_details_scroll_to_the_last_busy_cpu_from_graphs() {
    for count in [64, 128, 256] {
        let mut app = App::default();
        let mut sample = reading(Instant::now(), Some(20.), vec![]);
        sample.history.set_cpus(
            (0..count)
                .map(|i| {
                    (
                        format!("cpu{i}"),
                        Some(if i + 1 == count { 100. } else { 0. }),
                    )
                })
                .collect(),
        );
        app.observe(sample);
        key(&mut app, KeyCode::Char('g'));
        key(&mut app, KeyCode::Char('c'));
        let (_, end) = draw_with_scroll(&app, 45, 37);
        assert!(app.scroll(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), end));
        assert!(
            draw(&app, 45, 37)
                .iter()
                .any(|row| row.starts_with(&format!("│ cpu{}", count - 1)))
        );
    }
}

#[test]
fn host_summary_and_cpu_page_work_without_changing_the_phone_overview() {
    let now = Instant::now();
    let sample = |seconds, cpus| {
        let mut reading = reading(now + Duration::from_secs(seconds), Some(25.0), vec![]);
        reading.host = super::host::Host {
            name: Some("build-host".into()),
            uptime: Some(Duration::from_secs(25 * 3600)),
            load: Some([0.4, 1.2, 3.0]),
        };
        reading.history.set_cpus(cpus);
        reading
    };
    let mut app = App::default();
    app.observe(sample(0, vec![]));
    let wide = draw(&app, 110, 30);
    assert!(wide[0].contains("build-host") && wide[0].contains("Up 1d 01h"));
    assert!(wide[0].contains("Load 0.40 1.20 3.00"));
    assert!(!draw(&app, 24, 9)[0].contains("build-host"));

    key(&mut app, KeyCode::Char('g'));
    let narrow = draw(&app, 24, 9);
    assert!(narrow[0].contains("build-host"));
    assert!(
        narrow
            .iter()
            .any(|line| line.contains("Load 0.40 1.20 3.00"))
    );
    assert!(narrow.iter().any(|line| line.starts_with("CPU")));
    assert!(narrow.iter().any(|line| line.starts_with("RAM")));

    key(&mut app, KeyCode::Char('c'));
    app.observe(sample(
        1,
        (0..16)
            .map(|n| (format!("cpu{n}"), Some(if n == 15 { 100.0 } else { 12.5 })))
            .collect(),
    ));
    let (narrow, end) = draw_with_scroll(&app, 24, 9);
    assert!(narrow.iter().any(|row| row.contains("Logical CPUs")));
    assert!(
        narrow
            .iter()
            .any(|row| row.starts_with("cpu0") && row.contains("12.5%"))
    );
    assert!(app.scroll(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), end));
    assert!(
        draw(&app, 24, 9)
            .iter()
            .any(|row| row.starts_with("cpu15") && row.contains("100.0%"))
    );
    assert_eq!(draw_with_scroll(&app, 110, 30).1.max, 0);
    key(&mut app, KeyCode::Esc);
    assert!(app.graphs());
}

#[test]
fn ram_heading_shows_current_usage_without_a_second_percentage() {
    let now = Instant::now();
    let mut sample = reading(now, Some(20.0), vec![]);
    let mut history = History::default();
    sample.data.system.memory_used_percent = 93.75;
    sample.data.system.memory_used_bytes = 15 << 30;
    history.push(
        now,
        &sample.data,
        &sample.memory,
        Activity::default(),
        super::gpu::Reading::Unavailable,
        vec![],
    );
    let mut current = reading(now + Duration::from_secs(1), Some(30.0), vec![]);
    history.append_sample(&mut current);
    let mut app = App::default();
    app.observe(current);
    let desktop = draw(&app, 140, 30);
    assert!(
        desktop
            .iter()
            .any(|row| row.contains("12.0 / 16.0 GiB") && !row.contains("Peak"))
    );
    assert!(!draw(&app, 45, 37).join("\n").contains("Peak 93.8%"));
}

#[test]
fn desktop_cpu_strip_fits_individual_cores_or_groups_them_without_hiding_peaks() {
    use super::gpu::{Gpu, Memory, Reading as GpuReading};

    let at = Instant::now();
    let sample = |cpu, loads: Vec<Option<f32>>| {
        let mut sample = reading(at, cpu, vec![process(5, "worker", 32.0)]);
        sample.history.set_cpus(
            loads
                .into_iter()
                .enumerate()
                .map(|(i, load)| (format!("cpu{i}"), load))
                .collect(),
        );
        *sample.history.graphics_mut() = GpuReading::Devices(vec![Gpu {
            id: Some("gpu0".into()),
            name: "Graphics".into(),
            busy: Some(20),
            memory: Memory::Shared { used: None },
            clients: vec![],
            sensors: Default::default(),
            engines: vec![],
        }]);
        let mut app = App::default();
        let mut timeline = Timeline::default();
        timeline.observe(&mut app, sample);
        app
    };
    let mut loads = vec![Some(50.0); 16];
    loads[..4].copy_from_slice(&[None, Some(0.0), Some(12.5), Some(100.0)]);
    let each = sample(Some(75.0), loads);
    let strip = |app: &App, width| {
        draw(app, width, 30)
            .into_iter()
            .find(|row| row.contains("Core"))
            .unwrap()
    };
    let desktop = strip(&each, 96);
    assert!(desktop.contains("Pk 75.0%"));
    assert!(desktop.contains("Cores —·▁█▄▄▄▄▄▄▄▄▄▄▄▄"));
    assert!(!desktop.contains("Max "));
    let roomy = strip(&each, 140);
    assert!(roomy.contains("Cores —·▁█▄▄▄▄▄▄▄▄▄▄▄▄"));
    assert!(roomy.contains("Max 100%"));
    assert!(strip(&sample(None, vec![None; 16]), 140).contains("Max    —"));
    assert!(strip(&sample(Some(0.0), vec![Some(0.0); 16]), 140).contains("Max   0%"));
    let plain = sample(Some(75.0), vec![]);
    assert_eq!(draw(&each, 45, 37), draw(&plain, 45, 37));
    assert_eq!(draw(&each, 24, 9), draw(&plain, 24, 9));

    let warmup = strip(&sample(None, vec![None; 16]), 96);
    assert!(warmup.contains("Cores ————————————————"));
    let core_column = |row: &str| row.split_once("Cores").unwrap().0.chars().count();
    assert_eq!(core_column(&desktop), core_column(&warmup));

    let mut loads = vec![None; 32];
    loads[0] = Some(0.0);
    loads[31] = Some(95.0);
    let grouped = strip(&sample(Some(100.0), loads), 96);
    assert!(grouped.contains("Core max ·———————————█"), "{}", grouped);
}

#[test]
fn vram_label_shares_the_gpu_color_without_tinting_the_value() {
    use ratatui::style::{Color, Modifier};

    use super::gpu::{Gpu, Memory, Reading as GpuReading};

    let mut app = App::default();
    let mut timeline = Timeline::default();
    let mut sample = reading(Instant::now(), Some(0.0), vec![]);
    *sample.history.graphics_mut() = GpuReading::Devices(vec![Gpu {
        id: Some("gpu".into()),
        name: "Adapter".into(),
        busy: Some(0),
        memory: Memory::Dedicated {
            used: 22 << 30,
            total: 24 << 30,
        },
        clients: vec![],
        sensors: Default::default(),
        engines: vec![],
    }]);
    timeline.observe(&mut app, sample);
    let mut terminal = Terminal::new(TestBackend::new(45, 37)).unwrap();
    for color in [true, false] {
        terminal
            .draw(|frame| {
                view::render(frame, &app, color);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row_starting_with = |a, b| {
            (0..37)
                .find(|&y| buffer[(0, y)].symbol() == a && buffer[(1, y)].symbol() == b)
                .unwrap()
        };
        let gpu = row_starting_with("G", "P");
        let vram = row_starting_with("V", "R");
        let accent = buffer[(0, gpu)].fg;
        assert_eq!(accent != Color::Reset, color);
        assert!((0..4).all(|x| buffer[(x, vram)].fg == accent));
        let value = &buffer[(5, vram)];
        assert_eq!(value.symbol(), "2");
        assert_eq!(value.fg, Color::Reset);
        assert!(!value.modifier.contains(Modifier::DIM));
        let name = &buffer[(22, vram)];
        assert_eq!(name.symbol(), "A");
        assert_eq!(name.fg, Color::Reset);
        assert!(name.modifier.contains(Modifier::DIM));
    }
}

#[test]
fn gpu_sparkline_keeps_its_columns_when_usage_changes() {
    use super::gpu::{Gpu, Memory, Reading as GpuReading};

    let mut app = App::default();
    let mut timeline = Timeline::default();
    let now = Instant::now();
    let mut first_column = None;
    // Fill the minute so the first measured column marks the plot boundary.
    let samples = std::iter::repeat_n(Some(9), 59).chain([Some(9), Some(25), Some(100), None]);
    for (tick, busy) in samples.enumerate() {
        let mut sample = reading(now + Duration::from_secs(tick as u64), None, vec![]);
        *sample.history.graphics_mut() = GpuReading::Devices(vec![Gpu {
            id: Some("apple".into()),
            name: "Apple M3 Max".into(),
            busy,
            memory: Memory::Shared {
                used: Some(1 << 30),
            },
            clients: vec![],
            sensors: super::gpu::Sensors {
                power_mw: Some(231),
                ..Default::default()
            },
            engines: vec![],
        }]);
        timeline.observe(&mut app, sample);
        if tick < 59 {
            continue;
        }
        // Leave enough columns for one history bin per second.
        let screen = draw(&app, 48, 12);
        let meter_row = screen
            .iter()
            .position(|row| row.starts_with("GPU"))
            .unwrap();
        let row = &screen[meter_row];
        assert!(!row.contains("VRAM"));
        let memory = &screen[meter_row + 1];
        assert!(memory.starts_with("Shared RAM 1.0G  0.23W") && memory.contains("Apple M3 Max"));
        let first = row.chars().position(braille);
        assert!(first.is_some() && row.contains(braille), "{row}");
        assert_eq!(*first_column.get_or_insert(first), first);
        let plot = row;
        if busy.is_some() {
            assert!(plot.ends_with(braille), "{plot}");
        } else {
            // The preceding 100% sample still fills the left half of the
            // last cell. The missing newest sample leaves its right half blank.
            assert!(row.contains('—') && plot.ends_with('⡇'), "{row}");
        }
    }
    let desktop = draw(&app, 110, 30);
    assert!(desktop.iter().any(|row| row.contains("GPU  —       0.23W")));
    assert!(
        desktop
            .iter()
            .any(|row| row.contains("Shared RAM 1.0G  Apple M3 Max"))
    );
    key(&mut app, KeyCode::Char('v'));
    let detail = draw(&app, 45, 37);
    assert!(detail[2].contains("Power 0.23W  Shared RAM 1.0G"));
    assert!(detail[3].starts_with("╭─GPU usage"));
}

#[test]
fn stacked_histories_put_the_same_samples_in_the_same_columns() {
    use super::gpu::{Gpu, Memory, Reading as GpuReading};

    let mut app = App::default();
    let mut timeline = Timeline::default();
    let start = Instant::now();
    for second in 0..=25 {
        let mut sample = reading(start + Duration::from_secs(second), Some(50.0), vec![]);
        *sample.history.graphics_mut() = GpuReading::Devices(
            (1..=10)
                .map(|index| Gpu {
                    id: Some(index.to_string()),
                    name: "Adapter".into(),
                    busy: Some(if index == 10 { 80 } else { 0 }),
                    memory: Memory::Shared { used: None },
                    clients: vec![],
                    sensors: Default::default(),
                    engines: vec![],
                })
                .collect(),
        );
        timeline.observe(&mut app, sample);
    }
    for (width, height, full_width) in [
        (24, 9, false),
        (24, 12, false),
        (32, 16, true),
        (45, 37, true),
        (80, 14, true),
    ] {
        let rows = draw(&app, width, height);
        let index = |label| rows.iter().position(|row| row.starts_with(label)).unwrap();
        let (cpu, ram, gpu) = (index("CPU"), index("RAM"), index("GPU 10"));
        let columns = |rows: &[String]| {
            let mut measured = vec![false; usize::from(width)];
            for row in rows {
                for (column, cell) in row.chars().enumerate() {
                    measured[column] |= braille(cell);
                }
            }
            measured
        };
        let plot_height = gpu - cpu;
        assert!(ram >= gpu + plot_height);
        let gpu_columns = columns(&rows[gpu..gpu + plot_height]);
        assert_eq!(gpu_columns.last(), Some(&true));
        for heading in [cpu, ram, gpu] {
            if full_width {
                assert!(!rows[heading].contains(braille));
                let baseline = &rows[heading + plot_height - 1];
                assert!(
                    baseline.starts_with(' ') && baseline.ends_with(braille),
                    "{baseline}"
                );
            } else {
                assert_eq!(plot_height, 1);
                assert!(rows[heading].ends_with(braille));
            }
        }
        assert_eq!(
            columns(&rows[cpu..gpu]),
            gpu_columns,
            "{width}×{height}: {rows:?}"
        );
        assert_eq!(
            columns(&rows[ram..ram + plot_height]),
            gpu_columns,
            "{width}×{height}: {rows:?}"
        );
    }
}

#[test]
fn gpu_history_joins_only_the_same_adapter_and_keeps_missing_samples() {
    use super::gpu::{Counter, Engine, Gpu, Memory, Reading as GpuReading};

    let mut app = App::default();
    let mut timeline = Timeline::default();
    let now = Instant::now();
    let gpu = |id: Option<&str>, busy, encoder: Option<u8>| Gpu {
        id: id.map(str::to_owned),
        name: "Same model".into(),
        busy: Some(busy),
        memory: Memory::Dedicated { used: 1, total: 4 },
        clients: vec![],
        sensors: Default::default(),
        engines: encoder
            .into_iter()
            .map(|busy| Engine {
                name: "Encoder",
                busy,
            })
            .collect(),
    };
    for (tick, devices) in [
        vec![gpu(Some("a"), 10, Some(0)), gpu(Some("b"), 90, None)],
        vec![gpu(Some("b"), 20, None), gpu(Some("a"), 70, Some(40))],
        vec![gpu(None, 100, Some(100)), gpu(Some("b"), 50, None)],
    ]
    .into_iter()
    .enumerate()
    {
        let mut sample = reading(now + Duration::from_secs(tick as u64), None, vec![]);
        *sample.history.graphics_mut() = GpuReading::Devices(devices);
        timeline.observe(&mut app, sample);
    }
    let recent = |id, counter| app.peaks(Metric::Gpu(id, counter), 60)[57..].to_vec();
    assert_eq!(recent("a", Counter::Busy), [Some(10.0), Some(70.0), None]);
    assert_eq!(
        recent("b", Counter::Busy),
        [Some(90.0), Some(20.0), Some(50.0)]
    );
    assert_eq!(recent("a", Counter::Vram), [Some(25.0), Some(25.0), None]);
    assert_eq!(
        recent("a", Counter::Engine("Encoder")),
        [Some(0.0), Some(40.0), None]
    );
}

#[test]
fn memory_traces_share_the_timeline_and_preserve_gaps() {
    let mut app = App::default();
    let mut history = History::default();
    let start = Instant::now();
    for (i, total) in [4, 0, 8]
        .into_iter()
        .chain(std::iter::repeat_n(64, 60))
        .enumerate()
    {
        let at = start + Duration::from_secs(i as u64);
        let mut sample = reading(at, Some(25.), vec![]);
        sample.memory.cached = (i != 1).then_some(4 << 30);
        sample.memory.swap = Some(Swap {
            used: if total == 0 { 0 } else { 2 << 30 },
            total: total << 30,
        });
        history.push(
            at,
            &sample.data,
            &sample.memory,
            Activity::default(),
            super::gpu::Reading::Unavailable,
            vec![],
        );
        sample.history = history.clone();
        app.observe(sample);
        if i == 2 {
            assert_eq!(
                &app.peaks(Metric::Swap, 60)[57..],
                &[Some(50.), None, Some(25.)]
            );
            assert_eq!(
                &app.peaks(Metric::Cache, 60)[57..],
                &[Some(25.), None, Some(25.)]
            );
        }
    }
    for (w, h) in [(45, 37), (140, 40), (24, 9), (45, 37)] {
        let rows = draw(&app, w, h);
        for label in ["Swap", "Cache"] {
            assert_eq!(
                rows.iter()
                    .any(|line| line.contains(label) && line.chars().any(braille)),
                h > 9,
                "{rows:?}"
            );
        }
    }
    // Track bounds must match even with a side-by-side CPU plot and readout.
    for expanded in [false, true] {
        if expanded {
            key(&mut app, KeyCode::Char('g'));
        }
        for width in [45, 96, 140] {
            let rows = draw(&app, width, 40);
            let bounds = |line: &str| {
                let through_plot = line.trim_end_matches(|c| !braille(c));
                let start = through_plot.trim_end_matches(braille).chars().count();
                (start, through_plot.chars().count())
            };
            let cache = rows
                .iter()
                .position(|row| row.contains("Cache") && (expanded || row.contains(braille)))
                .unwrap();
            let swap = rows[..cache]
                .iter()
                .rposition(|row| row.contains("Swap"))
                .unwrap();
            let ram = rows[..swap]
                .iter()
                .rfind(|row| row.contains(braille))
                .unwrap();
            let (swap, cache) = if expanded {
                assert!(rows[swap].contains(" / ") && rows[cache].contains("4.0G"));
                (
                    cache - 1,
                    rows.iter().rposition(|row| row.contains(braille)).unwrap(),
                )
            } else {
                (swap, cache)
            };
            assert_eq!(
                bounds(ram),
                bounds(&rows[cache]),
                "{width} expanded={expanded}"
            );
            assert_eq!(bounds(ram), bounds(&rows[swap]));
        }
    }
}

#[test]
fn swap_activity_only_uses_spare_memory_line_space() {
    let mut app = App::default();
    for (incoming, expected) in [(None, "—"), (Some(0.), "0B/s"), (Some(2048.), "2.0K/s")] {
        let mut sample = reading(Instant::now(), Some(25.), vec![]);
        sample.memory.cached = Some(1 << 30);
        sample.memory.swap_rates = Rates {
            incoming,
            outgoing: Some(1048576.),
        };
        app.observe(sample);
        let screen = draw(&app, 78, 37).join("\n");
        assert!(
            screen.contains(&format!("In {expected} Out 1.0M/s")),
            "{screen}"
        );
        assert!(!draw(&app, 32, 37).join("\n").contains(" Out "));
    }
    let mut idle = reading(Instant::now(), Some(25.), vec![]);
    idle.memory.cached = Some(1 << 30);
    idle.memory.swap_rates = Rates {
        incoming: Some(0.),
        outgoing: Some(0.),
    };
    app.observe(idle);
    assert!(!draw(&app, 78, 37).join("\n").contains(" Out "));
}

#[test]
fn memory_footer_keeps_cache_when_values_gain_digits() {
    let mut app = App::default();
    for n in [9, 10, 99, 100, 1023] {
        let mut sample = reading(Instant::now(), Some(25.), vec![]);
        sample.memory.available = Some(n << 20);
        sample.memory.cached = Some(89 << 30);
        sample.memory.pressure_avg10 = Some(3.2);
        sample.memory.swap = Some(Swap {
            used: 99 << 20,
            total: 1 << 30,
        });
        app.observe(sample);
        let screen = draw(&app, 32, 37).join("\n");
        assert!(screen.contains("Cache 89.0G Swap 99.0M"), "{screen}");
        assert!(!screen.contains("PSI10"));
        assert!(draw(&app, 55, 37).join("\n").contains("PSI10 3.2%"));
    }
}

#[test]
fn overview_spends_spare_rows_on_memory_and_the_system_volume() {
    let mut app = App::default();
    let workers = (1..=32).map(|pid| process(pid, "worker", 20.0)).collect();
    let mut sample = reading(Instant::now(), Some(25.0), workers);
    sample.memory.available = Some(4 << 30);
    sample.memory.cached = Some(2 << 30);
    sample.memory.swap = Some(Swap {
        total: 4 << 30,
        used: 256 << 20,
    });
    sample.filesystems = Filesystems::Ready(
        ["/tmp/image", "/"]
            .into_iter()
            .map(|mount| Filesystem {
                mount: mount.into(),
                space: Some(Space {
                    total: 16 << 30,
                    used: 12 << 30,
                    available: 4 << 30,
                    used_percent: Some(if mount == "/" { 75 } else { 99 }),
                }),
            })
            .collect(),
    );
    app.observe(sample);
    // Tall phones have room for context without shrinking the plots.
    for (width, height) in [(45, 37), (110, 30), (140, 40)] {
        let rows = draw(&app, width, height);
        let screen = rows.join("\n");
        assert!(screen.contains("Swap 256M"), "{screen}");
        assert!(screen.contains("12.0G used  4.0G free  75%"), "{screen}");
        assert!(!screen.contains("/tmp/image"));
        if width == 45 {
            let disk = rows.iter().position(|row| row.starts_with("Disk")).unwrap();
            assert!(rows[disk + 1].starts_with('/') && rows[disk + 2].starts_with("Net"));
            let memory = rows.iter().find(|row| row.contains("Swap")).unwrap();
            assert!(memory.contains("4.0G") && memory.contains("2.0G"));
        }
    }
    for height in [9, 16, 22] {
        let small = draw(&app, 45, height).join("\n");
        assert!(!small.contains("Swap") && !small.contains("4.0G free"));
        assert!(small.contains("worker"));
    }

    // With two three-row charts, two I/O rows and two table headings,
    // the first extra line fits at 25 rows and the second at 26.
    for height in [24, 25, 26] {
        let rows = draw(&app, 45, height);
        let screen = rows.join("\n");
        assert_eq!(screen.contains("Swap"), height >= 25, "{screen}");
        assert_eq!(screen.contains("4.0G free"), height >= 26, "{screen}");
        assert_eq!(screen.matches("worker").count(), 12);
    }
}

#[test]
fn amd_control_is_labeled_and_chiplets_stay_off_core_rows() {
    let mut app = App::default();
    let mut sample = reading(Instant::now(), Some(25.), vec![]);
    sample.history.set_cpus(vec![("cpu0".into(), Some(25.))]);
    sample.cpu_sensors.tctl_c = Some(78);
    sample.cpu_sensors.ccds = vec![("CCD1".into(), 63), ("CCD2".into(), 59)];
    app.observe(sample);
    for width in [45, 140] {
        let rows = draw(&app, width, 37);
        assert!(rows[1].contains("Tctl 78°C"), "{rows:?}");
    }
    key(&mut app, KeyCode::Char('c'));
    for width in [24, 45, 140] {
        let rows = draw(&app, width, 37);
        let screen = rows.join("\n");
        for field in ["Tctl 78°C", "CCD1 63°C", "CCD2 59°C"] {
            assert!(screen.contains(field), "{screen}");
        }
        assert!(
            !rows
                .iter()
                .find(|r| r.contains("cpu0"))
                .unwrap()
                .contains("°C")
        );
    }
    app.reading.as_mut().unwrap().cpu_sensors.temp_c = Some(61);
    let page = draw(&app, 45, 37).join("\n");
    assert!(page.contains("Temp 61°C") && !page.contains("Tctl"));
}

#[test]
fn graphs_and_details_use_the_same_temperature() {
    use super::gpu::{Gpu, Memory, Reading as GpuReading, Sensors};

    let mut app = App::default();
    let mut sample = reading(Instant::now(), Some(25.), vec![]);
    sample.history.set_cpus(vec![("cpu0".into(), Some(25.))]);
    sample.cpu_sensors.cpu_mw = Some(12_400);
    sample.cpu_sensors.temp_c = Some(71);
    *sample.history.graphics_mut() = GpuReading::Devices(vec![Gpu {
        id: Some("apple".into()),
        name: "Apple M3 Max".into(),
        busy: Some(40),
        memory: Memory::Shared { used: None },
        sensors: Sensors {
            power_mw: Some(4_200),
            temp_c: Some(54),
            ..Default::default()
        },
        engines: vec![],
        clients: vec![],
    }]);
    Timeline::default().observe(&mut app, sample);
    for width in [45, 140] {
        let screen = draw(&app, width, 37);
        let cpu = screen
            .iter()
            .find(|row| row.contains("CPU  25.0%"))
            .unwrap();
        let gpu = screen.iter().find(|row| row.contains("GPU  40%")).unwrap();
        assert!(cpu.contains("[c]") && gpu.contains("[v]"), "{screen:?}");
        let position = |line: &str, value: &str| line[..line.find(value).unwrap()].chars().count();
        assert_eq!(position(cpu, "71°C"), position(gpu, "54°C"));
        assert_eq!(position(cpu, "12.4W"), position(gpu, "4.2W"));
    }
    key(&mut app, KeyCode::Char('g'));
    let graphs = draw(&app, 110, 50).join("\n");
    assert!(
        graphs.contains("71°C") && graphs.contains("54°C"),
        "{graphs}"
    );
    for (key_char, temp) in [('v', 54), ('c', 71)] {
        key(&mut app, KeyCode::Char(key_char));
        for width in [24, 45] {
            let page = draw(&app, width, 37).join("\n");
            assert!(page.contains(&format!("Temp {temp}°C")), "{page}");
        }
    }
}

#[test]
fn gpu_sensors_wrap_without_replacing_charts_or_inventing_missing_values() {
    use super::gpu::{Gpu, Memory, Reading as GpuReading, Sensors};
    let mut app = App::default();
    let mut timeline = Timeline::default();
    let mut sample = reading(Instant::now(), Some(25.0), vec![]);
    *sample.history.graphics_mut() = GpuReading::Devices(vec![Gpu {
        id: Some("gpu".into()),
        name: "Adapter".into(),
        busy: Some(87),
        memory: Memory::DedicatedUnknown,
        engines: vec![super::gpu::Engine {
            name: "Encoder",
            busy: 12,
        }],
        clients: vec![super::gpu::Client {
            pid: 123,
            name: "job".into(),
            bytes: None,
            sm: Some(0),
        }],
        sensors: Sensors {
            power_mw: Some(157_500),
            limit_mw: Some(300_000),
            temp_c: Some(72),
            fan0_percent: Some(0),
            graphics_mhz: Some(2130),
            memory_mhz: None,
        },
    }]);
    sample.history.set_cpus(vec![("cpu0".into(), Some(25.))]);
    timeline.observe(&mut app, sample);
    key(&mut app, KeyCode::Char('g'));
    let dashboard = draw(&app, 110, 50).join("\n");
    assert!(dashboard.contains("GPU usage 87%  72°C  157.5W  2130MHz"));
    assert!(!dashboard.contains("Encoder") && !dashboard.contains("job"));
    key(&mut app, KeyCode::Char('v'));
    for width in [24, 45, 110] {
        let page = draw(&app, width, 37).join("\n");
        for value in [
            "GPU usage 87%",
            "Power 157.5W",
            "Limit 300.0W",
            "Temp 72°C",
            "Fan 0%",
            "Core 2130MHz",
            "123   0%      — job",
        ] {
            assert!(page.contains(value), "{page}");
        }
        assert!(!page.contains("Mem "));
        let row = |label: &str| page.lines().position(|line| line.contains(label)).unwrap();
        let usage = row("GPU usage");
        let engine = row("Encoder");
        let clients = row("PID");
        assert!(row("Temp") <= row("Power"));
        assert!(row("Power") < usage && usage < engine && engine < clients);
        assert!(engine - usage > clients - engine, "{page}");
    }
}

#[test]
fn gpu_page_distinguishes_vram_shared_memory_and_missing_usage_on_phone() {
    use super::gpu::{Engine, Gpu, Memory, Reading as GpuReading};

    let mut app = App::default();
    let mut timeline = Timeline::default();
    let now = Instant::now();
    let procs = || (1..=20).map(|pid| process(pid, "worker", 20.0)).collect();
    let mut sample = reading(now, Some(25.0), procs());
    sample.host.name = Some("gpu-host".into());
    *sample.history.graphics_mut() = GpuReading::Devices(vec![
        Gpu {
            id: Some("nvidia".into()),
            name: "NVIDIA GeForce RTX 4090".into(),
            busy: Some(0),
            memory: Memory::Dedicated {
                used: 22 << 30,
                total: 24 << 30,
            },
            clients: vec![],
            sensors: Default::default(),
            engines: vec![],
        },
        Gpu {
            id: Some("apple".into()),
            name: "Apple M3 Max".into(),
            busy: None,
            memory: Memory::Shared { used: None },
            clients: vec![],
            sensors: Default::default(),
            engines: vec![],
        },
    ]);
    timeline.observe(&mut app, sample);
    // At 44 usable rows, weighted I/O gets seven rows each instead of the minimum six.
    let panel_starts = |app: &App| {
        draw(app, 120, 46)
            .iter()
            .enumerate()
            .filter_map(|(i, line)| line.starts_with('╭').then_some(i))
            .collect::<Vec<_>>()
    };
    assert_eq!(panel_starts(&app), [1, 11, 21, 31, 38]);
    let narrow_overview = draw(&app, 24, 9);
    assert!(
        narrow_overview
            .iter()
            .any(|line| line.starts_with("GPU 1 0%") && line.ends_with(braille))
    );
    assert_eq!(
        narrow_overview
            .iter()
            .filter(|row| row.contains("worker"))
            .count(),
        2
    );
    for (width, height) in [(24, 12), (32, 16), (45, 37), (80, 16)] {
        let overview = draw(&app, width, height);
        let gpu = overview
            .iter()
            .position(|row| row.starts_with("GPU 1"))
            .unwrap();
        let memory = overview
            .iter()
            .position(|row| row.starts_with("VRAM 22.0 / 24.0 GiB"))
            .unwrap();
        assert!(memory > gpu);
        assert!(overview.last().unwrap().contains("? keys"));
        for label in ["Disk", "Net", "worker"] {
            assert!(
                overview.iter().any(|row| row.contains(label)),
                "{overview:?}"
            );
        }
    }
    let portrait = draw(&app, 45, 37);
    for (width, height) in [(45, 50), (45, 16), (96, 14), (96, 9), (45, 37)] {
        let rows = draw(&app, width, height);
        let index = |name: &str| rows.iter().position(|row| row.starts_with(name)).unwrap();
        assert!(index("CPU") < index("GPU") && index("GPU") < index("RAM"));
        assert!(rows.iter().any(|row| row.contains("worker")));
        if width >= 96 {
            assert!(rows[1].contains("╭─Processes"));
        }
        if height == 50 {
            assert!(index("RAM") < index("╭─Disk") && index("╭─Disk") < index("╭─Network"));
        }
    }
    assert_eq!(draw(&app, 45, 37), portrait);
    assert!(portrait[0].contains("gpu-host"));
    assert!(
        portrait.iter().any(|row| row.starts_with("CPU")),
        "{portrait:?}"
    );
    assert!(
        portrait.iter().any(|row| row.starts_with("RAM")),
        "{portrait:?}"
    );
    assert!(
        !portrait.iter().any(|row| row.contains("100%  ")),
        "{portrait:?}"
    );
    for prefix in ["GPU 1  0%", "Disk", "Net"] {
        assert!(
            portrait.iter().any(|row| row.starts_with(prefix)),
            "{portrait:?}"
        );
    }
    assert!(
        portrait
            .iter()
            .any(|row| row.starts_with("VRAM") && row.ends_with("NVIDIA GeForce RTX 4090")),
        "{portrait:?}"
    );
    assert_eq!(
        portrait.iter().filter(|row| row.contains("worker")).count(),
        20
    );
    for (width, height) in [(96, 21), (110, 30), (144, 40), (240, 55)] {
        let desktop = draw(&app, width, height);
        assert!(desktop[1].starts_with("╭─CPU") && desktop[1].contains("╭─Processes"));
        let panel = |tag: &str| desktop.iter().position(|row| row.starts_with(tag)).unwrap();
        let gpu = panel("╭─GPU 1  0%");
        let ram = panel("╭─RAM");
        assert!(gpu < ram);
        assert!(
            desktop
                .iter()
                .any(|row| row.contains("VRAM 22.0 / 24.0 GiB"))
        );
        if height >= 30 {
            assert_eq!(
                desktop.iter().filter(|row| row.contains("worker")).count(),
                20
            );
        }
        if height >= 40 {
            let divider = |row: &str| row.chars().position(|c| c == '╮').unwrap();
            for index in [gpu, ram, panel("╭─Disk"), panel("╭─Net")] {
                assert_eq!(divider(&desktop[index]), divider(&desktop[1]));
            }
        }
    }
    key(&mut app, KeyCode::Char('g'));
    key(&mut app, KeyCode::Char('v'));
    let narrow = draw(&app, 24, 9).join("\n");
    assert!(narrow.contains("RTX 4090") && narrow.contains("GPU usage 0%"));
    assert!(narrow.contains("VRAM 22.0 / 24.0 GiB"), "{narrow}");
    assert!(narrow.contains("GPU usage —") && narrow.contains("Shared system memory"));
    for width in [24, 110] {
        let rows = draw(&app, width, 40);
        let apple = rows
            .iter()
            .position(|row| row.contains("Apple M3 Max"))
            .unwrap();
        assert!(rows[apple + 1].starts_with("Shared system memory"));
        assert!(rows[apple + 2].starts_with("╭─GPU usage —"), "{rows:?}");
    }
    let mut sample = reading(now + Duration::from_secs(1), Some(25.0), procs());
    let graphics = GpuReading::Devices(vec![Gpu {
        id: Some("nvidia".into()),
        name: "NVIDIA GeForce RTX 4090".into(),
        busy: Some(60),
        memory: Memory::Dedicated {
            used: 22 << 30,
            total: 24 << 30,
        },
        clients: vec![],
        sensors: Default::default(),
        engines: vec![
            Engine {
                name: "Encoder",
                busy: 0,
            },
            Engine {
                name: "Decoder",
                busy: 73,
            },
        ],
    }]);
    sample.memory.swap = Some(Swap {
        used: 1 << 30,
        total: 4 << 30,
    });
    sample.memory.cached = Some(4 << 30);
    sample.history = History::default();
    sample.history.push(
        sample.at,
        &sample.data,
        &sample.memory,
        Activity::default(),
        graphics,
        (0..16).map(|i| (format!("cpu{i}"), Some(50.0))).collect(),
    );
    timeline.observe(&mut app, sample);
    let detail = draw(&app, 45, 12);
    for label in [
        "GPU usage 60%",
        "VRAM 22.0 / 24.0 GiB",
        "Encoder 0%",
        "Decoder 73%",
    ] {
        assert!(
            detail
                .iter()
                .any(|row| row.starts_with(label) && row.contains(braille)),
            "{detail:?}"
        );
    }
    let (_, end) = draw_with_scroll(&app, 24, 4);
    assert!(end.max > 0);
    assert!(app.scroll(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), end));
    assert!(
        draw(&app, 24, 4)
            .iter()
            .any(|row| row.contains("Decoder 73%"))
    );
    // Give the primary pair full charts while keeping both engines
    // inline, including when only one gets a rounding row.
    let intermediate = draw(&app, 45, 22);
    for label in ["╭─GPU usage", "╭─VRAM"] {
        assert!(intermediate.iter().any(|line| line.starts_with(label)));
    }
    for label in ["Encoder", "Decoder"] {
        assert!(
            intermediate
                .iter()
                .any(|line| line.starts_with(label) && line.ends_with(braille))
        );
    }
    let zoom = draw(&app, 110, 68);
    assert!(zoom[65].contains(braille) && zoom[66].starts_with('╰'));
    key(&mut app, KeyCode::Esc);
    assert!(app.graphs());
    let phone = draw(&app, 45, 37);
    let swap = phone
        .iter()
        .position(|row| row.contains("Swap 1.0 / 4.0 GiB"))
        .unwrap();
    let cache = phone
        .iter()
        .position(|row| row.contains("Cache 4.0G"))
        .unwrap();
    assert!(
        swap < cache && phone[swap].starts_with("│ Swap") && phone[cache].starts_with("│ Cache")
    );
    assert!(phone[cache + 1..].iter().any(|row| row.starts_with("╰─")));
    assert!(!phone.iter().any(|row| row.contains("Logical CPUs")));
    for (width, height) in [(110, 68), (140, 40)] {
        let rows = draw(&app, width, height);
        let column = |x| {
            rows.iter()
                .map(|row| {
                    row.chars()
                        .skip(x)
                        .take(width as usize / 2 - 1)
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let left = column(0);
        let right = column(width as usize / 2 + 1);
        assert!(right.contains("╭─Disk") && right.contains("╭─Network"));
        assert!(!left.contains("Logical CPUs") && !left.contains("cpu15"));
        assert!(!left.contains("Decoder") && !left.contains("Encoder"));
        let mut rest = left.as_str();
        for label in [
            "╭─CPU",
            "╭─GPU",
            "RTX 4090",
            "GPU usage 60%",
            "VRAM 22.0 / 24.0 GiB",
            "╭─RAM",
            "Swap",
            "Cache",
        ] {
            rest = rest
                .split_once(label)
                .unwrap_or_else(|| panic!("{label}: {left}"))
                .1;
        }
    }
    assert_eq!(draw(&app, 45, 37), phone);
    key(&mut app, KeyCode::Esc);
    assert_eq!(focused_pid(&app), 1);
    timeline.observe(
        &mut app,
        reading(now + Duration::from_secs(2), Some(25.0), procs()),
    );
    let gap = draw(&app, 110, 30).join("\n");
    assert!(
        gap.contains("GPU  —") && gap.contains("GPU unavailable"),
        "{gap}"
    );
    assert!(!gap.contains("VRAM"));
    timeline.observe(
        &mut app,
        reading(now + Duration::from_secs(7), Some(25.0), procs()),
    );
    // After GPU expiry, RAM reserves two trace rows; the other 42 split 3:3:2:2.
    assert_eq!(panel_starts(&app), [1, 14, 28, 36]);
    let without = draw(&app, 24, 9);
    assert_eq!(
        without.iter().filter(|row| row.contains("worker")).count(),
        3
    );
    assert!(!without.iter().any(|row| row.starts_with("GPU")));
}

#[test]
fn q_backs_out_one_level_and_remains_text_during_search() {
    let mut app = App::default();
    for c in ['g', 'c', '?'] {
        key(&mut app, KeyCode::Char(c));
    }
    key(&mut app, KeyCode::Char('q'));
    assert!(app.cpu_offset().is_some());
    key(&mut app, KeyCode::Char('q'));
    assert!(app.graphs() && !app.at_overview());
    key(&mut app, KeyCode::Char('q'));
    assert!(app.at_overview());
    key(&mut app, KeyCode::Char('/'));
    key(&mut app, KeyCode::Char('q'));
    assert_eq!(app.filter, "q");
}

#[test]
fn expanded_charts_fill_from_baseline_and_show_current_and_peak_readings() {
    let mut app = App::default();
    let mut timeline = Timeline::default();
    let start = Instant::now();
    for (seconds, cpu) in [Some(100.0), None, Some(0.0)].into_iter().enumerate() {
        timeline.observe(
            &mut app,
            reading(start + Duration::from_secs(seconds as u64), cpu, vec![]),
        );
    }
    key(&mut app, KeyCode::Char('g'));
    let portrait = draw(&app, 45, 37);
    assert_eq!(
        portrait
            .iter()
            .filter(|line| line.starts_with("╭─") && line.ends_with("─╮"))
            .count(),
        2
    );
    assert_eq!(
        portrait
            .iter()
            .filter(|line| line.starts_with('╰') && line.ends_with('╯'))
            .count(),
        2
    );
    assert!(!draw(&app, 24, 9).join("\n").contains('╭'));
    let tall = draw(&app, 110, 68);
    assert!(tall[1].starts_with("╭─CPU  0.0%") && tall[1].contains("Peak 100.0%"));
    assert!(
        tall.iter()
            .any(|row| row.starts_with("╭─RAM  75.0%  12.0 / 16.0 GiB"))
    );
    assert!(
        tall.iter()
            .filter(|row| row.starts_with("│   0%"))
            .all(|row| row.chars().nth(51).is_some_and(braille))
    );

    let wide = draw(&app, 82, 30);
    assert!(wide[1].contains("CPU  0.0%") && wide[1].contains("╭─Disk"));
    assert!(
        wide.iter()
            .any(|row| row.starts_with("╭─RAM  75.0%  12.0 / 16.0 GiB"))
    );
    assert_eq!(wide[1].matches("60s → now").count(), 1);

    // Two adjacent cells: a full right half, then a missing left half
    // and a measured zero on the final dot. No interpolation bridges them.
    let columns = |row: usize| wide[row].chars().skip(36).take(2).collect::<String>();
    assert!(
        wide[2].starts_with("│ 100%  ") && columns(2) == "⢸ ",
        "{wide:?}"
    );
    let middle = wide
        .iter()
        .position(|row| row.starts_with("│  50%  "))
        .unwrap();
    assert_eq!(columns(middle), "⢸ ", "{wide:?}");
    assert!(wide[middle].chars().skip(6).take(30).all(|c| c == ' '));
    let bottom = wide
        .iter()
        .position(|row| row.starts_with("│   0%  "))
        .unwrap();
    assert!(
        wide[bottom + 1..]
            .iter()
            .any(|row| row.starts_with("│   0%  "))
    );
    assert_eq!(columns(bottom), "⢸⢀", "{wide:?}");
}

#[test]
fn swap_is_readable_with_both_charts_at_the_phone_floor() {
    let mut app = App::default();
    let now = Instant::now();
    let mut sample = reading(now, Some(22.0), vec![]);
    sample.memory.swap = Some(Swap {
        used: 256 << 20,
        total: 4 << 30,
    });
    app.observe(sample);
    assert!(!draw(&app, 24, 9).join("\n").contains("Swap"));
    key(&mut app, KeyCode::Char('g'));
    let expanded = draw(&app, 24, 9).join("\n");
    assert!(expanded.contains("Swap 256.0 MiB / 4.0 GiB"), "{expanded}");
    assert!(expanded.contains("CPU") && expanded.contains("RAM"));
    let mut sample = reading(now + Duration::from_secs(1), None, vec![]);
    sample.memory.swap = Some(Swap { total: 0, used: 0 });
    app.observe(sample);
    assert!(
        draw(&app, 24, 9)
            .join("\n")
            .contains("Swap: none allocated")
    );
    let mut sample = reading(now + Duration::from_secs(2), None, vec![]);
    sample.memory.swap = None;
    app.observe(sample);
    assert!(draw(&app, 24, 9).join("\n").contains("Swap unavailable"));
}

#[test]
fn single_row_sparkline_packs_two_readings_and_distinguishes_zero_from_missing() {
    let mut app = App::default();
    let mut timeline = Timeline::default();
    let start = Instant::now();
    timeline.observe(&mut app, reading(start, None, vec![]));
    let graph = |app: &App| draw(app, 24, 9)[1].chars().skip(12).collect::<String>();
    assert_eq!(graph(&app), " ".repeat(12));
    timeline.observe(
        &mut app,
        reading(start + Duration::from_secs(1), Some(0.0), vec![]),
    );
    assert!(graph(&app).ends_with('⢀'));
    timeline.observe(
        &mut app,
        reading(start + Duration::from_secs(4), Some(100.0), vec![]),
    );
    assert!(graph(&app).ends_with('⣸'));
}

#[test]
fn widening_keeps_the_filter_and_process_details() {
    let mut app = App::default();
    app.observe(reading(
        Instant::now(),
        Some(25.0),
        vec![process(14, "postgres", 4.0), process(20, "node", 8.0)],
    ));
    key(&mut app, KeyCode::Char('/'));
    for c in "POST".chars() {
        key(&mut app, KeyCode::Char(c));
    }
    key(&mut app, KeyCode::Enter);
    assert!(
        draw(&app, 32, 16)
            .iter()
            .any(|line| line.contains("Processes 1/2"))
    );
    key(&mut app, KeyCode::Enter);
    let portrait = draw(&app, 32, 16).join("\n");
    assert!(portrait.contains("Process 14") && !portrait.contains("CPU  25"));
    let wide = draw(&app, 110, 30);
    assert!(wide[1].starts_with("╭─CPU  25.0%"));
    assert!(
        wide.iter()
            .any(|row| row.contains("RAM  75.0%") && row.contains("12.0 / 16.0 GiB"))
    );
    assert!(wide.iter().any(|row| row.contains("Peak 25.0%")));
    let detail = wide
        .iter()
        .position(|line| line.contains("Process 14"))
        .unwrap();
    let table = wide
        .iter()
        .position(|line| line.contains("Processes 1/2"))
        .unwrap();
    assert!(detail < table && table < wide.len() / 2);
    assert!(wide.iter().any(|line| line.contains("USER")));
    key(&mut app, KeyCode::Esc);
    let overview = draw(&app, 110, 30).join("\n");
    assert!(overview.contains("/POST") && overview.contains("USER"));
    assert_eq!(focused_pid(&app), 14);
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.visible.len(), 2);
}

#[test]
fn activity_uses_same_history_in_overview_and_phone_focus() {
    let mut app = App::default();
    let mut timeline = Timeline::default();
    let start = Instant::now();
    for second in 0..3 {
        let mut sample = reading(
            start + Duration::from_secs(second),
            Some(50.0),
            vec![process(42, "worker", 8.0)],
        );
        let device = |key, name: &str, incoming, outgoing| Device {
            diagnostics: Default::default(),
            key: DeviceKey(key),
            name: name.into(),
            rates: Rates { incoming, outgoing },
        };
        *sample.history.activity_mut() = Activity {
            disk: Some(Observation::new(
                vec![Device {
                    diagnostics: super::activity::Diagnostics {
                        per_sec: [Some(12.), Some(0.)],
                        latency_ms: [Some(0.2), None],
                        busy_pct: Some(5.),
                        ..Default::default()
                    },
                    ..device(1, "disk0", Some(1_048_576.0), Some(0.0))
                }],
                false,
            )),
            network: Some(Observation::new(
                vec![
                    device(1, "en0", Some(1_048_576.0), Some(0.0)),
                    device(2, "en1", Some(0.0), Some(0.0)),
                    device(3, "en2", Some(0.0), Some(0.0)),
                ],
                false,
            )),
        };
        timeline.observe(&mut app, sample);
    }
    assert_eq!(
        app.peaks(
            Metric::Incoming(ActivitySeries::Total(Resource::Network)),
            60
        )[59],
        Some(1_048_576.0)
    );
    let desktop = draw(&app, 110, 30);
    assert_eq!(desktop.join("\n").matches("60s → now").count(), 1);
    for title in ["╭─Disk", "╭─Network"] {
        assert!(
            desktop
                .iter()
                .any(|row| row.starts_with(title) && !row.contains("Scale"))
        );
    }
    assert!(
        desktop
            .iter()
            .any(|row| row.starts_with("│ Read 1.0 MiB/s"))
    );
    assert!(desktop.iter().any(|row| row.starts_with("│ RX 1.0 MiB/s")));
    for (incoming, outgoing) in [("Read", "Write"), ("RX", "TX")] {
        let line = |tag: &str| {
            desktop
                .iter()
                .position(|row| row.starts_with(&format!("│ {tag} ")))
                .unwrap()
        };
        assert!(line(outgoing) >= line(incoming) + 2);
        assert!(!desktop[line(incoming)].contains("Peak"));
        assert!(!desktop[line(outgoing)].contains("Peak"));
    }
    for width in 28..=36 {
        let screen = draw(&app, width, 16).join("\n");
        assert!(screen.contains("[d]") && screen.contains("[n]"), "{screen}");
    }
    let mobile = draw(&app, 32, 16);
    assert!(
        mobile
            .iter()
            .any(|row| row.starts_with("Disk ") && row.contains("1.0"))
    );
    assert!(
        mobile
            .iter()
            .any(|row| row.starts_with("Net ") && row.contains("1.0"))
    );
    assert!(mobile.iter().any(|row| row.contains("worker")));

    key(&mut app, KeyCode::Char('n'));
    let wide = draw(&app, 110, 30);
    assert!(wide[2].starts_with("│ RX ") && wide[2].contains("TX "));
    assert!(wide[28].contains("en2"));
    let focus = draw(&app, 24, 9).join("\n");
    assert!(
        focus.starts_with("Network · 60s")
            && focus.contains("en0")
            && focus.contains("en2")
            && focus.contains("↑↓ pick"),
        "{focus}"
    );
    key(&mut app, KeyCode::End);
    let scrolled = draw(&app, 24, 9).join("\n");
    assert!(
        scrolled.starts_with("en2 · 60s") && scrolled.contains("›en2") && scrolled.contains("All"),
        "{scrolled}"
    );
    key(&mut app, KeyCode::Char('d'));
    let disk = draw(&app, 24, 9).join("\n");
    assert!(disk.contains("disk0") && disk.contains("›All"));
    key(&mut app, KeyCode::Down);
    assert!(draw(&app, 24, 9)[0].starts_with("disk0"));
    let page = draw(&app, 24, 16).join("\n");
    assert!(
        page.contains("IOPS          12       0\nTime ms     0.20       —")
            && page.contains("Busy"),
        "{page}"
    );
    key(&mut app, KeyCode::Esc);
    assert!(draw(&app, 24, 9).join("\n").contains("PID 42  1/1"));
}

#[test]
fn filesystem_capacity_restores_disk_selection_and_keeps_the_mount_on_resize() {
    let mut app = App::default();
    let mut timeline = Timeline::default();
    let now = Instant::now();
    let sample = |seconds, filesystems| {
        let mut sample = reading(now + Duration::from_secs(seconds), None, vec![]);
        sample.history.activity_mut().disk = Some(Observation::new(
            vec![Device {
                diagnostics: Default::default(),
                key: DeviceKey(1),
                name: "disk0".into(),
                rates: Rates::default(),
            }],
            false,
        ));
        sample.filesystems = filesystems;
        sample
    };
    let filesystems = |mounts: [&str; 2]| {
        Filesystems::Ready(
            mounts
                .into_iter()
                .map(|mount| Filesystem {
                    mount: mount.into(),
                    space: Some(Space {
                        total: 24 << 30,
                        used: 20 << 30,
                        available: 2 << 30,
                        used_percent: Some(91),
                    }),
                })
                .collect(),
        )
    };
    timeline.observe(&mut app, sample(0, Filesystems::Unavailable));
    key(&mut app, KeyCode::Char('d'));
    key(&mut app, KeyCode::Down);
    assert!(draw(&app, 24, 9).join("\n").contains("›disk0"));
    key(&mut app, KeyCode::Char('f'));
    assert!(
        draw(&app, 24, 9)
            .join("\n")
            .contains("Capacity unavailable")
    );
    timeline.observe(
        &mut app,
        sample(1, filesystems(["/", "/System/Volumes/Data"])),
    );
    let wide = draw(&app, 90, 24).join("\n");
    for label in ["SIZE", "USED", "24.0 GiB", "20.0 GiB", "2.0 GiB", "91%"] {
        assert!(wide.contains(label), "{wide}");
    }
    let (_, max) = draw_with_scroll(&app, 24, 9);
    assert!(app.scroll(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), max));
    for (width, height, size) in [(24, 4, "2.0G"), (24, 9, "2.0G"), (110, 30, "2.0 GiB")] {
        let rows = draw(&app, width, height).join("\n");
        assert!(
            rows.contains("/System/Volumes/Data") && rows.contains(size) && rows.contains("91%"),
            "{rows}"
        );
    }
    timeline.observe(
        &mut app,
        sample(2, filesystems(["/System/Volumes/Data", "/"])),
    );
    assert!(draw(&app, 24, 9)[1].starts_with("/System/Volumes/Data"));
    timeline.observe(
        &mut app,
        sample(3, filesystems(["/Volumes/long-backup-volume-2026", "/"])),
    );
    let heading = &draw(&app, 24, 4)[0];
    assert!(
        heading.starts_with("/Volumes/") && heading.ends_with("2026 1/2"),
        "{heading}"
    );
    key(&mut app, KeyCode::Esc);
    let disk = draw(&app, 110, 30).join("\n");
    for label in ["›disk0", "Filesystems", "FREE", "USED%", "2.0 GiB", "91%"] {
        assert!(disk.contains(label), "{disk}");
    }
    assert!(!disk.contains("›/"));
    let phone = draw(&app, 24, 9).join("\n");
    assert!(phone.contains("›disk0") && !phone.contains("USED%"));
    key(&mut app, KeyCode::Esc);
    assert!(draw(&app, 24, 9).join("\n").contains("Processes"));
}

#[test]
fn long_hostnames_never_hide_freshness_or_the_portrait_history_span() {
    let mut app = App::default();
    let mut sample = reading(Instant::now(), None, vec![]);
    sample.host.name = Some("long-hostname-".repeat(10));
    app.observe(sample);
    app.stale = true;
    for width in [40, 45, 95, 96, 120] {
        let header = &draw(&app, width, 37)[0];
        assert!(header.ends_with("data delayed"), "{header}");
        if width < 96 {
            assert!(header.contains("60s"), "{header}");
        }
    }
    app.reading.as_mut().unwrap().host.name = None;
    key(&mut app, KeyCode::Char('g'));
    let header = &draw(&app, 24, 9)[0];
    assert!(
        header.contains("graphs") && header.ends_with("data delayed"),
        "{header}"
    );
}

#[test]
fn narrow_activity_view_keeps_port_suffixes_and_the_selected_name() {
    let mut app = App::default();
    let mut timeline = Timeline::default();
    let mut sample = reading(Instant::now(), None, vec![]);
    sample.history.activity_mut().network = Some(Observation::new(
        ["enp3s0f0", "enp3s0f1.42"]
            .into_iter()
            .enumerate()
            .map(|(index, name)| Device {
                diagnostics: Default::default(),
                key: DeviceKey(index as u64),
                name: name.into(),
                rates: Rates {
                    incoming: Some(1_048_576.0),
                    outgoing: Some(0.0),
                },
            })
            .collect(),
        false,
    ));
    timeline.observe(&mut app, sample);
    key(&mut app, KeyCode::Char('n'));
    key(&mut app, KeyCode::Down);
    let first = draw(&app, 24, 9);
    assert!(first[0].contains("enp3s0f0") && first[0].contains("live · 1s"));
    app.stale = true;
    let header = &draw(&app, 24, 9)[0];
    assert!(
        header.contains("en…f0 · 60s") && header.ends_with("data delayed"),
        "{header}"
    );
    app.stale = false;
    assert!(first.iter().any(|row| row.starts_with("›enp…0f0")));
    assert!(first.iter().any(|row| row.starts_with(" enp….42")));
    key(&mut app, KeyCode::Down);
    assert!(draw(&app, 24, 9)[0].contains("enp3….42 · 60s"));
    assert!(draw(&app, 110, 30)[0].contains("enp3s0f1.42"));
    key(&mut app, KeyCode::Char('h'));
    let header = &draw(&app, 24, 9)[0];
    assert!(header.contains("enp3….42 · 15s"), "{header}");
}

#[test]
fn selected_device_survives_reranking_and_does_not_follow_a_reused_name() {
    let mut app = App::default();
    let mut timeline = Timeline::default();
    let now = Instant::now();
    let device = |id, name: &str, bytes| Device {
        diagnostics: super::activity::Diagnostics {
            interface: super::activity::Interface {
                mtu: Some(1500),
                ..Default::default()
            },
            ..Default::default()
        },
        key: DeviceKey(id),
        name: name.into(),
        rates: Rates {
            incoming: Some(bytes),
            outgoing: Some(0.0),
        },
    };
    let sample = |seconds, devices| {
        let mut sample = reading(now + Duration::from_secs(seconds), None, vec![]);
        sample.history.activity_mut().network = Some(Observation::new(devices, false));
        sample
    };
    timeline.observe(
        &mut app,
        sample(
            0,
            vec![device(1, "en0", 1_048_576.0), device(2, "en1", 200.0)],
        ),
    );
    key(&mut app, KeyCode::Char('n'));
    key(&mut app, KeyCode::Down);
    timeline.observe(
        &mut app,
        sample(
            1,
            vec![device(2, "en1", 2_097_152.0), device(1, "en0", 750.0)],
        ),
    );
    let series = app.activity_series().unwrap();
    let peak = app.peaks(Metric::Incoming(series), 60);
    assert_eq!(&peak[58..], &[Some(1_048_576.0), Some(750.0)]);
    let after_rank = draw(&app, 32, 16).join("\n");
    assert!(after_rank.contains("›en0") && after_rank.contains("60s → now"));
    assert!(after_rank.contains("RX 750 B/s") && after_rank.contains("Peak 1.0M/s"));
    for (w, h) in [(24, 18), (45, 37), (100, 20)] {
        let page = draw(&app, w, h).join("\n");
        assert!(
            !page.contains("Pkts/s")
                && !page.contains("Drops")
                && page
                    .lines()
                    .any(|row| row.starts_with("MTU") && row.trim_end().ends_with("1500"))
                && page.contains("›en0"),
            "{page}"
        );
    }

    timeline.observe(
        &mut app,
        sample(
            2,
            vec![device(2, "en1", 2_097_152.0), device(3, "en0", 1500.0)],
        ),
    );
    let detached = draw(&app, 24, 9).join("\n");
    assert!(detached.starts_with("en0 · 60s") && detached.contains("Not seen"));
    assert!(!detached.contains("›en0"));
    assert!(!detached.contains("MTU"));
    assert!(app.activity_rates(series).incoming.is_none());
    key(&mut app, KeyCode::Char('a'));
    assert!(draw(&app, 24, 9).join("\n").contains("›All"));
    key(&mut app, KeyCode::End);
    let replacement = app.peaks(Metric::Incoming(app.activity_series().unwrap()), 60);
    assert_eq!(&replacement[57..], &[None, None, Some(1500.0)]);
}

#[test]
fn desktop_keeps_process_rows_beside_the_entire_monitoring_column() {
    let mut app = App::default();
    let procs = (1..=40).map(|pid| process(pid, "worker", 10.0)).collect();
    app.observe(reading(Instant::now(), Some(80.0), procs));
    let desktop = draw(&app, 110, 30);
    assert!(desktop[1].starts_with("╭─CPU") && desktop[1].contains("60s → now"));
    let rows = desktop.iter().filter(|row| row.contains("worker")).count();
    assert!(rows >= 18, "only {rows} process rows");
    assert!(desktop[1].contains("╭─Processes"));
    for panel in ["╭─RAM", "╭─Disk", "╭─Network"] {
        assert!(
            desktop
                .iter()
                .any(|row| row.starts_with(panel) && row.contains("worker"))
        );
    }
    for (width, height) in [(110, 14), (64, 24), (95, 21), (96, 21)] {
        let layout = draw(&app, width, height);
        for content in ["CPU", "RAM", "Disk", "Net", "worker"] {
            assert!(
                layout.iter().any(|line| line.contains(content)),
                "{width}×{height}: {content}"
            );
        }
    }
}

#[test]
fn wide_tables_keep_metrics_together_and_distinguish_long_helper_names() {
    let mut app = App::default();
    app.observe(reading(
        Instant::now(),
        Some(50.0),
        vec![
            process(1, "Browser Helper (Background Renderer)", 30.0),
            process(2, "Browser Helper (Background Network)", 10.0),
            ProcessInfo {
                birth_id: None,
                ..process(3, "unverified", 50.0)
            },
        ],
    ));
    let phone = draw(&app, 45, 37);
    assert!(
        phone
            .iter()
            .any(|row| row.contains("PID NAME") && row.contains("60s") && row.ends_with("RAM"))
    );
    // Check the narrowest desktop and both sides of optional column cutoffs.
    for width in 96..=164 {
        let rows = draw(&app, width, 32);
        assert!(
            rows.iter()
                .any(|row| row.contains("unverified") && row.contains("—   50.0    3.0M"))
        );
        assert!(rows.iter().any(|row| row.contains("PID NAME")
            && row.contains("60s   CPU%     RAM")
            && !row.contains("PPID")));
        assert!(
            rows.iter().any(|row| row.contains("    ⢀   30.0")),
            "{width}"
        );
        for (metric, role) in [("30.0    1.0M", "Renderer)"), ("10.0    2.0M", "Network)")] {
            assert!(
                rows.iter().any(|row| row.contains("Browser")
                    && row.contains(metric)
                    && row.contains(role)),
                "{width}: {role}"
            );
        }
    }
}

#[test]
fn desktop_contrast_separates_live_values_from_labels_and_outlines() {
    use ratatui::style::{Color, Modifier};

    let mut app = App::default();
    app.observe(reading(Instant::now(), Some(100.0), vec![]));
    app.stale = true;
    let render = |color| {
        let mut terminal = Terminal::new(TestBackend::new(140, 40)).unwrap();
        terminal
            .draw(|frame| {
                view::render(frame, &app, color);
            })
            .unwrap();
        terminal.backend().buffer().clone()
    };
    let rich = render(true);
    let plain = render(false);
    for (cell, mono) in rich.content().iter().zip(plain.content()) {
        assert_eq!(cell.symbol(), mono.symbol());
        assert_eq!(mono.fg, Color::Reset);
        assert_eq!(mono.bg, Color::Reset);
    }
    for buffer in [&rich, &plain] {
        let border = &buffer[(0, 1)];
        let label = &buffer[(2, 1)];
        let value = &buffer[(7, 1)];
        assert!(border.modifier.contains(Modifier::DIM));
        assert!(!label.modifier.contains(Modifier::DIM));
        assert_eq!(value.symbol(), "1");
        assert_eq!(value.fg, Color::Reset);
        assert!(value.modifier.contains(Modifier::BOLD));
        assert!(!value.modifier.contains(Modifier::DIM));
        let delayed = &buffer[(139, 0)];
        assert_eq!(delayed.symbol(), "d");
        assert!(delayed.modifier.contains(Modifier::BOLD));
    }
    assert_eq!(rich[(0, 1)].fg, Color::Reset);
    assert_ne!(rich[(139, 0)].fg, Color::Reset);

    // The newest full-height reading reaches the label color at its peak.
    let x = (0..rich.area.width)
        .rev()
        .find(|&x| rich[(x, 2)].symbol().chars().any(braille))
        .unwrap();
    assert_eq!(rich[(x, 2)].fg, rich[(2, 1)].fg);
    assert!(rich[(x, 5)].symbol().chars().any(braille));
    assert_ne!(rich[(x, 5)].fg, Color::Reset);
}

#[test]
fn process_styles_mark_the_sort_and_selection_without_relying_on_color() {
    use ratatui::buffer::Cell;
    use ratatui::style::{Color, Modifier};

    fn find<'a>(row: &'a [Cell], ascii: &str) -> Option<&'a Cell> {
        row.windows(ascii.len())
            .find(|cells| {
                cells
                    .iter()
                    .zip(ascii.bytes())
                    .all(|(cell, byte)| cell.symbol().as_bytes() == [byte])
            })
            .map(|cells| &cells[0])
    }

    fn row<'a>(buffer: &'a ratatui::buffer::Buffer, text: &str) -> &'a [Cell] {
        buffer
            .content()
            .chunks_exact(usize::from(buffer.area.width))
            .find(|cells| find(cells, text).is_some())
            .unwrap()
    }
    let bold = |cells: &[Cell], value: &str| {
        find(cells, value)
            .unwrap()
            .modifier
            .contains(Modifier::BOLD)
    };
    let mut app = App::default();
    let mut worker = process(123456, "busy-worker", 128.0);
    worker.rss_bytes = Some(1 << 20);
    app.observe(reading(
        Instant::now(),
        Some(50.0),
        vec![worker, process(2, "chosen 犬", 0.0)],
    ));
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char('F'));
    let mut terminal = Terminal::new(TestBackend::new(110, 30)).unwrap();
    for color in [true, false] {
        // Inspect before the backend skips the trailing cell of 犬.
        let mut painted = None;
        terminal
            .draw(|frame| {
                view::render(frame, &app, color);
                painted = Some(frame.buffer_mut().clone());
            })
            .unwrap();
        let buffer = &painted.unwrap();
        let labels = row(buffer, "CPU%");
        let cpu = find(labels, "CPU%").unwrap();
        assert!(bold(labels, "CPU%"));
        assert!(!bold(labels, "RAM"));
        let cpu_title = &buffer[(2, 1)];
        assert!(!cpu_title.modifier.contains(Modifier::DIM));
        assert_eq!(cpu_title.fg != Color::Reset, color);
        assert_eq!(cpu.fg, cpu_title.fg);
        let busy = row(buffer, "busy-worker");
        assert!(bold(busy, "128.0"));
        assert!(!bold(busy, "1.0M"));
        let busy_cpu = find(busy, "128.0").unwrap().fg;
        let busy_ram = find(busy, "1.0M").unwrap().fg;
        assert_eq!(busy_cpu != Color::Reset, color);
        let name = find(busy, "busy-worker").unwrap();
        assert_eq!(busy_ram != name.fg, color);
        assert_eq!(busy_ram != busy_cpu, color);
        let trace = busy
            .iter()
            .position(|cell| cell.symbol().contains(braille))
            .unwrap();
        assert_eq!(busy[trace - 1].symbol(), " ");
        assert_eq!(busy[trace].fg, busy_cpu);
        let chosen = row(buffer, "chosen");
        let marker = chosen.iter().position(|cell| cell.symbol() == "›").unwrap();
        let gap = marker
            + chosen[marker..]
                .iter()
                .position(|cell| cell.symbol() == "│")
                .unwrap()
            - 1;
        assert!(!chosen[gap].modifier.contains(Modifier::REVERSED));

        assert!(chosen[marker..gap].iter().all(|cell| {
            cell.modifier.contains(Modifier::REVERSED)
                && cell.fg == Color::Reset
                && cell.bg == Color::Reset
        }));
    }

    key(&mut app, KeyCode::Char('s'));
    terminal
        .draw(|frame| {
            view::render(frame, &app, true);
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    let ram = find(row(buffer, "CPU%"), "RAM").unwrap();
    assert!(ram.modifier.contains(Modifier::BOLD));
    assert_eq!(ram.fg, find(row(buffer, "RAM  75"), "RAM").unwrap().fg);
    assert_ne!(ram.fg, Color::Reset);
    let busy = row(buffer, "busy-worker");
    assert!(bold(busy, "1.0M"));
    assert_eq!(find(busy, "1.0M").unwrap().fg, ram.fg);
    assert!(!bold(busy, "128.0"));

    let mut phone = Terminal::new(TestBackend::new(45, 37)).unwrap();
    phone
        .draw(|frame| {
            view::render(frame, &app, true);
        })
        .unwrap();
    let busy = row(phone.backend().buffer(), "busy-worker");
    assert_eq!(find(busy, "128.0").unwrap().fg, Color::Reset);
    assert!(!bold(busy, "1.0M"));

    key(&mut app, KeyCode::Char('s'));
    terminal
        .draw(|frame| {
            view::render(frame, &app, true);
        })
        .unwrap();
    let busy = row(terminal.backend().buffer(), "busy-worker");
    assert!(bold(busy, "123456"));
    assert!(
        !find(busy, "123456")
            .unwrap()
            .modifier
            .contains(Modifier::DIM)
    );
}

#[test]
fn process_names_cannot_inject_controls_or_push_numeric_cells_out() {
    let mut app = App::default();
    app.observe(reading(
        Instant::now(),
        Some(80.0),
        vec![process(25, "犬犬犬\u{1b}[31m", 182.3)],
    ));
    let screen = draw(&app, 32, 16);
    let row = screen.iter().find(|line| line.starts_with('›')).unwrap();
    assert_eq!(row.matches('犬').count(), 3, "{row}");
    assert!(
        !row.contains('\u{1b}') && row.contains("182.3") && row.ends_with("25.0M"),
        "{row}"
    );
}
