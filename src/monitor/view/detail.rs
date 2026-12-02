use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};
use stop::model::format_bytes_parts;
use stop::output::{command_lines, safe};
use unicode_width::UnicodeWidthStr;

use super::super::state::{App, Command, Detail};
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
    if matches!(detail, Detail::Frozen(_)) {
        lines.push(Line::styled("Identity unverified", MUTED));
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
    lines.push(Line::styled("CPU: one core = 100%", MUTED));

    let height = usize::from(body.height);
    let end = lines.len().saturating_sub(height);
    let offset = app.detail_offset.min(end);
    let suffix = if end > 0 {
        format!("{}–{}/{}", offset + 1, offset + height, lines.len())
    } else {
        String::new()
    };
    title(
        frame,
        heading,
        &format!("Process {}", record.pid),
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
    end
}
