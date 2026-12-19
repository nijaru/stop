use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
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

pub(super) fn render(frame: &mut Frame, area: Rect, app: &App, cursor: usize) -> usize {
    table(frame, area, app, Some(cursor))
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

fn table(frame: &mut Frame, area: Rect, app: &App, selection: Option<usize>) -> usize {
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
    let cursor = selection.unwrap_or_default().min(max);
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

    const USED: usize = 5;
    let free = if area.width >= 42 { 11 } else { 7 };
    let mount = usize::from(area.width) - free - USED - 3;
    let labels_text = format!(" {:<mount$} {:>free$} {:>USED$}", "MOUNT", "FREE", "USED%");
    frame.render_widget(Paragraph::new(labels_text).style(MUTED), labels);
    let visible: Vec<_> = rows[offset..page_end]
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let path = fit_name(&safe(&row.mount), mount);
            let (available, used) = row.space.as_ref().map_or_else(
                || ("—".into(), "—".into()),
                |space| {
                    let size = if free > 7 {
                        let (amount, unit) = format_bytes_parts(space.available);
                        format!("{amount} {unit}")
                    } else {
                        compact_bytes(space.available)
                    };
                    let used = space
                        .used_percent
                        .map_or_else(|| "—".into(), |n| format!("{n}%"));
                    (size, used)
                },
            );
            let selected = selection.is_some() && i + offset == cursor;
            let marker = if selected { '›' } else { ' ' };
            let line = Line::raw(format!("{marker}{path} {available:>free$} {used:>USED$}"));
            if selected {
                line.style(Style::new().add_modifier(Modifier::REVERSED))
            } else {
                line
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(visible), area);
    max
}
