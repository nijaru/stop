use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use stop::model::format_bytes_parts;
use stop::output::safe;
use unicode_width::UnicodeWidthStr;

use super::super::state::App;
use super::super::storage::{Filesystems, Space};
use super::{BOLD, MUTED, compact_bytes, fit, fit_name, title, top};

pub(super) type Primary<'a> = (&'static str, &'a Space);

/// A full temporary mount is not representative of the system disk.
pub(super) fn primary(app: &App) -> Option<Primary<'_>> {
    let Filesystems::Ready(rows) = &app.reading.as_ref()?.filesystems else {
        return None;
    };
    let find = |name: &str| rows.iter().find(|row| row.mount == name)?.space.as_ref();
    if cfg!(target_os = "macos")
        && let Some(data) = find("/System/Volumes/Data")
    {
        return Some(("Data", data));
    }
    Some(("/", find("/")?))
}

pub(super) fn summary(frame: &mut Frame, area: Rect, (mount, space): Primary<'_>) {
    let percent = space
        .used_percent
        .map_or_else(|| "—".into(), |n| format!("{n}%"));
    let width = usize::from(area.width);
    let free = compact_bytes(space.available);
    let mut stats = format!("{} used  {free} free  {percent}", compact_bytes(space.used));
    if stats.width() + mount.width() + 1 > width {
        stats = format!("{percent} used  {free} free");
    }
    let path = fit(mount, width.saturating_sub(stats.width() + 1));
    let line = Line::from(vec![Span::styled(path, MUTED), format!(" {stats}").into()]);
    frame.render_widget(Paragraph::new(line), area);
}

pub(super) fn render(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    cursor: usize,
    color: bool,
) -> usize {
    table(
        frame,
        area,
        app,
        Some((cursor, super::palette::selection(color))),
    )
}

pub(super) fn preview_height(app: &App) -> u16 {
    match app.reading.as_ref().map(|r| &r.filesystems) {
        Some(Filesystems::Ready(rows)) => 2 + rows.len().min(5) as u16,
        _ => 1,
    }
}

pub(super) fn preview(frame: &mut Frame, area: Rect, app: &App) {
    table(frame, area, app, None);
}

fn table(frame: &mut Frame, area: Rect, app: &App, selection: Option<(usize, Style)>) -> usize {
    let rows = match app.reading.as_ref().map(|r| &r.filesystems) {
        Some(Filesystems::Ready(rows)) if !rows.is_empty() => rows,
        result => {
            let notice = match result {
                Some(Filesystems::Ready(_)) => "No local filesystems",
                Some(Filesystems::Unavailable) => "Capacity unavailable",
                _ => "Reading filesystems…",
            };
            frame.render_widget(Paragraph::new(notice).style(MUTED), area);
            return 0;
        }
    };
    let max = rows.len() - 1;
    let (cursor, highlight) = selection.unwrap_or_default();
    let cursor = cursor.min(max);
    let (heading, area) = top(area, 1);
    let (labels, area) = top(area, 1);
    let height = usize::from(area.height);
    let offset = cursor
        .saturating_sub(height / 2)
        .min(rows.len().saturating_sub(height));
    let page_end = (offset + height).min(rows.len());
    if selection.is_some() {
        let range = format!("{}/{}", cursor + 1, rows.len());
        let width = usize::from(heading.width).saturating_sub(range.width() + 1);
        let selected = fit_name(&safe(&rows[cursor].mount), width);
        title(frame, heading, selected.trim_end(), &range, BOLD);
    } else {
        title(frame, heading, "Filesystems", "f details", BOLD);
    }

    let width = usize::from(area.width);
    let size = if width >= 42 { 11 } else { 7 };
    let expanded = width >= 60;
    let bar = if width >= 80 { (width / 6).min(24) } else { 0 };
    let mount =
        width - size - 8 - if expanded { 2 * (size + 1) } else { 0 } - bar - usize::from(bar > 0);
    let bytes = |n| {
        if size == 7 {
            compact_bytes(n)
        } else {
            let (amount, unit) = format_bytes_parts(n);
            format!("{amount} {unit}")
        }
    };
    let columns = |total: &str, used: &str, free: &str, percent: &str| {
        let mut text = if expanded {
            format!(" {total:>size$} {used:>size$}")
        } else {
            String::new()
        };
        text.push_str(&format!(" {free:>size$} {percent:>5}"));
        text
    };
    let labels_text = format!(
        " {:<mount$}{}",
        "MOUNT",
        columns("SIZE", "USED", "FREE", "USED%")
    );
    frame.render_widget(Paragraph::new(labels_text).style(MUTED), labels);
    let visible: Vec<_> = rows[offset..page_end]
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let path = fit_name(&safe(&row.mount), mount);
            let mut stats = match &row.space {
                Some(space) => {
                    let percent = space
                        .used_percent
                        .map_or_else(|| "—".into(), |n| format!("{n}%"));
                    columns(
                        &bytes(space.total),
                        &bytes(space.used),
                        &bytes(space.available),
                        &percent,
                    )
                }
                None => columns("—", "—", "—", "—"),
            };
            if bar > 0
                && let Some(percent) = row.space.as_ref().and_then(|s| s.used_percent)
            {
                let filled = (bar * usize::from(percent) + 50) / 100;
                stats.push(' ');
                stats.push_str(&"█".repeat(filled));
                stats.push_str(&"·".repeat(bar - filled));
            }
            let selected = selection.is_some() && i + offset == cursor;
            let marker = if selected { '›' } else { ' ' };
            let line = Line::raw(format!("{marker}{path}{stats}"));
            if selected {
                line.style(highlight)
            } else {
                line
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(visible), area);
    max
}
