use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::Paragraph;
use stop::output::safe;

use super::super::state::{App, CpuReadings};
use super::{BOLD, MUTED, fit, palette::CPU, title, top};

pub(super) fn strip(frame: &mut Frame, area: Rect, cpus: &CpuReadings, color: bool) -> bool {
    const CORES: &str = "Cores ";
    const GROUPED: &str = "Core max ";
    const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

    let mut loads = cpus.loads();
    let len = loads.len();
    let width = usize::from(area.width);
    let label = if len <= width.saturating_sub(CORES.len()) {
        CORES
    } else {
        GROUPED
    };
    let columns = len.min(width.saturating_sub(label.len()));
    if columns == 0 {
        return false;
    }
    let buf = frame.buffer_mut();
    buf.set_string(area.x, area.y, label, MUTED);
    let x = area.x + label.len() as u16;
    let shades = CPU.shades(color);
    // Partition the ordered readings into contiguous groups without dropping
    // the last CPUs. A single busy core stays visible at any width.
    let (base, extra) = (len / columns, len % columns);
    for i in 0..columns {
        let peak = loads
            .by_ref()
            .take(base + usize::from(i < extra))
            .flatten()
            .reduce(f32::max);
        let (symbol, style) = match peak {
            None => ('—', MUTED),
            Some(0.0) => ('·', MUTED),
            Some(peak) => {
                let level = (peak / 100.0 * BARS.len() as f32).ceil() as usize;
                let style = shades[1 + level * 4 / BARS.len()];
                (BARS[level.max(1) - 1], style)
            }
        };
        buf[(x + i as u16, area.y)]
            .set_char(symbol)
            .set_style(style);
    }
    // Spend only leftover cells: never group cores to make room for a number.
    const MAX_WIDTH: u16 = 8; // "Max 100%"
    if area.right() - (x + columns as u16) > MAX_WIDTH {
        let busiest = cpus.loads().flatten().reduce(f32::max);
        let value = busiest.map_or_else(|| "   —".into(), |n| format!("{n:>3.0}%"));
        buf.set_string(area.right() - MAX_WIDTH, area.y, "Max", MUTED);
        buf.set_string(area.right() - 4, area.y, value, Style::new());
    }
    true
}

pub(super) fn render(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    offset: usize,
    color: bool,
) -> usize {
    let (heading, body) = top(area, 1);
    let cpus = match app.reading.as_ref().map(|r| &r.cpus) {
        Some(CpuReadings::Named(cpus)) if !cpus.is_empty() => cpus,
        result => {
            title(frame, heading, "Logical CPUs", "", BOLD);
            let note = if matches!(result, Some(CpuReadings::Named(_))) {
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
    let shades = CPU.shades(color);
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
        let x = body.x + (i / height * column_width) as u16;
        let y = body.y + (i % height) as u16;
        let buf = frame.buffer_mut();
        buf.set_string(x, y, fit(&name, 7), Style::new());
        for dot in 0..bar {
            let (glyph, style) = if dot >= filled {
                ('·', MUTED)
            } else if color {
                ('█', shades[1 + dot * 5 / bar])
            } else {
                ('█', BOLD)
            };
            buf[(x + 8 + dot as u16, y)]
                .set_char(glyph)
                .set_style(style);
        }
        buf.set_string(x + 9 + bar as u16, y, text, Style::new());
    }
    end
}
