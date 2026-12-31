use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use stop::model::format_bytes_parts;
use stop::output::safe;
use unicode_width::UnicodeWidthStr;

use super::super::gpu::{Counter, Memory, Reading};
use super::super::state::{App, Metric};
use super::{
    BOLD, MUTED, fit_name,
    graph::{INLINE_LABEL_WIDTH, history_plot, inline_plot, percent_plot, sensors},
    palette::GPU,
    watts,
};

pub(super) fn inline_label_width(count: usize) -> u16 {
    // Allow the widest device number and percentage without moving the plot
    // when a different GPU is busiest.
    let numbered = if count > 1 {
        2 + count.ilog10() as u16
    } else {
        0
    };
    INLINE_LABEL_WIDTH.max(9 + numbered)
}

#[derive(Clone, Copy)]
pub(super) struct Summary<'a> {
    index: usize,
    pub count: usize,
    id: Option<&'a str>,
    name: &'a str,
    busy: Option<u8>,
    memory: Option<&'a Memory>,
    power_mw: Option<u32>,
    temp_c: Option<u32>,
    clock: Option<u32>,
}

pub(super) fn busiest(app: &App) -> Option<Summary<'_>> {
    let (gpus, current) = app.recent_gpus()?;
    // A reading of zero is stronger evidence than an unavailable counter.
    let (index, device) = gpus.iter().enumerate().max_by_key(|(index, gpu)| {
        (
            gpu.busy,
            matches!(gpu.memory, Memory::Dedicated { .. }),
            std::cmp::Reverse(*index),
        )
    })?;
    let sensors = &device.sensors;
    let temperature = sensors.die.map(|t| t.average_c).or(sensors.temp_c);
    Some(Summary {
        index: index + 1,
        count: gpus.len(),
        id: device.id.as_deref(),
        name: &device.name,
        busy: current.then_some(device.busy).flatten(),
        memory: current.then_some(&device.memory),
        power_mw: current.then_some(device.sensors.power_mw).flatten(),
        temp_c: current.then_some(temperature).flatten(),
        clock: current.then_some(device.sensors.graphics_mhz).flatten(),
    })
}

pub(super) fn overview(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    gpu: Summary<'_>,
    color: bool,
    inline_label_width: u16,
) {
    let Summary { index, count, .. } = gpu;
    let device = if count > 1 {
        format!("GPU {index}")
    } else {
        "GPU".into()
    };
    let style = GPU.style(color);
    let metric = gpu.id.map(|id| Metric::Gpu(id, Counter::Busy));
    let value = usage(gpu.busy);
    let plot = if area.height == 1 {
        inline_plot(frame, area, &device, &value, style, inline_label_width)
    } else {
        let (heading, plot) = super::top(area, 1);
        let name = format!("{device}  ");
        let mut label = super::measurement(&name, &value, style);
        sensors(
            &mut label,
            usize::from(heading.width),
            gpu.temp_c.map(i64::from),
            gpu.power_mw.map(watts),
        );
        let hint = if app.at_overview() { "[v]" } else { "" };
        super::title_line(frame, heading, label, hint);
        plot
    };
    percent_plot(frame, plot, app, metric, GPU.gradient(color));
}

pub(super) fn memory(frame: &mut Frame, area: Rect, gpu: Summary<'_>, color: bool, inline: bool) {
    let width = usize::from(area.width);
    let Some(memory) = gpu.memory else {
        frame.render_widget(Paragraph::new(Span::styled("GPU unavailable", MUTED)), area);
        return;
    };
    let name = safe(gpu.name);
    let mut label = memory_label(memory, width, GPU.style(color));
    if matches!(memory, Memory::Shared { used: None }) {
        let name_width = 2 + name.width();
        if !name.is_empty()
            && label.width() + name_width > width
            && "Shared RAM".len() + name_width <= width
        {
            label = Line::raw("Shared RAM");
        }
        label = label.style(MUTED);
    }
    if inline && let Some(mw) = gpu.power_mw {
        let power = format!("  {}", watts(mw));
        if label.width() + power.len() <= width {
            label.push_span(Span::styled(power, BOLD));
        }
    }
    let room = width.saturating_sub(label.width() + 2);
    if !name.is_empty() && (name.width() <= room || room >= 8) {
        let name = fit_name(&name, room);
        label
            .spans
            .push(Span::styled(format!("  {}", name.trim_end()), MUTED));
    }
    frame.render_widget(Paragraph::new(label), area);
}

fn sensor_lines(
    s: &super::super::gpu::Sensors,
    memory: Option<String>,
    width: usize,
) -> Vec<String> {
    let mut fields: Vec<_> = memory.into_iter().collect();
    let mut add = |label: &str, value: String| fields.push(format!("{label} {value}"));
    if let Some(v) = s.power_mw {
        add("Power", watts(v));
    }
    if let Some(v) = s.limit_mw {
        add("Limit", watts(v));
    }
    if let Some(t) = s.die {
        add("Avg", format!("{}°C", t.average_c));
        add("Hotspot", format!("{}°C", t.hotspot_c));
    } else if let Some(v) = s.temp_c {
        add("Temp", format!("{v}°C"));
    }
    if let Some(v) = s.fan0_percent {
        add("Fan", format!("{v}%"));
    }
    if let Some(v) = s.graphics_mhz {
        add("Core", format!("{v}MHz"));
    }
    if let Some(v) = s.memory_mhz {
        add("Mem", format!("{v}MHz"));
    }
    super::field_rows(fields, width)
}

// A single stable panel on g. Engine graphs and clients belong on v.
pub(super) fn dashboard(frame: &mut Frame, area: Rect, app: &App, gpu: Summary<'_>, color: bool) {
    let (heading, body) = super::top(area, 1);
    let (status, body) = super::top(body, 1);
    let (plot, facts) = super::top(body, body.height - 1);
    let width = usize::from(area.width);
    let tag = if gpu.count > 1 {
        format!("GPU {}", gpu.index)
    } else {
        "GPU".into()
    };
    let name = format!("{tag} · {}", safe(gpu.name));
    super::title(frame, heading, fit_name(&name, width).trim_end(), "", BOLD);
    let mut label = format!("GPU usage {}", usage(gpu.busy));
    for field in [
        gpu.temp_c.map(|n| format!("{n}°C")),
        gpu.power_mw.map(watts),
        gpu.clock.map(|n| format!("{n}MHz")),
    ]
    .into_iter()
    .flatten()
    {
        if label.width() + 2 + field.width() <= width {
            label.push_str("  ");
            label.push_str(&field);
        }
    }
    frame.render_widget(Paragraph::new(label), status);
    let metric = |counter| gpu.id.map(|id| Metric::Gpu(id, counter));
    percent_plot(frame, plot, app, metric(Counter::Busy), GPU.gradient(color));
    let Some(memory) = gpu.memory else {
        frame.render_widget(Paragraph::new("GPU unavailable").style(MUTED), facts);
        return;
    };
    let text = memory_label(memory, width, GPU.style(color));
    let start = text.width() + 2;
    frame.render_widget(Paragraph::new(text), facts);
    if matches!(memory, Memory::Dedicated { .. }) && start + 6 <= width {
        let trace = super::across(facts, start as u16, 0).2;
        history_plot(
            frame,
            trace,
            app,
            metric(Counter::Vram),
            GPU.gradient(color),
        );
    }
}

pub(super) fn render(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    offset: usize,
    color: bool,
) -> usize {
    let width = usize::from(area.width);
    let mut lines = Vec::new();
    match app.graphics() {
        Some(Reading::Devices(gpus)) if !gpus.is_empty() => {
            for (i, gpu) in gpus.iter().enumerate() {
                if i != 0 && area.height >= 6 {
                    lines.push((Line::default(), None));
                }
                let name = safe(&gpu.name);
                let name = if gpus.len() > 1 {
                    format!("{} {name}", i + 1)
                } else {
                    name
                };
                let metric = |counter| gpu.id.as_deref().map(|id| Metric::Gpu(id, counter));
                lines.push((
                    Line::styled(fit_name(&name, width).trim_end().to_owned(), BOLD),
                    None,
                ));
                let memory = memory_label(&gpu.memory, width, Style::default());
                let dedicated = matches!(gpu.memory, Memory::Dedicated { .. });
                let shared = (!dedicated).then(|| memory.to_string());
                lines.extend(
                    sensor_lines(&gpu.sensors, shared, width)
                        .into_iter()
                        .map(|line| (Line::raw(line), None)),
                );
                lines.push((
                    Line::raw(format!("GPU usage {}", usage(gpu.busy))),
                    metric(Counter::Busy),
                ));
                if dedicated {
                    lines.push((memory, metric(Counter::Vram)));
                }
                for engine in &gpu.engines {
                    lines.push((
                        Line::raw(format!("{} {}%", engine.name, engine.busy)),
                        metric(Counter::Engine(engine.name)),
                    ));
                }
                if !gpu.clients.is_empty() {
                    lines.push((Line::styled("    PID   SM   VRAM Name", MUTED), None));
                    for client in &gpu.clients {
                        let bytes = client
                            .bytes
                            .map_or_else(|| "—".into(), super::compact_bytes);
                        let prefix =
                            format!("{:>7} {:>4} {:>6}", client.pid, usage(client.sm), bytes);
                        let room = width.saturating_sub(prefix.width() + 1);
                        let name = fit_name(&safe(&client.name), room);
                        lines.push((Line::raw(format!("{prefix} {name}")), None));
                    }
                }
            }
        }
        Some(Reading::Devices(_)) => {
            lines.push((Line::styled("No supported GPU found", MUTED), None))
        }
        Some(Reading::Unavailable) => {
            lines.push((Line::styled("GPU data unavailable", MUTED), None))
        }
        None => lines.push((Line::styled("Reading GPU data…", MUTED), None)),
    }
    let height = usize::from(area.height);
    let end = lines.len().saturating_sub(height);
    let offset = offset.min(end);
    // Distribute only spare rows. Scrolling still advances by one logical line.
    let spare = height.saturating_sub(lines.len());
    let labels = lines
        .iter()
        .filter(|(_, metric)| metric.is_some())
        .map(|(line, _)| line.width());
    let plots = labels.clone().count();
    let longest = labels.max().unwrap_or(0);
    // Choose one style for every plot before distributing the remaining rows.
    let per_plot = spare.checked_div(plots).unwrap_or(0);
    let framed = per_plot >= 5 && longest + 4 <= width;
    let scaled = per_plot >= 4;
    let separate = scaled || (per_plot > 0 && longest + 5 > width);
    let minimum = if scaled { 4 + usize::from(framed) } else { 0 };
    let mut remaining = spare - minimum * plots;
    // Give utilization and VRAM twice the weight of individual engines.
    let weight = |metric: &Option<Metric<'_>>| match metric {
        Some(Metric::Gpu(_, Counter::Busy | Counter::Vram)) if scaled => 2,
        Some(_) => 1,
        None => 0,
    };
    let mut weights = lines.iter().map(|(_, m)| weight(m)).sum::<usize>();
    let mut y = area.y;
    for (line, metric) in lines.into_iter().skip(offset).take(height) {
        let extra = if metric.is_some() {
            let share = weight(&metric);
            let extra = (remaining * share).div_ceil(weights);
            weights -= share;
            remaining -= extra;
            (minimum + extra) as u16
        } else {
            0
        };
        let panel = Rect::new(area.x, y, area.width, extra + 1);
        let panel = if framed && metric.is_some() {
            super::desktop_panel(frame, panel)
        } else {
            panel
        };
        // Keep a common sparkline column for usage, VRAM and engines when possible.
        let start = (line.width() + 1).max(22.min(width.saturating_sub(4)));
        let label_y = if separate { y } else { y + extra };
        frame.render_widget(
            Paragraph::new(line),
            Rect::new(panel.x, label_y, panel.width, 1),
        );
        if let Some(metric) = metric {
            if separate {
                let plot = super::top(panel, 1).1;
                if scaled {
                    percent_plot(frame, plot, app, Some(metric), GPU.gradient(color));
                } else {
                    history_plot(frame, plot, app, Some(metric), GPU.gradient(color));
                }
            } else if width >= start + 4 {
                let plot = Rect::new(area.x + start as u16, y, (width - start) as u16, extra + 1);
                history_plot(frame, plot, app, Some(metric), GPU.gradient(color));
            }
        }
        y += 1 + extra;
    }
    end
}

fn usage(value: Option<u8>) -> String {
    value.map_or_else(|| "—".into(), |value| format!("{value}%"))
}

fn memory_label(memory: &Memory, width: usize, vram_style: Style) -> Line<'static> {
    const LABEL: &str = "VRAM ";
    let value = match *memory {
        Memory::Dedicated { used, total } => {
            let full = vram(used, total);
            if LABEL.len() + full.width() <= width {
                full
            } else {
                compact_vram(used, total)
            }
        }
        Memory::DedicatedUnknown => "—".into(),
        Memory::Shared { used: Some(bytes) } => {
            return Line::raw(format!("Shared RAM {}", super::compact_bytes(bytes)));
        }
        Memory::Shared { used: None } => return Line::raw("Shared system memory"),
    };
    Line::from(vec![Span::styled(LABEL, vram_style), Span::raw(value)])
}

fn vram(used: u64, total: u64) -> String {
    let (used, used_unit) = format_bytes_parts(used);
    let (total, total_unit) = format_bytes_parts(total);
    if used_unit == total_unit {
        format!("{used} / {total} {total_unit}")
    } else {
        format!("{used} {used_unit} / {total} {total_unit}")
    }
}

fn compact_vram(used: u64, total: u64) -> String {
    let (used, used_unit) = super::compact_parts(used);
    let (total, total_unit) = super::compact_parts(total);
    if used_unit == total_unit {
        format!("{used}/{total}{total_unit}")
    } else {
        format!("{used}{used_unit}/{total}{total_unit}")
    }
}
