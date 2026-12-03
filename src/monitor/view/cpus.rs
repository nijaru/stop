use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use stop::output::safe;

use super::super::state::{App, Supplement};
use super::{BOLD, MUTED, fit, title, top};

pub(super) fn render(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    offset: usize,
    color: bool,
) -> usize {
    let (heading, body) = top(area, 1);
    let cpus = match app.reading.as_ref().and_then(|r| r.supplement.as_ref()) {
        Some(Supplement::Cpus(cpus)) if !cpus.is_empty() => cpus,
        result => {
            title(frame, heading, "Logical CPUs", "", BOLD);
            let note = if matches!(result, Some(Supplement::Cpus(_))) {
                "CPU data unavailable"
            } else {
                "Reading CPU usage…"
            };
            frame.render_widget(Paragraph::new(note).style(MUTED), body);
            return 0;
        }
    };
    let columns = usize::from(body.width / 32).max(1);
    let height = usize::from(body.height);
    let page = (height * columns).max(1);
    let end = cpus.len().saturating_sub(page);
    let offset = offset.min(end);
    let last = (offset + page).min(cpus.len());
    title(
        frame,
        heading,
        "Logical CPUs",
        &format!("{}–{last}/{}", offset + 1, cpus.len()),
        BOLD,
    );
    let accent = if color {
        Style::new().fg(Color::Cyan)
    } else {
        BOLD
    };
    let column_width = usize::from(body.width) / columns;
    let bar = column_width - 15;
    for (i, (name, value)) in cpus[offset..last].iter().enumerate() {
        let text = if let Some(value) = value {
            format!("{:>5.1}%", value)
        } else {
            "     —".into()
        };
        let filled = value.map_or(0, |n| (n * bar as f32 / 100.0).round() as usize);
        let name = if name.bytes().all(|b| b.is_ascii_digit()) {
            format!("cpu{name}")
        } else {
            safe(name)
        };
        let line = Line::from(vec![
            Span::raw(fit(&name, 7)),
            Span::raw(" "),
            Span::styled("█".repeat(filled), accent),
            Span::styled("·".repeat(bar - filled), MUTED),
            Span::raw(" "),
            Span::raw(text),
        ]);
        let x = body.x + (i / height * column_width) as u16;
        let y = body.y + (i % height) as u16;
        frame.render_widget(
            Paragraph::new(line),
            Rect::new(x, y, column_width as u16, 1),
        );
    }
    end
}
