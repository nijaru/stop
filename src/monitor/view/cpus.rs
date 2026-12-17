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
// Keep the seam near halfway, moving it only to fit complete, equal-height
// core histories. If they won't fit, show the grid rather than hiding cores.
pub(super) fn dashboard_height(width: u16, height: u16, count: usize) -> u16 {
    let capacity = ((width - 4) / COLUMN_WIDTH).max(1) as usize;
    let target = height.div_ceil(2);
    (8..=height - 8)
        .filter(|&panel| {
            let rows = usize::from(panel - 2);
            let columns = count.div_ceil(rows);
            columns <= capacity && rows.is_multiple_of(count.div_ceil(columns))
        })
        .min_by_key(|&panel| panel.abs_diff(target))
        .unwrap_or(target)
}

pub(super) fn dashboard(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    cpus: &[(String, Option<f32>)],
    color: bool,
) {
    let capacity = usize::from((area.width / COLUMN_WIDTH).max(1));
    if cpus.len() > usize::from(area.height - 1) * capacity {
        load_grid(frame, area, cpus, color);
    } else {
        render(frame, area, app, 0, color);
    }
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
    // Never lend pending sensor rows to the graph: that shifts its baseline.
    let focused = app.cpu_offset().is_some();
    let framed = focused && area.width >= 40 && area.height >= 12;
    let groups = temps
        .groups
        .as_ref()
        .filter(|_| focused && area.height >= 6);
    let headers = if groups.is_some() { 2 } else { 1 };
    let available = area.height - headers - u16::from(framed);
    let budget = if !focused || area.height < 5 {
        0
    } else if area.width >= 88 {
        2
    } else {
        3
    };
    let budget = budget.min(available.saturating_sub(2));
    let chart_min = if focused && area.height >= 5 {
        (area.height / 5).max(1).min(available - budget - 1)
    } else {
        0
    };
    let rows = usize::from(available - budget - chart_min);
    let inner_width = area.width - if framed { 4 } else { 0 };
    let heat = temps.cores.iter().any(Option::is_some);
    let capacity = usize::from(inner_width / COLUMN_WIDTH).max(1);
    let needed = |cols: usize| {
        groups.map_or_else(
            || cpus.len().div_ceil(cols),
            |g| g.performance.len().div_ceil(cols) + g.efficiency.len().div_ceil(cols),
        )
    };
    let columns =
        if cpus.len() <= rows && !app.graphs() && area.width >= 132 && cpus.len() > rows / 2 {
            2
        } else {
            (1..=capacity)
                .find(|&n| needed(n) <= rows)
                .unwrap_or(capacity)
        };
    let height = needed(columns).min(rows);
    let plot_height = rows / height;
    let (chart, rest) = top(area, chart_min + (rows % height) as u16);
    let (sensors, list) = top(rest, budget);
    if chart.height > 0 {
        aggregate(frame, chart, app, color);
    }
    if budget > 0 {
        let load = reading
            .host
            .load
            .map(|_| super::host::load(Some(&reading.host)));
        summary(frame, sensors, temps, load);
    }
    let list = if framed {
        super::desktop_panel(frame, list)
    } else {
        list
    };
    let end = needed(columns) - height;
    let offset = offset.min(end);
    let column_width = usize::from(list.width) / columns;
    let name_width = if column_width < 32 { 6 } else { 7 };
    let temp_width = if heat { 6 } else { 0 };
    let gap = if columns > 1 { 2 } else { 0 };
    let space = column_width - name_width - 8 - temp_width - gap;
    let clocks = space >= 20 && temps.mhz.iter().any(Option::is_some);
    let width = space - if clocks { 8 } else { 0 };
    let draw_cpu = |frame: &mut Frame, index: usize, col: usize, y: u16| {
        let (name, value) = &cpus[index];
        let x = list.x + (col * column_width) as u16;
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
        if clocks {
            let clock = temps.mhz[index].map_or_else(|| "      —".into(), |n| format!("{n:>4}MHz"));
            buf.set_string(current, baseline, clock, MUTED);
            current += 8;
        }
        buf.set_string(current, baseline, text, BOLD);
        if heat {
            let temp = temps.cores[index].map_or_else(|| "    —".into(), |n| format!("{n:>3}°C"));
            buf.set_string(current + 7, baseline, temp, Style::new());
        }
    };
    if let Some(groups) = groups {
        let mut first = 0;
        let mut y = list.y;
        for (label, indices, mhz) in [
            ("Performance", &groups.performance, temps.performance_mhz),
            ("Efficiency", &groups.efficiency, temps.efficiency_mhz),
        ] {
            let count = indices.len().div_ceil(columns);
            let start = offset.saturating_sub(first);
            let stop = (offset + height).saturating_sub(first).min(count);
            first += count;
            if start >= stop {
                continue;
            }
            let mean = indices
                .iter()
                .map(|&i| cpus[i].1)
                .sum::<Option<f32>>()
                .map(|n| n / indices.len() as f32);
            let usage = mean.map_or_else(|| "—".into(), |n| format!("{n:.1}%"));
            let clock = mhz.or_else(|| {
                let sum = indices
                    .iter()
                    .map(|&i| temps.mhz.get(i)?.map(u64::from))
                    .sum::<Option<u64>>()?;
                Some((sum / indices.len() as u64) as u32)
            });
            if framed && y > list.y {
                // Reuse the second heading as a divider instead of taking
                // a row from either group's histories.
                let divider = format!("├{}┤", "─".repeat(usize::from(area.width - 2)));
                frame.buffer_mut().set_string(area.x, y, divider, MUTED);
            }
            let range = if start == 0 && stop == count {
                String::new()
            } else {
                format!(
                    "{}–{}/{}",
                    start * columns + 1,
                    (stop * columns).min(indices.len()),
                    indices.len()
                )
            };
            let reserved = range.chars().count() + usize::from(!range.is_empty());
            let room = usize::from(list.width).saturating_sub(reserved);
            let clock = clock.map(|n| format!("{n}MHz")).unwrap_or_default();
            let caption = [
                format!("{label}  {usage}  {clock}"),
                format!("{} {usage} {clock}", &label[..1]),
            ]
            .into_iter()
            .find(|s| s.trim_end().chars().count() <= room)
            .unwrap_or_else(|| format!("{} {usage}", &label[..1]));
            title(
                frame,
                Rect::new(list.x, y, list.width, 1),
                caption.trim_end(),
                &range,
                BOLD,
            );
            y += 1;
            for row in indices.chunks(columns).take(stop).skip(start) {
                for (col, &index) in row.iter().enumerate() {
                    draw_cpu(frame, index, col, y);
                }
                y += plot_height as u16;
            }
        }
    } else {
        let (heading, body) = top(list, 1);
        let start = offset * columns;
        let last = ((offset + height) * columns).min(cpus.len());
        let range = format!("{}–{last}/{}", start + 1, cpus.len());
        title(frame, heading, "Logical CPUs", &range, BOLD);
        for (i, index) in (start..last).enumerate() {
            draw_cpu(
                frame,
                index,
                i / height,
                body.y + (i % height * plot_height) as u16,
            );
        }
    }
    end
}

fn summary(
    frame: &mut Frame,
    area: Rect,
    s: &super::super::cpu_sensors::Sensors,
    mut load: Option<String>,
) {
    let mut fields = vec![];
    if let Some(state) = s.thermal.filter(|&state| state != "nominal") {
        fields.push(format!("! Thermal {state}"));
        if area.width >= 42 {
            fields.extend(load.take());
        }
    }
    if let Some((user, system)) = s.user_system {
        fields.push(format!("User {user:.1}%"));
        fields.push(format!("Sys {system:.1}%"));
    }
    if let Some(t) = s.die_c.or(s.package) {
        fields.push(format!("Temp {t}°C"));
    }
    if let Some(mw) = s.cpu_mw {
        fields.push(format!("CPU {}", super::watts(mw)));
    }
    if let Some(w) = s.package_w {
        fields.push(format!("CPU packages {w:.1}W"));
    }
    if let Some(w) = s.system_w {
        fields.push(format!("System {w:.1}W"));
    }
    // Three aligned columns on portrait terminals. Keep long fields
    // intact, and pack tightly instead on keyboard-height displays.
    if area.width >= 40 {
        for field in &mut fields {
            *field = format!("{field:<11}");
        }
    }
    if let Some(battery) = &s.battery {
        let percent = battery
            .percent
            .map_or_else(|| "—".into(), |p| format!("{p}%"));
        fields.push(format!("Bat {percent}  {}", battery.status.unwrap_or("—")));
    }
    fields.extend(s.power_policy.clone());
    fields.extend(load);
    for (i, line) in super::field_rows(fields, area.width.into())
        .into_iter()
        .take(area.height.into())
        .enumerate()
    {
        let style = if line.starts_with('!') {
            BOLD
        } else {
            Style::new()
        };
        frame.render_widget(
            Paragraph::new(line).style(style),
            Rect::new(area.x, area.y + i as u16, area.width, 1),
        );
    }
}
