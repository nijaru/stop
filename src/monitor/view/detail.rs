use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};
use stop::model::format_bytes_parts;
use stop::output::{command_lines, safe};
use unicode_width::UnicodeWidthStr;

use super::super::state::{App, Command, Detail, History, Identity, Metric, SortKey};
use super::graph::sparkline;
use super::{BOLD, MUTED, compact_bytes, cpu_value, fit, title, top};

pub(super) fn render(frame: &mut Frame, area: Rect, detail: Detail<'_>, app: &App) -> usize {
    let (heading, body) = top(area, 1);
    let record = match detail {
        Detail::Live(p) | Detail::Frozen(p) => p,
        Detail::Gone(pid) => {
            title(frame, heading, &format!("Process {pid}"), "", BOLD);
            frame.render_widget(
                Paragraph::new("Process no longer observed.\nThe PID may have been reused.")
                    .wrap(Wrap { trim: true }),
                body,
            );
            return 0;
        }
    };
    let (summary, body) = top(body, if body.height >= 5 { 2 } else { 1 });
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
    if matches!(detail, Detail::Live(_))
        && cfg!(any(target_os = "linux", target_os = "macos"))
        && let Some(reading) = &app.reading
    {
        let [read, write] = [SortKey::Read, SortKey::Write].map(|key| {
            reading
                .history
                .disk_rate(&reading.data, record, key)
                .map_or_else(|| "—".into(), |v| format!("{}/s", super::process_rate(v)))
        });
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
    if matches!(detail, Detail::Frozen(_)) {
        lines.push(Line::styled("Identity unverified", MUTED));
    }
    // Verified processes carry recent CPU/RAM history; unverified ones have
    // no identity to correlate readings with, so they get no sparklines.
    // At keyboard height the command stays visible instead.
    if body.height >= 10
        && let Some(target) = app.command_target()
        && let Some(reading) = &app.reading
    {
        lines.push(Line::raw(process_sparkline(
            &reading.history,
            app.window_secs(),
            target,
            width,
            true,
        )));
        lines.push(Line::raw(process_sparkline(
            &reading.history,
            app.window_secs(),
            target,
            width,
            false,
        )));
        lines.push(Line::default());
    }
    if body.height > 1 {
        lines.push(Line::styled("Command", BOLD));
    }
    match app.command() {
        Command::Loading => lines.push(Line::styled("Reading arguments…", MUTED)),
        Command::Unavailable => lines.push(Line::styled("Arguments unavailable", MUTED)),
        Command::Ready(args) => lines.extend(
            command_lines(args, width)
                .lines()
                .map(|line| Line::raw(line.to_owned())),
        ),
    }
    lines.push(Line::default());
    lines.extend(io);
    for (label, value) in [
        (
            "User",
            safe(
                record
                    .user
                    .as_deref()
                    .or(record.uid.as_deref())
                    .unwrap_or("—"),
            ),
        ),
        ("State", safe(&record.state)),
        (
            "Parent PID",
            record.ppid.map_or("—".into(), |p| p.to_string()),
        ),
        ("Virtual", bytes(record.virtual_bytes)),
    ] {
        lines.push(Line::raw(fit(&format!("{label}: {value}"), width)));
    }
    if matches!(detail, Detail::Live(_)) {
        let runtime = record.start_time.and_then(|start| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?;
            let secs = now.as_secs().checked_sub(start)?;
            Some(format!(
                "{}h {:02}m {:02}s",
                secs / 3600,
                secs / 60 % 60,
                secs % 60
            ))
        });
        lines.push(Line::raw(format!(
            "Runtime: {}",
            runtime.as_deref().unwrap_or("—")
        )));
        let threads = app.threads().map_or_else(|| "—".into(), |n| n.to_string());
        lines.push(Line::raw(format!("Threads: {threads}")));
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
    let mut label = format!("Process {}", record.pid);
    if label.len() + suffix.width() >= width {
        label = format!("PID {}", record.pid);
    }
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

fn process_sparkline(
    history: &History,
    window_secs: usize,
    target: &Identity,
    width: usize,
    cpu: bool,
) -> String {
    let label = if cpu { "CPU " } else { "RAM " };
    let cells = width.saturating_sub(label.len());
    let metric = if cpu {
        Metric::ProcessCpu(target)
    } else {
        Metric::ProcessRam(target)
    };
    // Keep a one-core scale until a multithreaded process exceeds it.
    let minimum = if cpu { 100.0 } else { 1.0 };
    format!(
        "{label}{}",
        sparkline(history, window_secs, metric, cells, minimum)
    )
}
