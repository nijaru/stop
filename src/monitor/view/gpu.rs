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
    graph::{INLINE_LABEL_WIDTH, history_plot, labeled_plot, percent_plot},
    palette::GPU,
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
    Some(Summary {
        index: index + 1,
        count: gpus.len(),
        id: device.id.as_deref(),
        name: &device.name,
        busy: current.then_some(device.busy).flatten(),
        memory: current.then_some(&device.memory),
        power_mw: current.then_some(device.sensors.power_mw).flatten(),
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
    let plot = labeled_plot(frame, area, &device, &value, style, inline_label_width);
    percent_plot(frame, plot, app, metric, GPU.gradient(color));
}

pub(super) fn memory(frame: &mut Frame, area: Rect, gpu: Summary<'_>, color: bool) {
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
    if let Some(mw) = gpu.power_mw {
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

fn watts(mw: u32) -> String {
    match mw {
        1..=9 => "<0.01W".into(),
        10..=999 => format!("{:.2}W", f64::from(mw) / 1000.0),
        _ => format!("{:.1}W", f64::from(mw) / 1000.0),
    }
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
    if let Some(v) = s.temp_c {
        add("Temp", format!("{v}°C"));
    }
    if let Some(v) = s.fan0_percent {
        add("Fan", format!("{v}%"));
    }
    if let Some(v) = s.graphics_mhz {
        add("Core", format!("{v} MHz"));
    }
    if let Some(v) = s.memory_mhz {
        add("Mem", format!("{v} MHz"));
    }
    super::field_rows(fields, width)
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
                let name = if app.graphs() && i == 0 {
                    format!("GPU · {name}")
                } else {
                    name
                };
                lines.push((
                    Line::styled(fit_name(&name, width).trim_end().to_owned(), BOLD),
                    None,
                ));
                let mut usage_label = format!("GPU usage {}", usage(gpu.busy));
                if app.graphs()
                    && let Some(mw) = gpu.sensors.power_mw
                {
                    usage_label.push_str(&format!("  {}", watts(mw)));
                }
                let busy = (Line::raw(usage_label), metric(Counter::Busy));
                let memory = memory_label(&gpu.memory, width, Style::default());
                let dedicated = matches!(gpu.memory, Memory::Dedicated { .. });
                if !app.graphs() {
                    let shared = (!dedicated).then(|| memory.to_string());
                    lines.extend(
                        sensor_lines(&gpu.sensors, shared, width)
                            .into_iter()
                            .map(|line| (Line::raw(line), None)),
                    );
                } else if !dedicated {
                    lines.push((memory.clone(), None));
                }
                lines.push(busy);
                if dedicated {
                    lines.push((memory, metric(Counter::Vram)));
                }
                if !app.graphs() && !gpu.clients.is_empty() {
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
                for engine in &gpu.engines {
                    lines.push((
                        Line::raw(format!("{} {}%", engine.name, engine.busy)),
                        metric(Counter::Engine(engine.name)),
                    ));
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
    // The embedded panel cannot scroll. Show the busiest device rather than
    // cutting off a device or losing the last trace during a collection gap.
    if app.graphs()
        && (end > 0
            || !matches!(app.graphics(), Some(Reading::Devices(devices)) if !devices.is_empty()))
        && let Some(device) = busiest(app)
    {
        let (plot, facts) = super::top(area, area.height - 1);
        overview(frame, plot, app, device, color, INLINE_LABEL_WIDTH);
        memory(frame, facts, device, color);
        return 0;
    }
    let offset = offset.min(end);
    // Distribute only spare rows. Scrolling still advances by one logical line.
    let mut spare = height.saturating_sub(lines.len());
    let mut plots = lines.iter().filter(|(_, metric)| metric.is_some()).count();
    // Pick one layout for the whole panel. A remainder row must not
    // switch just the last engine to a full-width chart or add an axis.
    let scaled = plots > 0 && spare >= 4 * plots;
    let framed = !app.graphs()
        && scaled
        && spare >= 5 * plots
        && lines
            .iter()
            .all(|(line, metric)| metric.is_none() || line.width() + 4 <= width);
    let separate = scaled
        || (spare >= plots
            && lines
                .iter()
                .any(|(line, metric)| metric.is_some() && line.width() + 5 > width));
    let mut y = area.y;
    for (line, metric) in lines.into_iter().skip(offset).take(height) {
        let extra = if metric.is_some() {
            let extra = spare / plots;
            spare -= extra;
            plots -= 1;
            extra as u16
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
