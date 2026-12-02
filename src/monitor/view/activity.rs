use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::Paragraph;
use stop::model::format_bytes_parts;
use stop::output::safe;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::super::activity::Resource;
use super::super::state::{ActivitySeries, App, HISTORY_SECS, Metric};
use super::{BOLD, MUTED, across, fit, graph, title, top};

const DIRECTIONS: [(&str, &str); 2] = [("Read", "Write"), ("RX", "TX")];

pub(super) fn overview(frame: &mut Frame, area: Rect, app: &App, color: bool) {
    let (disk, network) = if area.width >= 64 {
        let (disk, _, network) = across(area, (area.width - 2) / 2, 2);
        (disk, network)
    } else {
        top(area, area.height / 2)
    };
    for (pane, resource) in [(disk, Resource::Disk), (network, Resource::Network)] {
        summary(frame, pane, app, resource, color);
    }
}

fn summary(frame: &mut Frame, pane: Rect, app: &App, resource: Resource, color: bool) {
    let now = app.activity_rates(ActivitySeries::Total(resource));
    let (incoming, outgoing) = labels(resource);
    let tag = if resource == Resource::Network {
        "Net"
    } else {
        "Disk"
    };
    let arrows = if resource == Resource::Network {
        ("↓", "↑")
    } else {
        ("R", "W")
    };
    let summary = format!(
        "{tag}  {incoming} {}  {outgoing} {}",
        rate(now.incoming),
        rate(now.outgoing)
    );
    let label = if summary.len() < usize::from(pane.width) {
        summary
    } else {
        format!(
            "{tag} {} {} {} {}",
            arrows.0,
            compact(now.incoming),
            arrows.1,
            compact(now.outgoing)
        )
    };
    title(
        frame,
        pane,
        &label,
        hotkey(resource),
        style(resource, true, color).patch(BOLD),
    );
}

pub(super) fn focused(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    series: ActivitySeries,
    color: bool,
) {
    // Keep at least two list rows when possible. The list and graph must
    // both be usable at the overview's 24×9 floor.
    let graph_height = (area.height / 2).max(3).min(area.height - 3);
    let (charts, rows) = top(area, graph_height);
    history(frame, charts, app, series, color);
    devices(frame, rows, app, series);
}

pub(super) fn history(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    series: ActivitySeries,
    color: bool,
) {
    let resource = series.resource();
    let (heading, area) = top(area, 1);
    let (first, second) = if area.width >= 36 || area.height < 4 {
        let (left, _, right) = across(area, (area.width - 2) / 2, 2);
        (left, right)
    } else {
        top(area, area.height / 2)
    };
    let bins = |pane: Rect| (usize::from(pane.width) * 2).min(HISTORY_SECS);
    let mut incoming = app.peaks(Metric::Incoming(series), bins(first));
    let mut outgoing = app.peaks(Metric::Outgoing(series), bins(second));
    // One scale per pair makes direction comparisons meaningful. Round the
    // observed peak up to a power of two so small changes don't jitter the plot.
    let peak = incoming
        .iter()
        .chain(&outgoing)
        .flatten()
        .copied()
        .fold(0.0_f32, f32::max);
    let scale = peak.max(1.0).log2().ceil().exp2();
    for value in incoming.iter_mut().chain(&mut outgoing).flatten() {
        *value = *value / scale * 100.0;
    }
    let name = match series {
        ActivitySeries::Device(..) => {
            safe(app.activity_name().expect("selected series has a name"))
        }
        ActivitySeries::Total(Resource::Network) if heading.width < 32 => "Net".into(),
        ActivitySeries::Total(_) => resource.name().into(),
    };
    let scale_label = format!(
        "Scale {}",
        if heading.width < 32 {
            compact(Some(f64::from(scale)))
        } else {
            rate(Some(f64::from(scale)))
        }
    );
    let timeline = format!(" · {HISTORY_SECS}s");
    let name_width = usize::from(heading.width)
        .saturating_sub(scale_label.len() + timeline.chars().count() + 1)
        .max(1);
    let label = format!("{}{timeline}", fit_name(&name, name_width).trim_end());
    title(frame, heading, &label, &scale_label, BOLD);
    let current = app.activity_rates(series);
    let (read, write) = labels(resource);
    for (area, label, now, points, inbound) in [
        (first, read, current.incoming, incoming, true),
        (second, write, current.outgoing, outgoing, false),
    ] {
        let (heading, plot) = top(area, 1);
        let accent = style(resource, inbound, color);
        let full = format!("{label} {}", rate(now));
        let caption = if full.len() <= usize::from(heading.width) {
            full
        } else {
            let short = match (resource, inbound) {
                (Resource::Disk, true) => "R",
                (Resource::Disk, false) => "W",
                (Resource::Network, true) => "RX",
                (Resource::Network, false) => "TX",
            };
            format!("{short} {}", compact(now))
        };
        title(frame, heading, &caption, "", accent.patch(BOLD));
        if plot.height > 0 {
            graph::paint(
                frame,
                plot,
                &points,
                accent,
                accent.patch(BOLD),
                plot.height >= 5,
            );
        }
    }
}

fn devices(frame: &mut Frame, area: Rect, app: &App, series: ActivitySeries) {
    let resource = series.resource();
    let (heading, rows) = top(area, 1);
    let Some(devices) = app.devices(resource) else {
        let kind = match resource {
            Resource::Disk => "Devices",
            Resource::Network => "Interfaces",
        };
        title(frame, heading, kind, "", BOLD);
        frame.render_widget(
            Paragraph::new(if app.reading.is_none() {
                "Collecting…"
            } else {
                "Counters unavailable"
            }),
            rows,
        );
        return;
    };
    if devices.is_empty() {
        frame.render_widget(Paragraph::new("No devices observed").style(MUTED), heading);
        return;
    }
    let selected = match series {
        ActivitySeries::Total(_) => Some(0),
        ActivitySeries::Device(_, key) => devices
            .iter()
            .position(|d| d.key == key)
            .map(|index| index + 1),
    };
    let count = devices.len() + 1;
    let height = usize::from(rows.height);
    let offset = selected
        .unwrap_or_default()
        .saturating_sub(height / 2)
        .min(count.saturating_sub(height));
    let end = (offset + height).min(count);
    let wide = rows.width >= 42;
    let number = if wide { 13 } else { 7 };
    let value = if wide { rate } else { compact };
    let (incoming, outgoing) = labels(resource);
    let label = match (resource, selected.is_none()) {
        (_, true) => "Not seen",
        (Resource::Disk, false) if wide => "Devices",
        (Resource::Network, false) if wide => "Interfaces",
        (Resource::Disk, false) => "Disk",
        (Resource::Network, false) => "Iface",
    };
    let name_width = usize::from(rows.width) - 1 - 2 * (number + 1);
    let name = fit(label, name_width + 1);
    frame.render_widget(
        Paragraph::new(format!("{name} {incoming:>number$} {outgoing:>number$}")).style(MUTED),
        heading,
    );
    let total = app.activity_rates(ActivitySeries::Total(resource));
    let lines: Vec<_> = (offset..end)
        .map(|index| {
            let (name, rates) = if index == 0 {
                ("All".into(), total)
            } else {
                let device = &devices[index - 1];
                (safe(&device.name), device.rates)
            };
            let marker = if selected == Some(index) { '›' } else { ' ' };
            let name = fit_name(&name, name_width);
            let incoming = value(rates.incoming);
            let outgoing = value(rates.outgoing);
            let line = Line::raw(format!(
                "{marker}{name} {incoming:>number$} {outgoing:>number$}"
            ));
            if selected == Some(index) {
                line.style(Style::new().add_modifier(Modifier::REVERSED))
            } else {
                line
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), rows);
}

pub(super) fn fit_name(name: &str, width: usize) -> String {
    if name.width() <= width || width < 3 {
        return fit(name, width);
    }
    // Ports on the same card and numbered virtual devices often differ only
    // at the end of their names. Leave room for those characters.
    let mut suffix_budget = (width - 1) / 2;
    let mut start = name.len();
    let mut suffix_width = 0;
    for (index, grapheme) in name.grapheme_indices(true).rev() {
        let columns = grapheme.width();
        let Some(remaining) = suffix_budget.checked_sub(columns) else {
            break;
        };
        start = index;
        suffix_width += columns;
        suffix_budget = remaining;
    }
    format!("{}{}", fit(name, width - suffix_width), &name[start..])
}

fn labels(resource: Resource) -> (&'static str, &'static str) {
    DIRECTIONS[usize::from(resource == Resource::Network)]
}

fn hotkey(resource: Resource) -> &'static str {
    match resource {
        Resource::Disk => "[d]",
        Resource::Network => "[n]",
    }
}

fn style(resource: Resource, incoming: bool, color: bool) -> Style {
    if !color {
        return Style::new();
    }
    Style::new().fg(match (resource, incoming) {
        (Resource::Disk, true) => Color::Yellow,
        (Resource::Disk, false) => Color::LightYellow,
        (Resource::Network, true) => Color::Green,
        (Resource::Network, false) => Color::LightBlue,
    })
}

fn rate(value: Option<f64>) -> String {
    value.map_or_else(
        || "—".into(),
        |value| {
            let (amount, unit) = format_bytes_parts(value.round() as u64);
            format!("{amount} {unit}/s")
        },
    )
}

fn compact(value: Option<f64>) -> String {
    value.map_or_else(
        || "—".into(),
        |value| {
            let (amount, unit) = format_bytes_parts(value.round() as u64);
            // Preserve the unit and fit even "1023B/s" in seven cells.
            let short = amount
                .split_once('.')
                .filter(|(whole, _)| whole.len() >= 3)
                .map_or(amount.as_str(), |(whole, _)| whole);
            format!("{short}{}/s", unit.as_bytes()[0] as char)
        },
    )
}
