use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use stop::model::format_bytes_parts;
use stop::output::safe;
use unicode_width::UnicodeWidthStr;

use super::super::gpu::{Gpu, Memory, Reading};
use super::super::state::App;
use super::{BOLD, MUTED, activity::fit_name};

pub(super) fn busiest(app: &App) -> Option<(usize, usize, &Gpu)> {
    let Reading::Devices(gpus) = &app.reading.as_ref()?.graphics else {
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
    summary: (usize, usize, &Gpu),
    color: bool,
    detail: bool,
) {
    let (index, count, gpu) = summary;
    let device = if count > 1 {
        format!("GPU {index}")
    } else {
        "GPU".into()
    };
    const HINT: &str = "[v]";
    const MIN_METER: usize = 5;
    // Reserve four cells for the percentage so the meter does not shift at 10% or 100%.
    let busy = format!("{device} {:<4}", usage(gpu.busy));
    let room = usize::from(area.width).saturating_sub(busy.width() + HINT.len() + 1);
    let memory = match gpu.memory {
        Memory::Dedicated { used, total } if room > 1 => {
            let available = room - 1;
            let full = vram(used, total);
            let compact = compact_vram(used, total);
            // Shorten the units only if that makes room for a readable meter.
            let compact_fits_meter = compact.width() + MIN_METER < available;
            let full_fits_meter = full.width() + MIN_METER < available;
            if full.width() <= available
                && (gpu.busy.is_none() || full_fits_meter || !compact_fits_meter)
            {
                full
            } else if compact.width() <= available {
                compact
            } else {
                let percent = u128::from(used) * 100 / u128::from(total);
                let label = format!("VRAM {percent}%");
                if label.width() <= available {
                    label
                } else {
                    String::new()
                }
            }
        }
        _ => String::new(),
    };
    let style = if color {
        Style::new().fg(Color::LightMagenta).patch(BOLD)
    } else {
        BOLD
    };
    let meter_showed_memory = !memory.is_empty();
    let room = room.saturating_sub(memory.width() + usize::from(meter_showed_memory));
    let mut line = vec![Span::styled(busy, style)];
    if let Some(value) = gpu.busy.filter(|_| room > MIN_METER) {
        let width = room - 1;
        let filled = (width * usize::from(value) + 50) / 100;
        line.push(Span::raw(" "));
        line.push(Span::styled("█".repeat(filled), style));
        line.push(Span::styled("·".repeat(width - filled), MUTED));
    } else {
        line.push(Span::raw(" ".repeat(room)));
    }
    if !memory.is_empty() {
        line.push(Span::raw(" "));
        line.push(Span::raw(memory));
    }
    line.push(Span::raw(" "));
    line.push(Span::styled(HINT, MUTED));
    let (meter, detail_row) = if detail && area.height >= 2 {
        let (meter, detail) = super::top(area, 1);
        (meter, Some(detail))
    } else {
        (area, None)
    };
    frame.render_widget(Paragraph::new(Line::from(line)), meter);
    if let Some(row) = detail_row {
        // The meter line trades detail for width; the second line carries the
        // device name and whatever memory detail the meter could not show.
        let width = usize::from(row.width);
        let mut suffix = String::new();
        if !meter_showed_memory {
            let memory = match gpu.memory {
                Memory::Dedicated { used, total } => {
                    let full = vram(used, total);
                    if full.width() + 3 <= width {
                        full
                    } else {
                        compact_vram(used, total)
                    }
                }
                Memory::DedicatedUnknown => "VRAM —".into(),
                Memory::Shared => "shared system memory".into(),
            };
            // The " · " separator takes three columns; drop memory when it cannot fit.
            if memory.width() + 3 <= width {
                suffix = format!(" · {memory}");
            }
        }
        let name = if count > 1 {
            format!("GPU {index} {}", safe(&gpu.name))
        } else {
            safe(&gpu.name).to_owned()
        };
        let room = width.saturating_sub(suffix.width());
        let label = format!("{}{suffix}", fit_name(&name, room).trim_end());
        frame.render_widget(Paragraph::new(Line::raw(label)).style(MUTED), row);
    }
}

pub(super) fn render(frame: &mut Frame, area: Rect, app: &App, offset: usize) -> usize {
    let width = usize::from(area.width);
    let reading = app.reading.as_ref().map(|reading| &reading.graphics);
    let mut lines = Vec::new();
    match reading {
        Some(Reading::Devices(gpus)) if !gpus.is_empty() => {
            for (i, gpu) in gpus.iter().enumerate() {
                if i != 0 && area.height >= 6 {
                    lines.push(Line::default());
                }
                let name = safe(&gpu.name);
                let name = if gpus.len() > 1 {
                    format!("{} {name}", i + 1)
                } else {
                    name
                };
                lines.push(Line::styled(
                    fit_name(&name, width).trim_end().to_owned(),
                    BOLD,
                ));
                lines.push(Line::raw(format!("GPU usage {}", usage(gpu.busy))));
                let memory = match gpu.memory {
                    Memory::Dedicated { used, total } => {
                        let label = vram(used, total);
                        if label.width() <= width {
                            label
                        } else {
                            compact_vram(used, total)
                        }
                    }
                    Memory::DedicatedUnknown => "VRAM —".into(),
                    Memory::Shared => "Shared system memory".into(),
                };
                lines.push(Line::raw(memory));
            }
        }
        Some(Reading::Devices(_)) => lines.push(Line::styled("No supported GPU found", MUTED)),
        Some(Reading::Unavailable) => lines.push(Line::styled("GPU data unavailable", MUTED)),
        None => lines.push(Line::styled("Reading GPU data…", MUTED)),
    }
    let height = usize::from(area.height);
    let end = lines.len().saturating_sub(height);
    let offset = offset.min(end);
    frame.render_widget(
        Paragraph::new(
            lines
                .into_iter()
                .skip(offset)
                .take(height)
                .collect::<Vec<_>>(),
        ),
        area,
    );
    end
}

fn usage(value: Option<u8>) -> String {
    value.map_or_else(|| "—".into(), |value| format!("{value}%"))
}

fn vram(used: u64, total: u64) -> String {
    let (used, used_unit) = format_bytes_parts(used);
    let (total, total_unit) = format_bytes_parts(total);
    if used_unit == total_unit {
        format!("VRAM {used} / {total} {total_unit}")
    } else {
        format!("VRAM {used} {used_unit} / {total} {total_unit}")
    }
}

fn compact_vram(used: u64, total: u64) -> String {
    let (used, used_unit) = format_bytes_parts(used);
    let (total, total_unit) = format_bytes_parts(total);
    let used_suffix = used_unit.as_bytes()[0] as char;
    let total_suffix = total_unit.as_bytes()[0] as char;
    if used_unit == total_unit {
        format!("VRAM {used}/{total}{total_suffix}")
    } else {
        format!("VRAM {used}{used_suffix}/{total}{total_suffix}")
    }
}
