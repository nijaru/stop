use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::Paragraph;
use stop::model::format_bytes_parts;
use stop::output::safe;

use super::super::state::{App, Supplement};
use super::super::storage::Filesystems;
use super::{BOLD, MUTED, activity::fit_name, compact_bytes, title, top};

pub(super) fn render(frame: &mut Frame, area: Rect, app: &App, cursor: usize) -> usize {
    let rows = match app.reading.as_ref().and_then(|r| r.supplement.as_ref()) {
        Some(Supplement::Filesystems(Filesystems::Ready(rows))) if !rows.is_empty() => rows,
        result => {
            let notice = match result {
                Some(Supplement::Filesystems(Filesystems::Ready(_))) => "No local filesystems",
                Some(Supplement::Filesystems(Filesystems::Unavailable)) => "Capacity unavailable",
                _ => "Reading filesystems…",
            };
            frame.render_widget(Paragraph::new(notice).style(MUTED), area);
            return 0;
        }
    };
    let max = rows.len() - 1;
    let cursor = cursor.min(max);
    let (heading, area) = top(area, 1);
    let (labels, area) = top(area, 1);
    let height = usize::from(area.height);
    let offset = cursor
        .saturating_sub(height / 2)
        .min(rows.len().saturating_sub(height));
    let page_end = (offset + height).min(rows.len());
    let range = format!("{}/{}", cursor + 1, rows.len());
    let selected = safe(&rows[cursor].mount);
    let heading_width = usize::from(heading.width);
    let selected = fit_name(&selected, heading_width);
    title(frame, heading, selected.trim_end(), &range, BOLD);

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
            let selected = i + offset == cursor;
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
