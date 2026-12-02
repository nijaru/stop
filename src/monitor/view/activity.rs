use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::Paragraph;
use stop::model::format_bytes_parts;
use stop::output::safe;

use super::super::activity::{Rates, Resource};
use super::super::state::{App, HISTORY_SECS, Metric};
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
        if pane.height == 1 {
            let now = rates(app, resource);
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
        } else {
            history(frame, pane, app, resource, color);
        }
    }
}

pub(super) fn focused(frame: &mut Frame, area: Rect, app: &App, resource: Resource, color: bool) {
    // Keep one device row even at 24×9. Additional height goes to history
    // but never takes the bottom half of a large terminal away from the list.
    let graph_height = (area.height / 2).max(3).min(area.height - 4);
    let (charts, rows) = top(area, graph_height);
    history(frame, charts, app, resource, color);
    devices(frame, rows, app, resource);
}

fn history(frame: &mut Frame, area: Rect, app: &App, resource: Resource, color: bool) {
    let (heading, area) = top(area, 1);
    let (first, second) = if area.width >= 64 || area.height < 4 {
        let (left, _, right) = across(area, (area.width - 2) / 2, 2);
        (left, right)
    } else {
        top(area, area.height / 2)
    };
    let bins = |pane: Rect| (usize::from(pane.width) * 2).min(HISTORY_SECS);
    let mut incoming = app.peaks(Metric::Incoming(resource), bins(first));
    let mut outgoing = app.peaks(Metric::Outgoing(resource), bins(second));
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
    let name = if heading.width < 32 && resource == Resource::Network {
        "Net"
    } else {
        resource.name()
    };
    title(
        frame,
        heading,
        &format!("{name} · {HISTORY_SECS}s"),
        &format!(
            "Scale {}",
            if heading.width < 32 {
                compact(Some(f64::from(scale)))
            } else {
                rate(Some(f64::from(scale)))
            }
        ),
        BOLD,
    );
    let current = rates(app, resource);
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

fn devices(frame: &mut Frame, area: Rect, app: &App, resource: Resource) {
    let (heading, area) = top(area, 1);
    let devices = app
        .activity()
        .and_then(|activity| activity.devices(resource));
    let count = devices.map_or(0, |rows| rows.len());
    let kind = match resource {
        Resource::Disk => "Devices",
        Resource::Network => "Interfaces",
    };
    let (headers, rows) = top(area, 1);
    let wide = area.width >= 42;
    let row = |name: &str, incoming: &str, outgoing: &str| {
        let number = if wide { 13 } else { 7 };
        let name = fit(name, usize::from(area.width) - 2 * (number + 1));
        format!("{name} {incoming:>number$} {outgoing:>number$}")
    };
    let (incoming, outgoing) = labels(resource);
    frame.render_widget(
        Paragraph::new(row(
            if resource == Resource::Disk {
                "DEVICE"
            } else {
                "IFACE"
            },
            incoming,
            outgoing,
        ))
        .style(MUTED),
        headers,
    );
    let Some(devices) = devices else {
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
        title(frame, heading, kind, "0", BOLD);
        frame.render_widget(Paragraph::new("None observed"), rows);
        return;
    }
    let offset = app
        .activity_offset
        .min(count.saturating_sub(usize::from(rows.height)));
    let end = (offset + usize::from(rows.height)).min(count);
    title(
        frame,
        heading,
        kind,
        &format!("{}–{end}/{count}", offset + 1),
        BOLD,
    );
    let value = if wide { rate } else { compact };
    let lines = devices[offset..end]
        .iter()
        .map(|device| {
            row(
                &safe(&device.name),
                &value(device.rates.incoming),
                &value(device.rates.outgoing),
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    frame.render_widget(Paragraph::new(lines), rows);
}

fn rates(app: &App, resource: Resource) -> Rates {
    app.activity()
        .map(|activity| activity.rates(resource))
        .unwrap_or_default()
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
