use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::Paragraph;
use stop::output::safe;
use unicode_width::UnicodeWidthStr;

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

fn aggregate(frame: &mut Frame, area: Rect, app: &App, color: bool) {
    let area = super::graph_panel(frame, area);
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
    let framed = area.width >= 40 && area.height >= 12;
    let groups = temps.groups.as_ref().filter(|_| area.height >= 6);
    let headers = if groups.is_some() { 2 } else { 1 };
    let available = area.height - headers - u16::from(framed);
    // Keep up to three core rows and the aggregate ahead of extra sensors.
    let core_rows = cpus.len().min(3) as u16;
    let sensor_rows = match (area.height, area.width) {
        (..5, _) => 0,
        (_, 88..) => 2,
        _ => 3,
    }
    .min(available.saturating_sub(1 + core_rows));
    let available = available - sensor_rows;
    let chart_min = (area.height / 5).min(available - 1);
    let rows = usize::from(available - chart_min);
    let inner_width = area.width - if framed { 4 } else { 0 };
    let heat = temps.cores.iter().any(Option::is_some);
    let capacity = usize::from(inner_width / COLUMN_WIDTH).max(1);
    let needed = |cols: usize| {
        groups.map_or_else(
            || cpus.len().div_ceil(cols),
            |g| g.performance.len().div_ceil(cols) + g.efficiency.len().div_ceil(cols),
        )
    };
    let columns = if cpus.len() <= rows && area.width >= 132 && cpus.len() > rows / 2 {
        2
    } else {
        (1..=capacity)
            .find(|&n| needed(n) <= rows)
            .unwrap_or(capacity)
    };
    let height = needed(columns).min(rows);
    let plot_height = rows / height;
    // Space the groups only when equal-height plots leave a spare row.
    let extra = (rows % height) as u16;
    let group_gap = u16::from(groups.is_some() && plot_height > 1 && extra > 0);
    let (chart, rest) = top(area, chart_min + extra - group_gap);
    let (sensors, list) = top(rest, sensor_rows);
    if chart.height > 0 {
        aggregate(frame, chart, app, color);
    }
    if sensor_rows > 0 {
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
    // A viewport entirely inside one group has a free divider row.
    let end = needed(columns) - height;
    let end = if groups.is_some_and(|g| g.efficiency.len().div_ceil(columns) > height) {
        end - 1
    } else {
        end
    };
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
        for (label, indices, mhz, temp) in [
            (
                "Performance",
                &groups.performance,
                temps.performance_mhz,
                temps.performance_c,
            ),
            (
                "Efficiency",
                &groups.efficiency,
                temps.efficiency_mhz,
                temps.efficiency_c,
            ),
        ] {
            let count = indices.len().div_ceil(columns);
            let start = offset.saturating_sub(first);
            let mut stop = (offset + height).saturating_sub(first).min(count);
            if offset >= first && stop < count {
                stop += 1;
            }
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
            if y > list.y {
                y += group_gap;
            }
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
            let temperature = temp.map(|t| format!("{t}°C")).unwrap_or_default();
            let details = [clock.as_str(), temperature.as_str()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>();
            let caption = [
                format!("{label}  {usage}  {}", details.join("  ")),
                format!("{} {usage} {}", &label[..1], details.join(" ")),
                format!("{} {usage} {temperature}", &label[..1]),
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
    load: Option<String>,
) {
    let mut fields = vec![];
    if let Some(t) = s.temp_c {
        fields.push(format!("Temp {t}°C"));
    } else if let Some(t) = s.tctl_c {
        fields.push(format!("Tctl {t}°C"));
    }
    for (label, t) in &s.ccds {
        fields.push(format!("{label} {t}°C"));
    }
    if let Some((user, system)) = s.user_system {
        fields.push(format!("User {user:.1}%"));
        fields.push(format!("Sys {system:.1}%"));
    }
    if let Some(mw) = s.cpu_mw {
        fields.push(format!("CPU {}", super::watts(mw)));
    }
    if let Some(w) = s.package_w {
        fields.push(format!("CPU packages {w:.1}W"));
    }
    if let Some((w, age)) = s.system_power {
        fields.push(format!("System {w:.1}W {age}s ago"));
    }
    // Align three columns on portrait terminals.
    if area.width >= 40 {
        for field in &mut fields {
            *field = format!("{field:<11}");
        }
    }
    // Keep load ahead of battery status when a dated system reading
    // takes the rest of the power row. Thermal warnings still win.
    fields.extend(s.power_policy.clone());
    fields.extend(load);
    if let Some(battery) = &s.battery {
        let percent = battery
            .percent
            .map_or_else(|| "—".into(), |p| format!("{p}%"));
        fields.push(format!("Bat {percent}  {}", battery.status.unwrap_or("—")));
    }
    // Anchor thermal pressure at the end so it never reorders the readings.
    let thermal = match s.thermal {
        Some("serious") => "! Thermal serious",
        Some("critical") => "! Thermal critical",
        _ => "",
    };
    let last = area.bottom() - 1;
    let right = area.right() - thermal.width() as u16;
    let buf = frame.buffer_mut();
    let (mut x, mut y) = (area.x, area.y);
    for field in fields {
        let width = field.width() as u16;
        if x > area.x && x + width > area.right() {
            x = area.x;
            y += 1;
        }
        if y > last || (y == last && !thermal.is_empty() && x + width + 2 > right) {
            break;
        }
        buf.set_stringn(x, y, field, area.width.into(), Style::new());
        x += width + 2;
    }
    if !thermal.is_empty() {
        let row = (y + u16::from(x > right)).min(last);
        buf.set_string(right, row, thermal, BOLD);
    }
}
