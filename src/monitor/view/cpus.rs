use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::Paragraph;
use stop::output::safe;

use super::super::state::{App, Metric};
use super::{BOLD, MUTED, fit, graph, palette::CPU, title, top};

pub(super) fn strip(
    frame: &mut Frame,
    area: Rect,
    cpus: &[(String, Option<f32>)],
    color: bool,
) -> bool {
    const CORES: &str = "Cores ";
    const GROUPED: &str = "Core max ";
    const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

    let mut loads = cpus.iter().map(|(_, load)| *load);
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
    let levels = super::palette::cpu_levels(color);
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
                (BARS[level.max(1) - 1], levels[1 + level * 4 / BARS.len()])
            }
        };
        buf[(x + i as u16, area.y)]
            .set_char(symbol)
            .set_style(style);
    }
    // Spend only leftover cells: never group cores to make room for a number.
    const MAX_WIDTH: u16 = 8; // "Max 100%"
    if area.right() - (x + columns as u16) > MAX_WIDTH {
        let busiest = cpus.iter().filter_map(|(_, load)| *load).reduce(f32::max);
        let value = busiest.map_or_else(|| "   —".into(), |n| format!("{n:>3.0}%"));
        buf.set_string(area.right() - MAX_WIDTH, area.y, "Max", MUTED);
        buf.set_string(area.right() - 4, area.y, value, Style::new());
    }
    true
}

const COLUMN_WIDTH: u16 = 36;

/// Borrow width from memory only when it buys another complete CPU column.
pub(super) fn panel_width(available: u16, rows: u16, count: usize) -> u16 {
    let needed = count.div_ceil(usize::from(rows));
    const MIN_MEMORY_WIDTH: u16 = 36;
    let capacity = available.saturating_sub(MIN_MEMORY_WIDTH) / COLUMN_WIDTH;
    let columns = needed.min(usize::from(capacity)) as u16;
    (available / 2).max(columns * COLUMN_WIDTH)
}

pub(super) fn render(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    offset: usize,
    color: bool,
) -> usize {
    let (heading, body) = top(area, 1);
    let Some(reading) = app.reading.as_ref().filter(|r| !r.cpus().is_empty()) else {
        title(frame, heading, "Logical CPUs", "", BOLD);
        let note = if app.reading.is_some() {
            "CPU data unavailable"
        } else {
            "Reading CPU usage…"
        };
        frame.render_widget(Paragraph::new(note).style(MUTED), body);
        return 0;
    };
    let cpus = reading.cpus();
    let temps = &reading.temperatures;
    let heat = temps.cores.iter().any(Option::is_some);
    let rows = usize::from(body.height);
    // Never add scrolling for a taller plot. Split a wide page only when
    // each column still has room for the minute and a live meter.
    let required = cpus.len().div_ceil(rows);
    let columns = if required > 1 {
        required.min(usize::from(body.width / COLUMN_WIDTH).max(1))
    } else if body.width >= 132 && cpus.len() > rows / 2 {
        2
    } else {
        1
    };
    let height = cpus.len().div_ceil(columns).min(rows);
    // Keep at least one row per CPU before increasing history resolution.
    let boundary = |row: usize| body.y + (row * rows / height) as u16;
    let page = height * columns;
    let end = cpus.len().saturating_sub(page);
    let offset = offset.min(end);
    let last = (offset + page).min(cpus.len());
    let range = format!("{}–{last}/{}", offset + 1, cpus.len());
    let package = temps.package.map(|n| format!("Pkg {n}°C"));
    let caption = match package {
        Some(pkg) if heading.width >= 36 => format!("Logical CPUs  {pkg}"),
        Some(pkg) => pkg,
        None => "Logical CPUs".into(),
    };
    title(frame, heading, &caption, &range, BOLD);
    let column_width = usize::from(body.width) / columns;
    let name_width = if column_width < 32 { 6 } else { 7 };
    let temp_width = if heat { 6 } else { 0 };
    let gap = if columns > 1 { 2 } else { 0 };
    let space = column_width - name_width - 8 - temp_width - gap;
    let meter = if space >= 42 { (space / 3).min(24) } else { 0 };
    let width = space - meter - usize::from(meter > 0);
    let style = CPU.style(color);
    for (i, (name, value)) in cpus[offset..last].iter().enumerate() {
        let index = offset + i;
        let x = body.x + (i / height * column_width) as u16;
        let row = i % height;
        let y = boundary(row);
        let start = x + name_width as u16 + 1;
        let plot = Rect::new(start, y, width as u16, boundary(row + 1) - y);
        graph::history_plot(
            frame,
            plot,
            app,
            Some(Metric::LogicalCpu(index, name)),
            CPU.gradient(color),
        );
        let baseline = plot.bottom() - 1;
        let text = value.map_or_else(|| "     —".into(), |n| format!("{n:>5.1}%"));
        let name = if name.bytes().all(|b| b.is_ascii_digit()) {
            format!("cpu{name}")
        } else {
            safe(name)
        };
        let buf = frame.buffer_mut();
        buf.set_string(x, baseline, fit(&name, name_width), Style::new());
        let mut current = plot.right() + 1;
        if meter > 0 {
            let filled = value.map_or(0, |n| (n * meter as f32 / 100.0).round() as usize);
            for j in 0..meter {
                let (glyph, ink) = if j < filled {
                    ('█', style)
                } else {
                    ('·', MUTED)
                };
                buf[(current + j as u16, baseline)]
                    .set_char(glyph)
                    .set_style(ink);
            }
            current += meter as u16 + 1;
        }
        buf.set_string(current, baseline, text, BOLD);
        if heat {
            let temp = temps.cores[index].map_or_else(|| "    —".into(), |n| format!("{n:>3}°C"));
            buf.set_string(current + 7, baseline, temp, Style::new());
        }
    }
    end
}
