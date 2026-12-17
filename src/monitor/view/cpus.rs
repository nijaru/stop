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
const MIN_MEMORY_WIDTH: u16 = 36;
pub(super) const DASHBOARD_WIDTH: u16 = COLUMN_WIDTH + 2 + MIN_MEMORY_WIDTH;

/// Borrow width from memory only when it buys another complete CPU column.
pub(super) fn panel_width(available: u16, rows: u16, count: usize) -> u16 {
    let needed = count.div_ceil(usize::from(rows));
    let capacity = available.saturating_sub(MIN_MEMORY_WIDTH) / COLUMN_WIDTH;
    let columns = needed.min(usize::from(capacity)) as u16;
    (available / 2).max(columns * COLUMN_WIDTH)
}

/// Share the aggregate height with RAM. Use the leftover rows here rather
/// than giving identical loads different heights on different cores.
pub(super) fn dashboard(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    cpus: &[(String, Option<f32>)],
    preferred: u16,
    color: bool,
) -> u16 {
    let capacity = usize::from(area.width / COLUMN_WIDTH);
    let available = usize::from(area.height - 1); // logical CPU heading
    let minimum = cpus.len().div_ceil(capacity);
    // A shorter aggregate can fit all 16 histories at 80×24.
    if minimum + 4 > available {
        let (chart, grid) = top(area, preferred);
        aggregate(frame, chart, app, color);
        load_grid(frame, grid, cpus, color);
        return preferred;
    }
    let rows = (available - usize::from(preferred)).max(minimum);
    let columns = cpus.len().div_ceil(rows);
    let height = cpus.len().div_ceil(columns);
    let used = rows - rows % height;
    let (chart, cores) = top(area, (available - used) as u16);
    aggregate(frame, chart, app, color);
    render(frame, cores, app, 0, color);
    chart.height
}

fn aggregate(frame: &mut Frame, area: Rect, app: &App, color: bool) {
    let area = if app.graphs() || app.cpu_offset().is_some() {
        super::graph_panel(frame, area)
    } else {
        area
    };
    graph::system(
        frame,
        area,
        app,
        graph::SystemChart::Cpu,
        color,
        graph::INLINE_LABEL_WIDTH,
        false,
    );
}

fn load_grid(frame: &mut Frame, area: Rect, cpus: &[(String, Option<f32>)], color: bool) {
    let (heading, body) = top(area, 1);
    let rows = usize::from(body.height);
    let width = usize::from(body.width);
    let needed = cpus.len().div_ceil(rows);
    // Use a name per CPU when possible, otherwise label the first CPU
    // in each row and keep the remaining percentages in collection order.
    let named = width / needed >= 12;
    let gutter = if named { 0 } else { 8 };
    let cell = (width - gutter) / needed;
    if cell < 4 {
        // Even percentages won't fit. Preserve spikes with grouped maxima.
        title(frame, heading, "Logical CPUs", "c details", BOLD);
        for (row, group) in cpus.chunks(needed).enumerate() {
            strip(
                frame,
                Rect::new(body.x, body.y + row as u16, body.width, 1),
                group,
                color,
            );
        }
        return;
    }
    let cols = (width - gutter) / cell;
    let caption = format!("Logical CPUs ({})  Usage %", cpus.len());
    title(frame, heading, &caption, "c details", BOLD);
    let levels = super::palette::cpu_levels(color);
    let buf = frame.buffer_mut();
    for (i, (name, value)) in cpus.iter().enumerate() {
        let x = body.x + (gutter + (i % cols) * cell) as u16;
        let y = body.y + (i / cols) as u16;
        if named {
            buf.set_string(x, y, fit(&cpu_name(name), cell - 5), MUTED);
        } else if i % cols == 0 {
            buf.set_string(body.x, y, fit(&cpu_name(name), gutter - 1), MUTED);
        }
        let (text, style) = match value {
            Some(n) => (format!("{n:>3.0}"), levels[(*n / 20.).min(5.) as usize]),
            None => ("  —".into(), MUTED),
        };
        buf.set_string(x + cell as u16 - 3, y, text, style);
    }
}

fn cpu_name(name: &str) -> String {
    if name.bytes().all(|b| b.is_ascii_digit()) {
        format!("cpu{name}")
    } else {
        safe(name)
    }
}

pub(super) fn render(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    offset: usize,
    color: bool,
) -> usize {
    let Some(reading) = app.reading.as_ref().filter(|r| !r.cpus().is_empty()) else {
        let (heading, body) = top(area, 1);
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
    let temps = &reading.cpu_sensors;
    // Allocate the summary by geometry, not by the asynchronous sensor result.
    // Missing fields leave more of this fixed region for aggregate history.
    let focused = app.cpu_offset().is_some();
    let framed = focused && area.width >= 40 && area.height >= 12;
    let budget = if !focused || area.height < 5 {
        0
    } else if area.width >= 72 {
        1
    } else if area.width >= 40 {
        2
    } else {
        3
    };
    let budget = budget.min(area.height.saturating_sub(2));
    let rows = usize::from(area.height - 1 - budget - u16::from(framed));
    let inner_width = area.width - if framed { 4 } else { 0 };
    let heat = temps.cores.iter().any(Option::is_some);
    let capacity = usize::from(inner_width / COLUMN_WIDTH).max(1);
    let required = cpus.len().div_ceil(rows);
    let columns = if required > 1 {
        required.min(capacity)
    } else if !app.graphs() && area.width >= 132 && cpus.len() > rows / 2 {
        2
    } else {
        1
    };
    let height = cpus.len().div_ceil(columns).min(rows);
    // Keep at least one row per CPU before increasing history resolution.
    let plot_height = rows / height;
    let (summary, list) = top(area, budget + (rows % height) as u16);
    let mut fields = Vec::new();
    if focused {
        if let Some(w) = temps.package_w {
            fields.push(format!("CPU packages {w:.1} W"));
        }
        if let Some(state) = temps.thermal {
            fields.push(format!("Thermal {state}"));
        }
        if let Some(w) = temps.system_w {
            fields.push(format!("System {w:.1} W"));
        }
        if let Some(battery) = &temps.battery {
            let percent = battery
                .percent
                .map_or_else(|| "—".into(), |p| format!("{p}%"));
            fields.push(format!("Bat {percent}  {}", battery.status.unwrap_or("—")));
        }
    }
    let lines = super::field_rows(fields, area.width.into());
    let facts = budget.min(lines.len() as u16);
    let (chart, sensors) = top(summary, summary.height - facts);
    if chart.height > 0 {
        aggregate(frame, chart, app, color);
    }
    for (i, line) in lines.into_iter().take(facts.into()).enumerate() {
        frame.render_widget(
            Paragraph::new(line),
            Rect::new(sensors.x, sensors.y + i as u16, sensors.width, 1),
        );
    }
    let list = if framed {
        super::desktop_panel(frame, list)
    } else {
        list
    };
    let (heading, body) = top(list, 1);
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
    let clocks = space >= 20 && temps.mhz.iter().any(Option::is_some);
    let space = space - if clocks { 9 } else { 0 };
    let meter = if space >= 42 { (space / 3).min(24) } else { 0 };
    let width = space - meter - usize::from(meter > 0);
    let style = CPU.style(color);
    for (i, (name, value)) in cpus[offset..last].iter().enumerate() {
        let index = offset + i;
        let x = body.x + (i / height * column_width) as u16;
        let row = i % height;
        let y = body.y + (row * plot_height) as u16;
        let start = x + name_width as u16 + 1;
        let plot = Rect::new(start, y, width as u16, plot_height as u16);
        graph::history_plot(
            frame,
            plot,
            app,
            Some(Metric::LogicalCpu(index, name)),
            CPU.gradient(color),
        );
        let baseline = plot.bottom() - 1;
        let text = value.map_or_else(|| "     —".into(), |n| format!("{n:>5.1}%"));
        let name = cpu_name(name);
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
        if clocks {
            let clock =
                temps.mhz[index].map_or_else(|| "       —".into(), |n| format!("{n:>4} MHz"));
            buf.set_string(current, baseline, clock, MUTED);
            current += 9;
        }
        buf.set_string(current, baseline, text, BOLD);
        if heat {
            let temp = temps.cores[index].map_or_else(|| "    —".into(), |n| format!("{n:>3}°C"));
            buf.set_string(current + 7, baseline, temp, Style::new());
        }
    }
    end
}
