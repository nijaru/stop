use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::Paragraph;
use stop::model::format_bytes_parts;
use stop::output::safe;
use unicode_width::UnicodeWidthStr;

use super::super::gpu::{Gpu, Memory, Reading};
use super::super::state::App;
use super::{BOLD, MUTED, activity::fit_name, title};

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

pub(super) fn overview(frame: &mut Frame, area: Rect, summary: (usize, usize, &Gpu), color: bool) {
    let (index, count, gpu) = summary;
    let device = if count > 1 {
        format!("GPU {index}")
    } else {
        "GPU".into()
    };
    let busy = format!("{device} {}", usage(gpu.busy));
    let mut label = busy.clone();
    let width = usize::from(area.width) - 4; // room for the shortcut
    if let Memory::Dedicated { used, total } = gpu.memory {
        let exact = format!("{busy}  {}", vram(used, total));
        if exact.width() <= width {
            label = exact;
        } else {
            let compact = format!("{busy}  {}", compact_vram(used, total));
            if compact.width() <= width {
                label = compact;
            } else {
                let percent = u128::from(used) * 100 / u128::from(total);
                let tight = format!("{busy} VRAM {percent}%");
                if tight.width() <= width {
                    label = tight;
                }
            }
        }
    }
    let style = if color {
        Style::new().fg(Color::LightMagenta).patch(BOLD)
    } else {
        BOLD
    };
    title(frame, area, &label, "[v]", style);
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
