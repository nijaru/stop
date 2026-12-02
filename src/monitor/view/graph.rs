use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::Marker;
use ratatui::text::Span;
use ratatui::widgets::Paragraph;
use ratatui::widgets::canvas::{Canvas, Line};
use stop::model::{SystemMetrics, format_bytes_parts};
use unicode_width::UnicodeWidthStr;

use super::super::state::{App, HISTORY_SECS, Metric};
use super::{MUTED, across, title, top};

pub(super) fn charts(frame: &mut Frame, area: Rect, app: &App, color: bool) {
    let (cpu, ram) = if area.width >= 64 {
        let (left, _, right) = across(area, (area.width - 2) / 2, 2);
        (left, right)
    } else {
        top(area, area.height / 2)
    };
    chart(frame, cpu, app, Metric::Cpu, color);
    chart(frame, ram, app, Metric::Ram, color);
}

fn chart(frame: &mut Frame, area: Rect, app: &App, metric: Metric, color: bool) {
    let system = app.reading.as_ref().map(|r| &r.data.system);
    let window = format!("{HISTORY_SECS}s");
    let full_window = format!("{window} → now");
    let (mut label, accent) = match metric {
        Metric::Cpu => (
            format!("CPU  {}", percent(system.and_then(|m| m.cpu_percent), 1)),
            Color::Cyan,
        ),
        Metric::Ram => (format!("RAM  {}", ram_usage(system)), Color::Magenta),
    };
    let width = usize::from(area.width);
    if let Some(memory) = system.filter(|m| m.memory_total_bytes > 0)
        && matches!(metric, Metric::Ram)
    {
        let utilization = format!("  {}", percent(Some(memory.memory_used_percent), 0));
        if label.width() + utilization.width() + full_window.width() < width {
            label.push_str(&utilization);
        }
    }
    let suffix = if label.width() + full_window.width() < width {
        &full_window
    } else {
        &window
    };
    let accent = if color { accent } else { Color::Reset };
    let style = Style::new().fg(accent);
    let (heading, graph) = top(area, 1);
    title(
        frame,
        heading,
        &label,
        suffix,
        style.add_modifier(Modifier::BOLD),
    );

    if graph.height == 1 {
        let width = usize::from(graph.width);
        let peaks = app.peaks(metric, width.min(HISTORY_SECS));
        let line: String = (0..width)
            .map(|x| spark(peaks[x * peaks.len() / width]))
            .collect();
        frame.render_widget(Paragraph::new(Span::styled(line, style)), graph);
    } else {
        let scaled = graph.height >= 5;
        let (axis, _, plot) = across(graph, if scaled { 6 } else { 0 }, 0);
        let peaks = app.peaks(metric, (usize::from(plot.width) * 2).min(HISTORY_SECS));
        trace(frame, plot, &peaks, accent);
        if scaled {
            scale(frame, axis, plot);
        }
    }
}

fn percent(value: Option<f32>, precision: usize) -> String {
    value
        .filter(|v| v.is_finite())
        .map_or_else(|| "—".into(), |v| format!("{v:.precision$}%"))
}

fn ram_usage(system: Option<&SystemMetrics>) -> String {
    let Some(system) = system.filter(|m| m.memory_total_bytes > 0) else {
        return "—".into();
    };
    let (used, used_unit) = format_bytes_parts(system.memory_used_bytes);
    let (total, total_unit) = format_bytes_parts(system.memory_total_bytes);
    if used_unit == total_unit {
        format!("{used} / {total} {total_unit}")
    } else {
        format!("{used} {used_unit} / {total} {total_unit}")
    }
}

fn spark(peak: Option<f32>) -> char {
    // A measured zero is a dot; an empty bucket is a space.
    const LEVELS: [char; 9] = ['·', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    peak.map_or(' ', |v| {
        LEVELS[(v.clamp(0.0, 100.0) * 0.08).round() as usize]
    })
}

fn trace(frame: &mut Frame, area: Rect, peaks: &[Option<f32>], color: Color) {
    let canvas = Canvas::default()
        .marker(Marker::Braille)
        .x_bounds([0.0, (peaks.len() - 1) as f64])
        .y_bounds([0.0, 100.0])
        .paint(|ctx| {
            let mut previous = None;
            for (i, peak) in peaks.iter().enumerate() {
                let Some(peak) = peak else {
                    previous = None;
                    continue;
                };
                let x = i as f64;
                let y = f64::from(peak.clamp(0.0, 100.0));
                // Coincident endpoints still paint a dot for an isolated reading.
                let (x0, y0) = previous.unwrap_or((x, y));
                ctx.draw(&Line::new(x0, y0, x, y, color));
                previous = Some((x, y));
            }
        });
    frame.render_widget(canvas, area);
}

fn scale(frame: &mut Frame, axis: Rect, plot: Rect) {
    let buf = frame.buffer_mut();
    let middle = axis.height / 2;
    for row in 0..axis.height {
        let mark = match row {
            0 => "100% ┤",
            row if row == middle => " 50% ┤",
            row if row == axis.height - 1 => "  0% ┤",
            _ => "     │",
        };
        buf.set_string(axis.x, axis.y + row, mark, MUTED);
    }
    // The guide is spare and never touches a cell already used by the trace.
    for x in (plot.left()..plot.right()).step_by(2) {
        let cell = &mut buf[(x, plot.y + middle)];
        if cell.symbol() == " " {
            cell.set_char('·').set_style(MUTED);
        }
    }
}
