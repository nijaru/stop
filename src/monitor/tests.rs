use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};
use stop::collector::{Collection, TargetObservation};
use stop::model::{CollectionMetadata, ProcessInfo, SCHEMA_VERSION, SortKey, SystemMetrics};

use super::state::{App, Detail, Metric, Reading};
use super::view;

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
    Reading {
        at,
        data: Collection {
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
        },
    }
}

fn key(app: &mut App, code: KeyCode) {
    assert!(app.key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn focused_pid(app: &App) -> u32 {
    app.reading.as_ref().unwrap().data.processes[app.visible[app.cursor()]].pid
}

#[test]
fn ranking_follows_cpu_until_the_user_moves_then_keeps_identity_through_reorder() {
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
        now + Duration::from_secs(2),
        None,
        vec![process(1, "a", 6.0), process(2, "b", 4.0)],
    ));
    assert_eq!(focused_pid(&app), 1);
    key(&mut app, KeyCode::Char('s'));
    assert_eq!(app.sort, SortKey::Mem);
    assert_eq!(app.cursor(), 1);
    assert_eq!(focused_pid(&app), 1);
}

#[test]
fn process_details_never_rebind_to_a_reused_pid() {
    let mut app = App::default();
    let now = Instant::now();
    app.observe(reading(now, None, vec![process(1, "first", 10.0)]));
    key(&mut app, KeyCode::Enter);
    assert!(matches!(app.detail(), Some(Detail::Live(p)) if p.name == "first"));
    let mut replacement = process(1, "replacement", 80.0);
    replacement.birth_id = Some("1:2".into());
    app.observe(reading(
        now + Duration::from_secs(1),
        None,
        vec![replacement],
    ));
    assert!(matches!(app.detail(), Some(Detail::Gone(1))));
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Enter);
    assert!(matches!(app.detail(), Some(Detail::Live(p)) if p.name == "replacement"));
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
    assert!(matches!(app.detail(), Some(Detail::Frozen(p)) if p.name == "first"));
}

#[test]
fn history_coalesces_peaks_without_turning_a_missing_reading_into_zero() {
    let mut app = App::default();
    let now = Instant::now();
    for (ms, cpu) in [
        (0, Some(30.0)),
        (1010, Some(70.0)),
        (1995, Some(45.0)),
        (4000, Some(0.0)),
    ] {
        app.observe(reading(now + Duration::from_millis(ms), cpu, vec![]));
    }
    let full = app.peaks(Metric::Cpu, 60);
    assert_eq!(
        &full[55..],
        &[Some(30.0), Some(70.0), Some(45.0), None, Some(0.0)]
    );
    let compact = app.peaks(Metric::Cpu, 30);
    assert_eq!(&compact[27..], &[Some(30.0), Some(70.0), Some(0.0)]);
    app.observe(reading(now + Duration::from_secs(64), None, vec![]));
    assert_eq!(app.peaks(Metric::Cpu, 60), vec![None; 60]);
}

fn draw(app: &App, width: u16, height: u16) -> Vec<String> {
    let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
    term.draw(|frame| view::render(frame, app, false)).unwrap();
    term.backend()
        .buffer()
        .content()
        .chunks_exact(usize::from(width))
        .map(|row| row.iter().map(|cell| cell.symbol()).collect())
        .collect()
}

#[test]
fn both_graphs_and_process_rows_fit_on_a_phone_sized_terminal() {
    let mut app = App::default();
    let procs = (1..=12).map(|pid| process(pid, "worker", 10.0)).collect();
    app.observe(reading(Instant::now(), Some(80.0), procs));
    let screen = draw(&app, 32, 16);
    assert!(screen[1].contains("CPU  80.0%"), "{screen:?}");
    assert!(screen[1].contains("60s"), "{screen:?}");
    assert!(screen[2].ends_with(braille), "{screen:?}");
    assert!(screen[4].contains("RAM  12.0 / 16.0 GiB"), "{screen:?}");
    assert!(screen[5].ends_with(braille), "{screen:?}");
    assert!(
        screen[8].contains("RSS") && !screen[8].contains("USER"),
        "{screen:?}"
    );
    let rows = |screen: &[String]| screen.iter().filter(|line| line.contains("worker")).count();
    assert_eq!(rows(&screen), 5);
    assert_eq!(rows(&draw(&app, 30, 13)), 4);
    let compact = draw(&app, 24, 9);
    assert!(
        compact[1].contains("CPU") && compact[3].contains("RAM"),
        "{compact:?}"
    );
    assert!(
        compact[6].contains("NAME") && !compact[6].contains("PID"),
        "{compact:?}"
    );
    assert_eq!(rows(&compact), 1);
    assert!(draw(&app, 24, 8)[0].contains("Resize to 24 × 9"));
    key(&mut app, KeyCode::Char('/'));
    key(&mut app, KeyCode::Char('w'));
    let with_keyboard = draw(&app, 24, 6);
    assert!(with_keyboard[5].contains("/w▏") && with_keyboard[5].contains("apply"));
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::End);
    assert!(
        draw(&app, 32, 16)
            .iter()
            .any(|line| line.starts_with("›     12"))
    );
}

fn braille(c: char) -> bool {
    ('\u{2801}'..='\u{28ff}').contains(&c)
}

#[test]
fn desktop_charts_show_the_fixed_scale_without_drawing_across_a_gap() {
    let mut app = App::default();
    let start = Instant::now();
    for (seconds, cpu) in [Some(100.0), None, Some(0.0)].into_iter().enumerate() {
        app.observe(reading(
            start + Duration::from_secs(seconds as u64),
            cpu,
            vec![],
        ));
    }
    let wide = draw(&app, 110, 30);
    let cpu: Vec<String> = wide[..12]
        .iter()
        .map(|row| row.chars().take(54).collect())
        .collect();
    assert!(cpu[1].contains("60s → now"));
    assert!(
        cpu[2].starts_with("100% ┤") && cpu[2].contains(braille),
        "{cpu:?}"
    );
    assert!(
        cpu[7].starts_with(" 50% ┤") && cpu[7].contains('·'),
        "{cpu:?}"
    );
    assert!(
        cpu[11].starts_with("  0% ┤") && cpu[11].ends_with(braille),
        "{cpu:?}"
    );
    assert!(
        !cpu[3..11].iter().any(|row| row.contains(braille)),
        "{cpu:?}"
    );

    app.observe(reading(start + Duration::from_secs(3), Some(100.0), vec![]));
    let connected = draw(&app, 110, 30);
    assert!(connected[7].chars().take(54).any(braille));

    // With only one row a fresh zero is distinct from no reading.
    let mut minimal = App::default();
    minimal.observe(reading(start, None, vec![]));
    assert!(draw(&minimal, 24, 9)[2].trim().is_empty());
    minimal.observe(reading(start + Duration::from_secs(1), Some(0.0), vec![]));
    assert!(draw(&minimal, 24, 9)[2].ends_with('·'));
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
    assert!(wide[1].contains("CPU  25.0%") && wide[1].contains("RAM  12.0"));
    assert!(
        wide.iter()
            .any(|line| line.contains("Processes 1/2") && line.contains("Process 14"))
    );
    key(&mut app, KeyCode::Esc);
    let overview = draw(&app, 110, 30).join("\n");
    assert!(
        overview.contains("/POST")
            && overview.contains("USER")
            && overview.contains("PPID")
            && overview.contains("STATE")
    );
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.visible.len(), 2);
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
