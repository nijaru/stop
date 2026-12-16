use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use stop::model::{SystemMetrics, format_bytes_parts};
use unicode_width::UnicodeWidthStr;

use super::super::state::{App, HISTORY_SECS, Metric, Supplement};
use super::{BOLD, MUTED, across, compact_bytes, cpus, title, top};

const SCALE_WIDTH: u16 = 6;
const SUMMARY_WIDTH: u16 = 17;
const TRACK: char = '┄';
pub(super) const INLINE_LABEL_WIDTH: u16 = 12;

#[derive(Clone, Copy)]
pub(super) enum SystemChart {
    Cpu,
    Ram,
}

pub(super) fn expanded(frame: &mut Frame, area: Rect, app: &App, color: bool) {
    let (charts_area, readout) = top(area, area.height - 1);
    let plots = super::host::split(frame, charts_area, app.reading.as_ref().map(|r| &r.host));
    charts(frame, plots, app, color);
    let label = match app.reading.as_ref().and_then(|r| r.supplement.as_ref()) {
        Some(Supplement::Swap(Some(swap))) if swap.total == 0 => "Swap: none allocated".into(),
        Some(Supplement::Swap(Some(swap))) => {
            let label = format!("Swap {}", usage(swap.used, swap.total));
            if label.width() <= usize::from(area.width) {
                label
            } else {
                format!(
                    "Swap {} / {}",
                    compact_bytes(swap.used),
                    compact_bytes(swap.total)
                )
            }
        }
        Some(Supplement::Swap(None)) => "Swap unavailable".into(),
        _ => "Swap collecting…".into(),
    };
    frame.render_widget(Paragraph::new(Span::styled(label, BOLD)), readout);
}

pub(super) fn charts(frame: &mut Frame, area: Rect, app: &App, color: bool) {
    let (cpu, ram) = if area.width >= 64 {
        let (left, _, right) = across(area, (area.width - 2) / 2, 2);
        (left, right)
    } else {
        top(area, area.height / 2)
    };
    system(frame, cpu, app, SystemChart::Cpu, color, INLINE_LABEL_WIDTH);
    system(frame, ram, app, SystemChart::Ram, color, INLINE_LABEL_WIDTH);
}

pub(super) fn system(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    kind: SystemChart,
    color: bool,
    inline_label_width: u16,
) {
    chart(
        frame,
        area,
        app,
        gauge(app, kind),
        color,
        inline_label_width,
    );
}

/// Reserve a heading or an inline label, leaving the rest for the plot.
pub(super) fn labeled_plot(
    frame: &mut Frame,
    area: Rect,
    name: &str,
    value: &str,
    style: Style,
    inline_label_width: u16,
) -> Rect {
    if area.height == 1 {
        let (label, _, plot) = across(area, inline_label_width, 0);
        title(frame, label, &format!("{name} {value}"), "", style);
        plot
    } else {
        let (heading, plot) = top(area, 1);
        title(
            frame,
            heading,
            &format!("{name}  {value}"),
            &format!("{HISTORY_SECS}s → now"),
            style,
        );
        plot
    }
}

pub(super) fn desktop_system(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    kind: SystemChart,
    color: bool,
) {
    let gauge = gauge(app, kind);
    let (chart, stats) = top(area, area.height - 1);
    let (style, bright) = gauge.styles(color);
    let plot = labeled_plot(
        frame,
        chart,
        gauge.name,
        &percent(gauge.now),
        style.patch(BOLD),
        INLINE_LABEL_WIDTH,
    );
    let peaks = percent_plot(frame, plot, app, Some(gauge.metric), style, bright);
    match kind {
        SystemChart::Cpu => cpu_footer(
            frame,
            stats,
            app,
            peaks.into_iter().flatten().reduce(f32::max),
            color,
        ),
        SystemChart::Ram => {
            let label = gauge.ram.map_or_else(
                || "Memory unavailable".into(),
                |ram| usage(ram.memory_used_bytes, ram.memory_total_bytes),
            );
            frame.render_widget(Paragraph::new(Span::styled(label, MUTED)), stats);
        }
    }
}

fn cpu_footer(frame: &mut Frame, area: Rect, app: &App, peak: Option<f32>, color: bool) {
    // Reserve a fixed position even when the peak goes from a dash to 100%.
    const PEAK_WIDTH: u16 = 9; // "Pk 100.0%"
    let (tag, peak_area) = if let Some(reading) = &app.reading
        && area.width > PEAK_WIDTH + 1
        && let (peak_area, _, strip) = across(area, PEAK_WIDTH, 1)
        && cpus::strip(frame, strip, &reading.cpus, color)
    {
        ("Pk", peak_area)
    } else {
        ("Peak", area)
    };
    let caption = format!("{tag} {}", percent(peak));
    frame.render_widget(Paragraph::new(Span::styled(caption, MUTED)), peak_area);
}

fn gauge(app: &App, kind: SystemChart) -> Gauge<'_> {
    let reading = app.reading.as_ref().map(|r| &r.data.system);
    let memory = reading.filter(|m| m.memory_total_bytes > 0);
    match kind {
        SystemChart::Cpu => Gauge {
            name: "CPU",
            metric: Metric::Cpu,
            now: reading.and_then(|s| s.cpu_percent),
            ram: None,
            accent: Color::Cyan,
            highlight: Color::LightCyan,
        },
        SystemChart::Ram => Gauge {
            name: "RAM",
            metric: Metric::Ram,
            now: memory.map(|m| m.memory_used_percent),
            ram: memory,
            accent: Color::Magenta,
            highlight: Color::LightMagenta,
        },
    }
}

struct Gauge<'a> {
    name: &'static str,
    metric: Metric<'a>,
    now: Option<f32>,
    ram: Option<&'a SystemMetrics>,
    accent: Color,
    highlight: Color,
}

impl Gauge<'_> {
    fn styles(&self, color: bool) -> (Style, Style) {
        let style = |accent| {
            if color {
                Style::new().fg(accent)
            } else {
                Style::new()
            }
        };
        (style(self.accent), style(self.highlight))
    }
}

fn chart(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    gauge: Gauge<'_>,
    color: bool,
    inline_label_width: u16,
) {
    let (style, bright) = gauge.styles(color);
    let Gauge {
        name,
        metric,
        now,
        ram,
        ..
    } = gauge;
    let now = now.filter(|v| v.is_finite());
    if area.height == 1 {
        let plot = labeled_plot(
            frame,
            area,
            name,
            &percent(now),
            style.patch(BOLD),
            inline_label_width,
        );
        percent_plot(frame, plot, app, Some(metric), style, bright);
        return;
    }
    let window = format!("{HISTORY_SECS}s");
    let timeline = format!("{window} → now");

    // Leave at least 30 plot columns (60 dots after the scale) before using a
    // separate readout. It takes width, not rows from the process table.
    let with_summary = area.height >= 7 && area.width >= SCALE_WIDTH + 30 + 1 + SUMMARY_WIDTH;
    let (panel, divider, summary) = if with_summary {
        across(area, area.width - SUMMARY_WIDTH - 1, 1)
    } else {
        across(area, area.width, 0)
    };
    let (heading, graph) = top(panel, 1);
    if with_summary {
        panel_title(frame, heading, name, &timeline, style);
    } else {
        let mut label = format!(
            "{name}  {}",
            if let Some(ram) = ram {
                usage(ram.memory_used_bytes, ram.memory_total_bytes)
            } else {
                percent(now)
            }
        );
        let width = usize::from(heading.width);
        if ram.is_some()
            && let Some(now) = now
        {
            let utilization = format!("  {now:.0}%");
            if label.width() + utilization.width() + timeline.width() < width {
                label.push_str(&utilization);
            }
        }
        let suffix = if label.width() + timeline.width() < width {
            &timeline
        } else {
            &window
        };
        title(frame, heading, &label, suffix, style.patch(BOLD));
    }

    let peaks = percent_plot(frame, graph, app, Some(metric), style, bright);
    if with_summary {
        let peak = peaks.iter().flatten().copied().reduce(f32::max);
        readout(frame, divider, summary, now, peak, ram, style);
    }
}

pub(super) fn percent_plot(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    metric: Option<Metric<'_>>,
    accent: Style,
    highlight: Style,
) -> Vec<Option<f32>> {
    let scaled = area.height >= 4;
    let (axis, _, plot) = across(area, if scaled { SCALE_WIDTH } else { 0 }, 0);
    let bins = (usize::from(plot.width) * 2).min(HISTORY_SECS);
    let peaks = metric.map_or_else(|| vec![None; bins], |metric| app.peaks(metric, bins));
    paint(frame, plot, &peaks, accent, highlight, scaled);
    if scaled {
        scale(frame, axis);
    }
    peaks
}

fn percent(value: Option<f32>) -> String {
    value
        .filter(|v| v.is_finite())
        .map_or_else(|| "—".into(), |v| format!("{v:.1}%"))
}

fn usage(used: u64, total: u64) -> String {
    let (used, used_unit) = format_bytes_parts(used);
    let (total, total_unit) = format_bytes_parts(total);
    if used_unit == total_unit {
        format!("{used} / {total} {total_unit}")
    } else {
        format!("{used} {used_unit} / {total} {total_unit}")
    }
}

fn panel_title(frame: &mut Frame, area: Rect, name: &str, window: &str, style: Style) {
    let rule = "─".repeat(usize::from(area.width) - name.width() - window.width() - 3);
    let line = Line::from(vec![
        Span::styled(name, style.patch(BOLD)),
        Span::styled(format!(" {rule} {window} "), MUTED),
    ]);
    frame.render_widget(Paragraph::new(line), area);
}

fn scale(frame: &mut Frame, axis: Rect) {
    let buf = frame.buffer_mut();
    for row in 0..axis.height {
        let label = match row {
            0 => "100% ┤",
            row if row == axis.height / 2 => " 50% ┤",
            row if row == axis.height - 1 => "  0% ┤",
            _ => "     │",
        };
        buf.set_string(axis.x, axis.y + row, label, MUTED);
    }
}

fn quantize(percent: f32, steps: usize) -> usize {
    (percent.clamp(0.0, 100.0) * steps as f32 / 100.0).round() as usize
}

// Stretch the sampled bins across the available dots without inventing
// gaps on plots wider than the history. Zero marks the baseline; None does not.
fn columns(
    peaks: &[Option<f32>],
    width: usize,
    height: usize,
) -> impl Iterator<Item = (usize, usize)> + '_ {
    let level = move |dot: usize| {
        peaks[dot * peaks.len() / (width * 2)].map_or(0, |v| quantize(v, height * 4).max(1))
    };
    (0..width).map(move |x| (level(x * 2), level(x * 2 + 1)))
}

pub(super) fn sparkline(app: &App, metric: Metric<'_>, width: usize, minimum_scale: f32) -> String {
    let mut values = app.peaks(metric, (width * 2).min(HISTORY_SECS));
    let scale = values
        .iter()
        .flatten()
        .copied()
        .fold(minimum_scale, f32::max);
    for value in values.iter_mut().flatten() {
        *value = *value / scale * 100.0;
    }
    columns(&values, width, 1)
        .map(|(left, right)| {
            if left == 0 && right == 0 {
                TRACK
            } else {
                braille(left, right)
            }
        })
        .collect()
}

pub(super) fn paint(
    frame: &mut Frame,
    area: Rect,
    peaks: &[Option<f32>],
    accent: Style,
    highlight: Style,
    grid: bool,
) {
    let buf = frame.buffer_mut();
    let width = usize::from(area.width);
    let height = usize::from(area.height);
    for (x, (left, right)) in columns(peaks, width, height).enumerate() {
        let peak = left.max(right);
        for row in 0..height {
            let base = 4 * (height - row - 1);
            let left = left.saturating_sub(base).min(4);
            let right = right.saturating_sub(base).min(4);
            let cell = &mut buf[(area.x + x as u16, area.y + row as u16)];
            if left != 0 || right != 0 {
                let top = base + left.max(right);
                // Trace the top edge against a quieter fill on deep plots.
                let style = if height >= 4 && accent.fg.is_some() {
                    if base + 4 >= peak {
                        highlight
                    } else if top * 2 <= peak {
                        accent.patch(MUTED)
                    } else {
                        accent
                    }
                } else if top * 3 >= height * 8 {
                    highlight
                } else {
                    accent
                };
                cell.set_char(braille(left, right)).set_style(style);
            } else if row == height - 1 {
                cell.set_char(TRACK).set_style(MUTED);
            } else if grid && row == height / 2 && x.is_multiple_of(2) {
                cell.set_char('·').set_style(MUTED);
            }
        }
    }
}

fn braille(left: usize, right: usize) -> char {
    // Unicode's Braille code point encodes an eight-bit dot mask. Each half
    // fills upward from the bottom dots, numbered 7 and 8.
    let mask = [0, 0x40, 0x44, 0x46, 0x47][left] | [0, 0x80, 0xa0, 0xb0, 0xb8][right];
    char::from_u32(0x2800 + mask).expect("eight-dot Braille mask")
}

fn readout(
    frame: &mut Frame,
    divider: Rect,
    area: Rect,
    now: Option<f32>,
    peak: Option<f32>,
    ram: Option<&SystemMetrics>,
    accent: Style,
) {
    let buf = frame.buffer_mut();
    for row in 0..divider.height {
        buf[(divider.x, divider.y + row)]
            .set_char(if row == 0 { '┬' } else { '│' })
            .set_style(MUTED);
    }
    buf.set_string(area.x, area.y, "─".repeat(usize::from(area.width)), MUTED);
    let (_, area) = top(area, 1);
    let width = usize::from(area.width) - 1;
    let filled = now.map_or(0, |v| quantize(v, width));
    let meter = Line::from(vec![
        Span::styled("━".repeat(filled), accent),
        Span::styled(TRACK.to_string().repeat(width - filled), MUTED),
    ]);
    let mut lines = vec![
        Line::styled("Now", MUTED),
        Line::styled(percent(now), accent.patch(BOLD)),
        meter,
        Line::raw(format!("Peak {}", percent(peak))),
    ];
    if let Some(ram) = ram {
        let (used, used_unit) = format_bytes_parts(ram.memory_used_bytes);
        let (total, total_unit) = format_bytes_parts(ram.memory_total_bytes);
        lines.push(Line::raw(format!("{used} {used_unit} used")));
        lines.push(Line::styled(format!("{total} {total_unit} total"), MUTED));
    }
    frame.render_widget(
        Paragraph::new(lines),
        Rect::new(area.x + 1, area.y, area.width - 1, area.height),
    );
}
