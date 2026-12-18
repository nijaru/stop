use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use stop::model::{SystemMetrics, format_bytes_parts};
use unicode_width::UnicodeWidthStr;

use super::super::state::{App, History, Metric};
use super::{BOLD, MUTED, across, compact_bytes, cpus, measurement, palette, title_line, top};

const SCALE_WIDTH: u16 = 6;
pub(super) const INLINE_LABEL_WIDTH: u16 = 12;

#[derive(Clone, Copy)]
pub(super) enum SystemChart {
    Cpu,
    Ram,
}

pub(super) fn expanded(frame: &mut Frame, area: Rect, app: &App, color: bool) {
    let host = app.reading.as_ref().map(|r| &r.host);
    if area.width >= 74
        && area.height >= 22
        && let Some(reading) = app.reading.as_ref().filter(|r| !r.cpus().is_empty())
    {
        let area = super::host::split(frame, area, host);
        let width = (area.width - 2) / 2;
        let gpu = super::gpu::busiest(app);
        let core_width = if gpu.is_some() { width } else { area.width };
        let lower = cpus::dashboard_height(core_width, area.height, reading.cpus().len());
        let (upper, lower) = top(area, area.height - lower);
        let (cpu, _, ram) = across(upper, width, 2);
        let cpu = super::desktop_panel(frame, cpu);
        let ram = super::desktop_panel(frame, ram);
        let ram = memory_section(frame, ram, app, color);
        system(
            frame,
            cpu,
            app,
            SystemChart::Cpu,
            color,
            INLINE_LABEL_WIDTH,
            false,
        );
        system(
            frame,
            ram,
            app,
            SystemChart::Ram,
            color,
            INLINE_LABEL_WIDTH,
            false,
        );

        let cores = if let Some(gpu) = gpu {
            let (cores, _, graphics) = across(lower, width, 2);
            let graphics = super::desktop_panel(frame, graphics);
            super::gpu::dashboard(frame, graphics, app, gpu, color);
            cores
        } else {
            lower
        };
        let cores = super::desktop_panel(frame, cores);
        cpus::dashboard(frame, cores, app, reading.cpus(), color);
        return;
    }
    let plots = super::host::split(frame, area, host);
    charts(frame, plots, app, color);
}

// Put each readout immediately above its trace. Keep the same time axis as RAM
// and give unused trace space back to the main plot, not to blank rows.
fn memory_section(frame: &mut Frame, area: Rect, app: &App, color: bool) -> Rect {
    let headings = if area.height >= 5 { 2 } else { 1 };
    let budget = area.height.saturating_sub(headings + 5).min(6);
    let bins = usize::from(area.width - SCALE_WIDTH) * 2;
    let trace = |metric| {
        if budget == 0 {
            return Vec::new();
        }
        let points = app.peaks(metric, bins);
        if points.iter().any(Option::is_some) {
            points
        } else {
            Vec::new()
        }
    };
    let swap = trace(Metric::Swap);
    let cache = trace(Metric::Cache);
    let count = u16::from(!swap.is_empty()) + u16::from(!cache.is_empty());
    let height = (budget / count.max(1)).min(3);
    let (main, section) = top(area, area.height - headings - height * count);
    let (readout, rest) = top(section, 1);
    swap_label(frame, readout, app, color);
    let (swap_plot, rest) = top(rest, if swap.is_empty() { 0 } else { height });
    if swap_plot.height > 0 {
        paint(
            frame,
            across(swap_plot, SCALE_WIDTH, 0).2,
            &swap,
            palette::swap(color),
        );
    }
    if headings == 2 {
        let (facts, cache_plot) = top(rest, 1);
        memory_line(frame, facts, app, false, color);
        if cache_plot.height > 0 {
            paint(
                frame,
                across(cache_plot, SCALE_WIDTH, 0).2,
                &cache,
                palette::cache(color),
            );
        }
    }
    main
}

fn swap_label(frame: &mut Frame, area: Rect, app: &App, color: bool) {
    let label = match app.reading.as_ref().map(|r| &r.memory.swap) {
        Some(Some(swap)) if swap.total == 0 => "Swap: none allocated".into(),
        Some(Some(swap)) => {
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
        Some(None) => "Swap unavailable".into(),
        _ => "Swap collecting…".into(),
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            label,
            palette::swap(color).at(1., 0.).patch(BOLD),
        )),
        area,
    );
}

fn memory_footer(frame: &mut Frame, area: Rect, app: &App, color: bool, budget: u16) -> Rect {
    memory_traces(frame, area, app, color, budget, |area, rows| {
        let (main, traces) = top(area, area.height - rows);
        (traces, main)
    })
}

const CACHE_LABEL: &str = "Cache";

/// Keep a trace through missing samples until its last observation ages out.
pub(super) fn memory_traces(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    color: bool,
    budget: u16,
    split: impl FnOnce(Rect, u16) -> (Rect, Rect),
) -> Rect {
    if budget == 0 {
        return area;
    }
    let bins = usize::from(area.width.saturating_sub(SCALE_WIDTH)) * 2;
    let traces = [
        ("Swap", Metric::Swap, palette::swap(color)),
        (CACHE_LABEL, Metric::Cache, palette::cache(color)),
    ]
    .map(|(name, metric, accent)| (name, app.peaks(metric, bins), accent));
    let visible = traces
        .iter()
        .filter(|(_, points, _)| points.iter().any(Option::is_some))
        .take(usize::from(budget));
    let count = visible.clone().count() as u16;
    if count == 0 {
        return area;
    }
    let height = (budget / count).min(3);
    let (mut rest, main) = split(area, height * count);
    for &(name, ref points, accent) in visible {
        let (trace, next) = top(rest, height);
        rest = next;
        let (label, _, plot) = across(trace, SCALE_WIDTH, 0);
        frame.render_widget(
            Paragraph::new(Span::styled(name, accent.at(1., 0.))),
            top(label, height - 1).1,
        );
        paint(frame, plot, points, accent);
    }
    main
}

pub(super) fn memory_line(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    include_swap: bool,
    color: bool,
) {
    let Some(reading) = &app.reading else { return };
    let memory = &reading.memory;
    let (first, short) = if cfg!(target_os = "macos") {
        ("Free", "Fr")
    } else {
        ("Avail", "Av")
    };
    let width = usize::from(area.width);
    let value = |bytes: Option<u64>| bytes.map_or_else(|| "—".into(), compact_bytes);
    let swap = match &memory.swap {
        Some(s) if s.total == 0 => "off".into(),
        other => value(other.as_ref().map(|s| s.used)),
    };
    let values = [value(memory.available), value(memory.cached), swap];
    let count = if include_swap { 3 } else { 2 };
    // Reserve five cells per value (99.9G or 1023M) so a changing
    // reading never displaces another metric or moves its label.
    let required = |labels: &[&str; 3]| {
        labels[..count]
            .iter()
            .map(|label| label.len() + 1 + 5)
            .sum::<usize>()
            + count
            - 1
    };
    let labels = [
        [first, CACHE_LABEL, "Swap"],
        [short, CACHE_LABEL, "Swap"],
        [short, CACHE_LABEL, "Sw"],
    ]
    .into_iter()
    .find(|labels| required(labels) <= width)
    .unwrap_or([short, "Cch", "Sw"]);
    let gap = if required(&labels) + count - 1 <= width {
        "  "
    } else {
        " "
    };
    let mut line = Line::default();
    // On the graphs page this row titles the cache trace below it.
    let order = if include_swap { [0, 1, 2] } else { [1, 0, 2] };
    for (position, i) in order.into_iter().take(count).enumerate() {
        let value = &values[i];
        if position > 0 {
            line.push_span(gap);
        }
        let style = match i {
            1 => palette::cache(color).at(1., 0.),
            2 => palette::swap(color).at(1., 0.),
            _ => MUTED,
        };
        line.push_span(Span::styled(format!("{} ", labels[i]), style));
        line.push_span(format!("{value:<5}"));
    }
    if let Some(pressure) = memory.pressure_avg10
        && line.width() + " PSI10 100.0%".len() <= width
    {
        line.push_span(Span::styled(" PSI10 ", MUTED));
        line.push_span(format!("{pressure:.1}%"));
    }
    let rates = memory.swap_rates;
    if [rates.incoming, rates.outgoing]
        .into_iter()
        .flatten()
        .any(|v| v > 0.)
    {
        let rate = |v: Option<f64>| {
            v.map_or_else(
                || "—".into(),
                |v| format!("{}/s", compact_bytes(v.round() as u64)),
            )
        };
        let label = if include_swap { " In " } else { " Swap in " };
        let detail = format!("{} Out {}", rate(rates.incoming), rate(rates.outgoing));
        if line.width() + label.len() + detail.chars().count() <= width {
            line.push_span(Span::styled(label, palette::swap(color).at(1., 0.)));
            line.push_span(detail);
        }
    }
    frame.render_widget(Paragraph::new(line), area);
}

fn charts(frame: &mut Frame, area: Rect, app: &App, color: bool) {
    // Terminal cells are roughly twice as tall as they are wide.
    let side_by_side = area.width >= 64 && area.width / 2 >= area.height;
    let (cpu, ram) = if side_by_side {
        let (left, _, right) = across(area, (area.width - 2) / 2, 2);
        (left, right)
    } else {
        top(area, area.height / 2)
    };
    // On an odd split, frame both plots or neither.
    let (cpu, ram) = if super::fits_graph_panel(cpu) {
        (
            super::desktop_panel(frame, cpu),
            super::desktop_panel(frame, ram),
        )
    } else {
        (cpu, ram)
    };
    let ram = memory_section(frame, ram, app, color);
    system(
        frame,
        cpu,
        app,
        SystemChart::Cpu,
        color,
        INLINE_LABEL_WIDTH,
        false,
    );
    system(
        frame,
        ram,
        app,
        SystemChart::Ram,
        color,
        INLINE_LABEL_WIDTH,
        false,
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
        title_line(
            frame,
            label,
            measurement(&format!("{name} "), value, style),
            "",
        );
        plot
    } else {
        let (heading, plot) = top(area, 1);
        title_line(
            frame,
            heading,
            measurement(&format!("{name}  "), value, style),
            "",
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
    let chart = if matches!(kind, SystemChart::Ram) {
        let budget = chart.height.saturating_sub(5).min(4);
        memory_footer(frame, chart, app, color, budget)
    } else {
        chart
    };
    let (heading, plot) = top(chart, 1);
    let style = gauge.accent.style(color);
    let peak = percent_plot(
        frame,
        plot,
        app,
        Some(gauge.metric),
        gauge.accent.gradient(color),
    )
    .into_iter()
    .flatten()
    .reduce(f32::max);
    let name = format!("{}  ", gauge.name);
    let now = percent(gauge.now);
    let mut label = measurement(&name, &now, style);
    match kind {
        SystemChart::Cpu => {
            if let Some(mw) = app.reading.as_ref().and_then(|r| r.cpu_sensors.cpu_mw) {
                label.push_span(format!("  {}", super::watts(mw)));
            }
            title_line(
                frame,
                heading,
                label,
                &format!("{}s → now", app.window_secs()),
            );
            cpu_footer(frame, stats, app, peak, color);
        }
        SystemChart::Ram => {
            if let Some(ram) = gauge.ram {
                let used = ram.memory_used_bytes;
                let total = ram.memory_total_bytes;
                let full = usage(used, total);
                let usage = if label.width() + 2 + full.len() <= usize::from(heading.width) {
                    full
                } else {
                    format!("{}/{}", compact_bytes(used), compact_bytes(total))
                };
                label.push_span(format!("  {usage}"));
            }
            title_line(frame, heading, label, "");
            memory_line(frame, stats, app, true, color);
        }
    }
}

fn cpu_footer(frame: &mut Frame, area: Rect, app: &App, peak: Option<f32>, color: bool) {
    // Reserve a fixed position even when the peak goes from a dash to 100%.
    const PEAK_WIDTH: u16 = 9; // "Pk 100.0%"
    let (tag, peak_area) = if let Some(reading) = &app.reading
        && area.width > PEAK_WIDTH + 1
        && let (peak_area, _, strip) = across(area, PEAK_WIDTH, 1)
        && cpus::strip(frame, strip, reading.cpus(), color)
    {
        ("Pk", peak_area)
    } else {
        ("Peak", area)
    };
    peak_label(frame, peak_area, tag, peak);
}

fn peak_label(frame: &mut Frame, peak_area: Rect, tag: &str, peak: Option<f32>) {
    let label = Line::from(vec![
        Span::styled(format!("{tag} "), MUTED),
        Span::raw(percent(peak)),
    ]);
    frame.render_widget(Paragraph::new(label), peak_area);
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
            accent: palette::CPU,
        },
        SystemChart::Ram => Gauge {
            name: "RAM",
            metric: Metric::Ram,
            now: memory.map(|m| m.memory_used_percent),
            ram: memory,
            accent: palette::RAM,
        },
    }
}

struct Gauge<'a> {
    name: &'static str,
    metric: Metric<'a>,
    now: Option<f32>,
    ram: Option<&'a SystemMetrics>,
    accent: palette::Accent,
}

pub(super) fn system(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    kind: SystemChart,
    color: bool,
    inline_label_width: u16,
    align_traces: bool,
) {
    let gauge = gauge(app, kind);
    let style = gauge.accent.style(color);
    let Gauge {
        name,
        metric,
        now,
        ram,
        ..
    } = gauge;
    let now = now.filter(|v| v.is_finite());
    if area.height == 1 {
        let plot = labeled_plot(frame, area, name, &percent(now), style, inline_label_width);
        percent_plot(frame, plot, app, Some(metric), gauge.accent.gradient(color));
        return;
    }
    // The compact overview and CPU detail already name the window in
    // their page heading. On g the CPU chart carries it for all panels.
    let timeline = if app.graphs() && matches!(kind, SystemChart::Cpu) {
        format!("{}s → now", app.window_secs())
    } else {
        String::new()
    };

    let (heading, graph) = top(area, 1);
    let graph = if align_traces && graph.height < 4 {
        across(graph, SCALE_WIDTH, 0).2
    } else {
        graph
    };
    let peaks = percent_plot(
        frame,
        graph,
        app,
        Some(metric),
        gauge.accent.gradient(color),
    );
    let mut value = ram.map_or_else(
        || percent(now),
        |ram| usage(ram.memory_used_bytes, ram.memory_total_bytes),
    );
    let label = format!("{name}  ");
    let room = usize::from(heading.width).saturating_sub(label.width() + timeline.width());
    if matches!(kind, SystemChart::Cpu)
        && app.cpu_offset().is_none()
        && let Some(s) = app.reading.as_ref().map(|r| &r.cpu_sensors)
    {
        let power = s
            .cpu_mw
            .map(super::watts)
            .or_else(|| s.package_w.map(|n| format!("{n:.1}W")));
        let temperature = s.die_c.or(s.package).map(|n| format!("{n}°C"));
        for item in [power, temperature].into_iter().flatten() {
            if value.width() + 2 + item.width() < room {
                value.push_str("  ");
                value.push_str(&item);
            }
        }
    }
    if ram.is_some()
        && let Some(now) = now
    {
        let utilization = format!("  {now:.0}%");
        if value.width() + utilization.width() < room {
            value.push_str(&utilization);
        }
    }
    let peak = peaks.into_iter().flatten().reduce(f32::max);
    let with_peak = format!("Peak {}  {timeline}", percent(peak));
    let suffix = if matches!(kind, SystemChart::Cpu)
        && peak > now
        && label.width() + value.width() + with_peak.trim_end().width() < usize::from(heading.width)
    {
        with_peak.trim_end()
    } else {
        &timeline
    };
    title_line(frame, heading, measurement(&label, &value, style), suffix);
}

pub(super) fn percent_plot(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    metric: Option<Metric<'_>>,
    gradient: palette::Gradient,
) -> Vec<Option<f32>> {
    let scaled = area.height >= 4;
    let (axis, _, plot) = across(area, if scaled { SCALE_WIDTH } else { 0 }, 0);
    if scaled {
        scale(frame, axis);
    }
    history_plot(frame, plot, app, metric, gradient)
}

pub(super) fn history_plot(
    frame: &mut Frame,
    plot: Rect,
    app: &App,
    metric: Option<Metric<'_>>,
    gradient: palette::Gradient,
) -> Vec<Option<f32>> {
    let bins = usize::from(plot.width) * 2;
    let peaks = metric.map_or_else(|| vec![None; bins], |metric| app.peaks(metric, bins));
    paint(frame, plot, &peaks, gradient);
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

fn scale(frame: &mut Frame, axis: Rect) {
    let buf = frame.buffer_mut();
    for (row, label) in [
        (0, "100%"),
        (axis.height / 2, " 50%"),
        (axis.height - 1, "  0%"),
    ] {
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

pub(super) fn sparkline(
    history: &History,
    window_secs: usize,
    metric: Metric<'_>,
    width: usize,
    minimum_scale: f32,
) -> String {
    sparkline_values(
        history.peaks(metric, width * 2, window_secs),
        width,
        minimum_scale,
    )
}

pub(super) fn sparkline_values(
    mut values: Vec<Option<f32>>,
    width: usize,
    minimum_scale: f32,
) -> String {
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
                ' '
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
    gradient: palette::Gradient,
) {
    let buf = frame.buffer_mut();
    let width = usize::from(area.width);
    let height = usize::from(area.height);
    for (x, (left, right)) in columns(peaks, width, height).enumerate() {
        let age = (width - 1 - x) as f32 / width.saturating_sub(1).max(1) as f32;
        for row in 0..height {
            let base = 4 * (height - row - 1);
            let left = left.saturating_sub(base).min(4);
            let right = right.saturating_sub(base).min(4);
            let cell = &mut buf[(area.x + x as u16, area.y + row as u16)];
            if left != 0 || right != 0 {
                let level = if height == 1 {
                    left.max(right) as f32 / 4.0
                } else {
                    (height - 1 - row) as f32 / (height - 1) as f32
                };
                cell.set_char(braille(left, right))
                    .set_style(gradient.at(level, age));
            }
        }
    }
}

#[test]
fn five_dot_swap_bar_matches_the_label_across_both_cells() {
    use ratatui::{Terminal, backend::TestBackend};

    let mut terminal = Terminal::new(TestBackend::new(2, 2)).unwrap();
    let swap = palette::swap(true);
    terminal
        .draw(|frame| {
            paint(frame, frame.area(), &[Some(62.5); 4], swap);
        })
        .unwrap();
    let buf = terminal.backend().buffer();
    for x in 0..2 {
        let top = &buf[(x, 0)];
        let bottom = &buf[(x, 1)];
        assert_eq!((top.symbol(), bottom.symbol()), ("⣀", "⣿"));
        assert_eq!(top.fg, bottom.fg);
    }
    assert_eq!(
        Some(buf[(1, 1)].fg),
        palette::RAM.gradient(true).at(0., 0.).fg
    );
}

fn braille(left: usize, right: usize) -> char {
    // Unicode's Braille code point encodes an eight-bit dot mask. Each half
    // fills upward from the bottom dots, numbered 7 and 8.
    let mask = [0, 0x40, 0x44, 0x46, 0x47][left] | [0, 0x80, 0xa0, 0xb0, 0xb8][right];
    char::from_u32(0x2800 + mask).expect("eight-dot Braille mask")
}
