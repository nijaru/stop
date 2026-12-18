use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::Paragraph;
use stop::model::format_bytes_parts;
use stop::output::{command_lines, safe};
use unicode_width::UnicodeWidthStr;

use super::super::state::{App, Command, Detail};
use super::graph::sparkline_values;
use super::{BOLD, MUTED, compact_bytes, cpu_value, fit, title, top};
use stop::model::ProcessInfo;

struct Summary<'a> {
    record: &'a ProcessInfo,
    status: Option<&'static str>,
    verified: bool,
}

impl<'a> From<Detail<'a>> for Summary<'a> {
    fn from(detail: Detail<'a>) -> Self {
        let (record, status) = match detail {
            Detail::Live(p) | Detail::Frozen(p) => (p, None),
            Detail::Exited(p) => (p, Some("Exited")),
            Detail::Unavailable(p) => (p, Some("Unavailable")),
        };
        Self {
            record,
            status,
            verified: !matches!(detail, Detail::Frozen(_)),
        }
    }
}

impl Summary<'_> {
    fn heading(&self, width: usize, with_name: bool) -> String {
        let pid = self.record.pid;
        let prefix = self.status.map_or(String::new(), |s| format!("{s} · "));
        if with_name {
            format!("{prefix}Process {pid} · {}", safe(&self.record.name))
        } else if self.status.is_some() || format!("Process {pid}").len() >= width {
            format!("{prefix}PID {pid}")
        } else {
            format!("Process {pid}")
        }
    }

    fn io(&self, app: &App) -> [String; 2] {
        app.process_rates(self.record)
            .map(|v| v.map_or("—".into(), |n| format!("{}/s", super::compact_rate(n))))
    }

    fn facts(&self, app: &App, bytes: impl Fn(Option<u64>) -> String) -> Vec<String> {
        let p = self.record;
        let user = safe(p.user.as_deref().or(p.uid.as_deref()).unwrap_or("—"));
        let state = self.status.map_or_else(|| safe(&p.state), String::from);
        let parent = p.ppid.map_or("—".into(), |p| p.to_string());
        let mut facts = vec![
            format!("User: {user}"),
            format!("State: {state}"),
            format!("Parent PID: {parent}"),
            format!("Virtual: {}", bytes(p.virtual_bytes)),
        ];
        if self.verified {
            facts.extend(process_facts(app, p.start_time));
        }
        facts
    }
}

pub(super) fn render(frame: &mut Frame, area: Rect, detail: Detail<'_>, app: &App) -> usize {
    let (heading, body) = top(area, 1);
    let info = Summary::from(detail);
    let record = info.record;
    let (summary, body) = top(body, if body.height >= 4 { 2 } else { 1 });
    let width = usize::from(body.width);
    let bytes = |value: Option<u64>| {
        value.map_or("—".into(), |n| {
            let (amount, unit) = format_bytes_parts(n);
            format!("{amount} {unit}")
        })
    };
    let cpu = cpu_value(record.cpu_percent);
    let cpu = if cpu == "—" { cpu } else { format!("{cpu}%") };
    let metrics = format!("CPU {cpu} · RAM {}", bytes(record.rss_bytes));
    let metrics = if metrics.width() <= width {
        metrics
    } else {
        let rss = record.rss_bytes.map_or("—".into(), compact_bytes);
        format!("CPU {cpu} RAM {rss}")
    };
    frame.render_widget(
        Paragraph::new(vec![
            Line::styled(fit(&safe(&record.name), width), BOLD),
            Line::raw(fit(&metrics, width)),
        ]),
        summary,
    );
    let mut lines = Vec::new();
    let mut io = None;
    if info.verified && cfg!(any(target_os = "linux", target_os = "macos")) {
        let [read, write] = info.io(app);
        let full = format!("Read {read} · Write {write}");
        io = Some(Line::raw(if full.width() <= width {
            full
        } else {
            format!("R {read}  W {write}")
        }));
    }
    // Reserve the command heading and at least one argument line.
    if body.height >= 3 {
        lines.extend(io.take());
    }
    if !info.verified {
        lines.push(Line::styled("Identity unverified", MUTED));
    }
    // Verified processes carry recent CPU/RAM history; unverified ones have
    // no identity to correlate readings with, so they get no sparklines.
    // At keyboard height the command stays visible instead.
    if body.height >= 10 && info.verified {
        for cpu in [true, false] {
            lines.push(Line::raw(process_sparkline(app, width, cpu)));
        }
        lines.push(Line::default());
    }
    if body.height > 1 {
        lines.push(Line::styled("Command", BOLD));
    }
    append_command(&mut lines, app, &record.name, width);
    lines.push(Line::default());
    lines.extend(io);
    for fact in info.facts(app, bytes) {
        lines.push(Line::raw(fit(&fact, width)));
    }
    lines.push(Line::styled("CPU: one core = 100%", MUTED));

    let height = usize::from(body.height);
    let end = lines.len().saturating_sub(height);
    let offset = app.detail_offset.min(end);
    let suffix = if end > 0 {
        format!("{}–{}/{}", offset + 1, offset + height, lines.len())
    } else {
        String::new()
    };
    let label = info.heading(width.saturating_sub(suffix.width()), false);
    let suffix = if label.len() + suffix.width() >= width {
        format!("{}/{}", offset + height, lines.len())
    } else {
        suffix
    };
    title(frame, heading, &label, &suffix, BOLD);
    frame.render_widget(
        Paragraph::new(
            lines
                .into_iter()
                .skip(offset)
                .take(height)
                .collect::<Vec<_>>(),
        ),
        body,
    );
    end
}

fn pack(lines: &mut Vec<Line<'static>>, row: &mut String, width: usize, value: String) {
    if !row.is_empty() {
        if row.width() + 3 + value.width() > width {
            lines.push(Line::raw(std::mem::take(row)));
        } else {
            row.push_str(" · ");
        }
    }
    row.push_str(&super::clip(&value, width).0);
}

fn display_args<'a>(args: &'a [String], name: &str) -> &'a [String] {
    // Rewriting the process title can leave argc unchanged. Empty slots
    // alone aren't evidence of a rewrite when argv[0] names the executable.
    match args {
        [title, rest @ ..]
            if !title.is_empty()
                && title.rsplit('/').next() != Some(name)
                && rest.iter().all(String::is_empty) =>
        {
            &args[..1]
        }
        _ => args,
    }
}

fn append_command(lines: &mut Vec<Line<'static>>, app: &App, name: &str, width: usize) {
    match app.command() {
        Command::Loading => lines.push(Line::styled("Reading arguments…", MUTED)),
        Command::Unavailable => lines.push(Line::styled("Arguments unavailable", MUTED)),
        Command::Ready(args) => lines.extend(
            command_lines(display_args(args, name), width)
                .lines()
                .map(|line| Line::raw(line.to_owned())),
        ),
    }
}

fn process_facts(app: &App, start: Option<u64>) -> [String; 2] {
    let runtime = app
        .runtime(start)
        .map(|secs| format!("{}h {:02}m {:02}s", secs / 3600, secs / 60 % 60, secs % 60));

    let threads = app.threads().map_or_else(|| "—".into(), |n| n.to_string());
    [
        format!("Runtime: {}", runtime.as_deref().unwrap_or("—")),
        format!("Threads: {threads}"),
    ]
}

pub(super) fn panel(frame: &mut Frame, cap: Rect, detail: Detail<'_>, app: &App) -> (usize, u16) {
    let info = Summary::from(detail);
    let record = info.record;
    let width = usize::from(cap.width - 4);
    let mut lines = Vec::new();
    let mut row = String::new();
    let mut field = |value: String| {
        pack(&mut lines, &mut row, width, value);
    };
    let bytes = |value: Option<u64>| value.map_or("—".into(), compact_bytes);
    field(format!(
        "CPU {}",
        record
            .cpu_percent
            .map_or("—".into(), |v| format!("{v:.1}%"))
    ));
    field(format!("RAM {}", bytes(record.rss_bytes)));
    if info.verified {
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            let [read, write] = info.io(app);
            field(format!("Read {read}"));
            field(format!("Write {write}"));
        }
        lines.push(Line::raw(row));
        let graph = |cpu| process_sparkline(app, (width - 2) / 2, cpu);
        lines.push(Line::raw(format!("{}  {}", graph(true), graph(false))));
    } else {
        field("Identity unverified".into());
        lines.push(Line::raw(row));
    }
    lines.push(Line::styled("Command", BOLD));
    append_command(&mut lines, app, &record.name, width);
    let facts = info.facts(app, bytes);
    let mut row = String::new();
    for value in facts {
        pack(&mut lines, &mut row, width, value);
    }
    lines.push(Line::raw(row));
    lines.push(Line::styled("CPU: one core = 100%", MUTED));
    let height = lines.len().min(usize::from(cap.height - 2));
    let used = height as u16 + 2;
    let area = super::desktop_panel(frame, top(cap, used).0);
    let (heading, body) = top(area, 1);
    let end = lines.len() - height;
    let offset = app.detail_offset.min(end);
    let suffix = if end > 0 {
        format!("{}–{}/{}", offset + 1, offset + height, lines.len())
    } else {
        String::new()
    };
    let label = info.heading(width, true);
    title(
        frame,
        heading,
        &super::clip(&label, width.saturating_sub(suffix.width() + 1)).0,
        &suffix,
        BOLD,
    );
    frame.render_widget(
        Paragraph::new(
            lines
                .into_iter()
                .skip(offset)
                .take(height)
                .collect::<Vec<_>>(),
        ),
        body,
    );
    (end, used)
}

fn process_sparkline(app: &App, width: usize, cpu: bool) -> String {
    let label = if cpu { "CPU " } else { "RAM " };
    let cells = width.saturating_sub(label.len());
    // Keep a one-core scale until a multithreaded process exceeds it.
    let minimum = if cpu { 100.0 } else { 1.0 };
    format!(
        "{label}{}",
        sparkline_values(app.process_peaks(cpu, cells * 2), cells, minimum)
    )
}
