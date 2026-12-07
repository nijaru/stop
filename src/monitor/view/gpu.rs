use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use stop::model::format_bytes_parts;
use stop::output::safe;
use unicode_width::UnicodeWidthStr;

use super::super::gpu::{Counter, Gpu, Memory, Reading};
use super::super::state::{App, HISTORY_SECS, Metric};
use super::{
    BOLD, MUTED, across,
    activity::fit_name,
    graph::{INLINE_LABEL_WIDTH, percent_plot},
    title, top,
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

pub(super) fn busiest(app: &App) -> Option<(usize, usize, &Gpu)> {
    let Reading::Devices(gpus) = app.graphics()? else {
        return None;
    };
    // A reading of zero is stronger evidence than an unavailable counter.
    let (index, device) = gpus.iter().enumerate().max_by_key(|(index, gpu)| {
        (
            gpu.busy,
            matches!(gpu.memory, Memory::Dedicated { .. }),
            std::cmp::Reverse(*index),
        )
    })?;
    Some((index + 1, gpus.len(), device))
}

pub(super) fn overview(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    summary: (usize, usize, &Gpu),
    color: bool,
    inline_label_width: u16,
) {
    let (index, count, gpu) = summary;
    let device = if count > 1 {
        format!("GPU {index}")
    } else {
        "GPU".into()
    };
    let accent = accent(color);
    let label_style = accent.patch(BOLD);
    let metric = gpu.id.as_deref().map(|id| Metric::Gpu(id, Counter::Busy));
    let value = usage(gpu.busy);
    let plot = if area.height == 1 {
        let (label, _, plot) = across(area, inline_label_width, 0);
        title(frame, label, &format!("{device} {value}"), "", label_style);
        plot
    } else {
        let (heading, plot) = top(area, 1);
        title(
            frame,
            heading,
            &format!("{device}  {value}"),
            &format!("{HISTORY_SECS}s → now"),
            label_style,
        );
        plot
    };
    percent_plot(frame, plot, app, metric, accent, label_style);
}

pub(super) fn memory(frame: &mut Frame, area: Rect, gpu: &Gpu, color: bool) {
    let width = usize::from(area.width);
    let name = safe(&gpu.name);
    let mut label = memory_label(&gpu.memory, width, accent(color));
    if matches!(gpu.memory, Memory::Shared) {
        let name_width = 2 + name.width();
        if !name.is_empty()
            && label.width() + name_width > width
            && "Shared RAM".len() + name_width <= width
        {
            label = Line::raw("Shared RAM");
        }
        label = label.style(MUTED);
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
                lines.push((Line::styled(fit_name(&name, width), BOLD), None));
                lines.push((
                    Line::raw(format!("GPU usage {}", usage(gpu.busy))),
                    metric(Counter::Busy),
                ));
                lines.push((
                    memory_label(&gpu.memory, width, Style::default()),
                    match gpu.memory {
                        Memory::Dedicated { .. } => metric(Counter::Vram),
                        _ => None,
                    },
                ));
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
    let offset = offset.min(end);
    let accent = accent(color);
    for ((line, metric), y) in lines.into_iter().skip(offset).zip(area.y..area.bottom()) {
        // Keep a common sparkline column for usage, VRAM and engines when possible.
        let start = (line.width() + 1).max(22.min(width.saturating_sub(4)));
        frame.render_widget(Paragraph::new(line), Rect::new(area.x, y, area.width, 1));
        if let Some(metric) = metric
            && width >= start + 4
        {
            let plot = Rect::new(area.x + start as u16, y, (width - start) as u16, 1);
            percent_plot(frame, plot, app, Some(metric), accent, accent.patch(BOLD));
        }
    }
    end
}

fn accent(color: bool) -> Style {
    if color {
        Style::new().fg(Color::LightGreen)
    } else {
        Style::new()
    }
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
        Memory::Shared => return Line::raw("Shared system memory"),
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
    let (used, used_unit) = format_bytes_parts(used);
    let (total, total_unit) = format_bytes_parts(total);
    let used_suffix = used_unit.as_bytes()[0] as char;
    let total_suffix = total_unit.as_bytes()[0] as char;
    if used_unit == total_unit {
        format!("{used}/{total}{total_suffix}")
    } else {
        format!("{used}{used_suffix}/{total}{total_suffix}")
    }
}
