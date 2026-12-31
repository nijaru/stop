use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use stop::model::format_bytes_parts;
use stop::output::safe;
use unicode_width::UnicodeWidthStr;

use super::super::activity::{Diagnostics, Resource};
use super::super::state::{ActivitySeries, App, Metric};
use super::{
    BOLD, MUTED, across, fit, fit_name, graph, measurement, palette, title, title_line, top,
};

const DIRECTIONS: [(&str, &str); 2] = [("Read", "Write"), ("RX", "TX")];

pub(super) fn overview(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    color: bool,
    capacity: Option<super::filesystems::Primary<'_>>,
) {
    let (disk, network) = if area.width >= 64 {
        let (disk, _, network) = across(area, (area.width - 2) / 2, 2);
        (disk, network)
    } else {
        top(area, 1 + u16::from(capacity.is_some()))
    };
    let (disk, mount) = top(disk, 1);
    if let Some(primary) = capacity {
        super::filesystems::summary(frame, mount, primary);
    }
    for (pane, resource) in [(disk, Resource::Disk), (network, Resource::Network)] {
        summary(frame, pane, app, resource, color);
    }
}

fn summary(frame: &mut Frame, pane: Rect, app: &App, resource: Resource, color: bool) {
    let now = app.activity_rates(ActivitySeries::Total(resource));
    let (tag, arrows) = match resource {
        Resource::Disk => ("Disk", ("R", "W")),
        Resource::Network => ("Net", ("↓", "↑")),
    };
    // Give both rates stable columns when full units fit. Otherwise
    // remove padding before shortening labels and units.
    let room = usize::from(pane.width) - hotkey(resource).len() - 1;
    let first = rate(now.incoming);
    let second = rate(now.outgoing);
    let aligned = room >= 41 && first.width().max(second.width()) <= 11;
    let [name, left, right, field] = if aligned { [4, 4, 5, 11] } else { [0; 4] };
    let (read, write) = labels(resource);
    let style = accent(resource, true).style(color);
    let mut summary = Line::from(vec![
        Span::styled(format!("{tag:<name$}"), style),
        Span::styled(format!("  {read:<left$} "), MUTED),
        Span::raw(format!("{first:>field$}")),
        Span::styled(format!("  {write:<right$} "), MUTED),
        Span::raw(format!("{second:>field$}")),
    ]);
    if summary.width() > room {
        summary = Line::from(vec![
            Span::styled(tag, style),
            Span::styled(format!(" {} ", arrows.0), MUTED),
            Span::raw(compact(now.incoming)),
            Span::styled(format!(" {} ", arrows.1), MUTED),
            Span::raw(compact(now.outgoing)),
        ]);
    }
    title_line(frame, pane, summary, hotkey(resource));
}

// A short focused view shares the status row with the device and span,
// leaving one more row for the device list.
pub(super) fn inline_heading(app: &App, screen: Rect) -> bool {
    app.active_resource().is_some() && screen.height < 12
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
    let devices_needed = app.devices(series.resource()).map_or(3, |devices| {
        (devices.len() + 2).clamp(3, usize::from(u16::MAX)) as u16
    });
    let details = match series {
        ActivitySeries::Device(resource, key) => app
            .devices(resource)
            .and_then(|devices| devices.iter().find(|d| d.key == key))
            .map(|d| diagnostic_lines(resource, &d.diagnostics, usize::from(area.width))),
        ActivitySeries::Total(_) => None,
    }
    .unwrap_or_default();
    let budget = area.height.saturating_sub(7);
    // A directional heading alone conveys no measurements.
    let height = if budget == 1 && details.len() > 1 {
        0
    } else {
        (details.len() as u16).min(budget)
    };
    let capacity = series.resource() == Resource::Disk && area.width >= 74 && area.height >= 22;
    let mounts_needed = if capacity {
        super::filesystems::preview_height(app)
    } else {
        0
    };
    let compact = inline_heading(app, frame.area());
    let table_height = devices_needed
        .max(mounts_needed)
        .min((area.height - height).div_ceil(2) + u16::from(compact));
    let graph_height = area.height - table_height - height;
    let (charts, rest) = top(area, graph_height);
    let (panel, rows) = top(rest, height);
    frame.render_widget(Paragraph::new(details), panel);
    let charts = super::graph_panel(frame, charts);
    history(frame, charts, app, series, color);
    let rows = if capacity {
        let (devices, _, mounts) = across(rows, (rows.width - 2) / 2, 2);
        super::filesystems::preview(frame, mounts, app);
        devices
    } else {
        rows
    };
    devices(frame, rows, app, series, color);
}

fn diagnostic_lines(resource: Resource, d: &Diagnostics, width: usize) -> Vec<Line<'static>> {
    let number = |v: Option<f64>| {
        v.map_or_else(
            || "—".into(),
            |n| {
                if n >= 999_999.5 {
                    format!("{n:.1e}")
                } else if n > 0. && n < 0.005 {
                    "<0.01".into()
                } else if n > 0. && n < 10. {
                    format!("{n:.2}")
                } else {
                    format!("{n:.0}")
                }
            },
        )
    };
    let col = (width / 3).clamp(8, 21);
    let label = width.min(12 + 2 * col).saturating_sub(2 * col);
    let mut rows = Vec::new();
    let mut pair = |name: &str, [a, b]: [String; 2]| {
        if rows.is_empty() {
            let (left, right) = labels(resource);
            rows.push(Line::styled(
                format!("{:label$}{left:>col$}{right:>col$}", ""),
                MUTED,
            ));
        }
        rows.push(Line::raw(format!("{name:<label$}{a:>col$}{b:>col$}")));
    };
    if d.per_sec != [None; 2] {
        pair(
            match resource {
                Resource::Disk => "IOPS",
                Resource::Network => "Pkts/s",
            },
            d.per_sec.map(number),
        );
    }
    let scalar = |name: &str, value: String| {
        let span = 2 * col;
        Line::raw(format!("{name:<label$}{value:>span$}"))
    };
    match resource {
        Resource::Disk => {
            if d.latency_ms != [None; 2] {
                pair("Time ms", d.latency_ms.map(number));
            }
            if let Some(busy) = d.busy_pct {
                rows.push(scalar("Busy", format!("{}%", number(Some(busy)))));
            }
        }
        Resource::Network => {
            let info = d.interface;
            for (name, counts) in [("Errors", info.errors), ("Drops", info.drops)] {
                if counts != [None; 2] {
                    pair(
                        name,
                        counts.map(|v| match v {
                            Some(n) if n.to_string().len() < col => n.to_string(),
                            _ => number(v.map(|n| n as f64)),
                        }),
                    );
                }
            }
            if let Some(up) = info.up {
                rows.push(scalar("Admin", if up { "up" } else { "down" }.into()));
            }
            if let Some(mtu) = info.mtu {
                rows.push(scalar("MTU", mtu.to_string()));
            }
            if let Some(speed) = info.mbps {
                rows.push(scalar("Speed", format!("{speed} Mbps")));
            }
        }
    }
    rows
}

pub(super) fn history(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    series: ActivitySeries,
    color: bool,
) {
    let resource = series.resource();
    let inline = inline_heading(app, frame.area());
    let (heading, area) = top(area, u16::from(!inline));
    let (first, second) =
        if area.height < 4 || (app.active_resource().is_some() && area.width >= 86) {
            let (left, _, right) = across(area, (area.width - 2) / 2, 2);
            (left, right)
        } else {
            top(area, area.height / 2)
        };
    let bins = |pane: Rect| usize::from(pane.width) * 2;
    let mut incoming = app.peaks(Metric::Incoming(series), bins(first));
    let mut outgoing = app.peaks(Metric::Outgoing(series), bins(second));
    // The larger observed peak fills the plot; both directions share its scale.
    let peak_rate = |points: &[Option<f32>]| points.iter().flatten().copied().reduce(f32::max);
    let peak_in = peak_rate(&incoming);
    let peak_out = peak_rate(&outgoing);
    let peak = peak_in
        .unwrap_or_default()
        .max(peak_out.unwrap_or_default());
    if peak > 0.0 {
        for value in incoming.iter_mut().chain(&mut outgoing).flatten() {
            *value = *value / peak * 100.0;
        }
    }
    if !inline {
        let name = match series {
            ActivitySeries::Device(..) => {
                safe(app.activity_name().expect("selected series has a name"))
            }
            ActivitySeries::Total(Resource::Network) if heading.width < 32 => "Net".into(),
            ActivitySeries::Total(_) => resource.name().into(),
        };
        let timeline = if app.active_resource().is_some() {
            format!("{}s → now", app.window_secs())
        } else {
            String::new()
        };
        let name_width = usize::from(heading.width).saturating_sub(timeline.chars().count() + 1);
        title(
            frame,
            heading,
            fit_name(&name, name_width).trim_end(),
            &timeline,
            BOLD.fg(ratatui::style::Color::Reset),
        );
    }
    let current = app.activity_rates(series);
    let (read, write) = labels(resource);
    for (area, label, now, points, inbound) in [
        (first, read, current.incoming, incoming, true),
        (second, write, current.outgoing, outgoing, false),
    ] {
        let (heading, plot) = top(area, 1);
        let peak = if inbound { peak_in } else { peak_out };
        let peak = peak.map(f64::from);
        let peak_label = if peak.is_some() && compact(peak) != compact(now) {
            format!("Peak {}", compact(peak))
        } else {
            String::new()
        };
        let direction = accent(resource, inbound).gradient(color);
        let full = rate(now);
        let (tag, value) = if label.width() + 1 + full.width() <= usize::from(heading.width) {
            (label, full)
        } else {
            let short = match (resource, inbound) {
                (Resource::Disk, true) => "R",
                (Resource::Disk, false) => "W",
                (Resource::Network, true) => "RX",
                (Resource::Network, false) => "TX",
            };
            (short, compact(now))
        };
        title_line(
            frame,
            heading,
            measurement(&format!("{tag} "), &value, direction.at(1., 0.)),
            &peak_label,
        );
        if plot.height > 0 {
            graph::paint(frame, plot, &points, direction);
        }
    }
}

fn devices(frame: &mut Frame, area: Rect, app: &App, series: ActivitySeries, color: bool) {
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
    // Show how much of the list is off screen without displacing rates.
    let column = name_width + 1;
    let name = if selected.is_some() && count > height && height > 0 {
        let range = format!("{}–{end}/{count}", offset + 1);
        if label.width() + range.width() < column {
            format!("{label} {range:>rest$}", rest = column - label.width() - 1)
        } else if range.width() <= column {
            fit(&range, column)
        } else {
            fit(label, column)
        }
    } else {
        fit(label, column)
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(name, MUTED),
            Span::styled(
                format!(" {incoming:>number$}"),
                accent(resource, true).style(color),
            ),
            Span::styled(
                format!(" {outgoing:>number$}"),
                accent(resource, false).style(color),
            ),
        ])),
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
                line.style(palette::selection(color))
            } else {
                line
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), rows);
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

fn accent(resource: Resource, incoming: bool) -> palette::Accent {
    match (resource, incoming) {
        (Resource::Disk, true) => palette::READ,
        (Resource::Disk, false) => palette::WRITE,
        (Resource::Network, true) => palette::RX,
        (Resource::Network, false) => palette::TX,
    }
}

#[test]
fn diagnostics_distinguish_short_io_from_zero_and_show_whole_counts() {
    let mut d = Diagnostics {
        latency_ms: [Some(0.003), Some(0.)],
        ..Default::default()
    };
    d.interface.errors = [Some(1), Some(9)];
    let lines = |resource| {
        diagnostic_lines(resource, &d, 24)
            .into_iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(
        lines(Resource::Disk),
        "            Read   Write\nTime ms    <0.01       0"
    );
    assert_eq!(
        lines(Resource::Network),
        "              RX      TX\nErrors         1       9"
    );
    assert!(diagnostic_lines(Resource::Disk, &Diagnostics::default(), 24).is_empty());
}

#[test]
fn low_traffic_stays_distinct_from_idle_and_unknown() {
    for (value, full, short) in [
        (None, "—", "—"),
        (Some(0.), "0 B/s", "0B/s"),
        (Some(0.25), "<1 B/s", "<1B/s"),
        (Some(0.99), "<1 B/s", "<1B/s"),
        (Some(1.), "1 B/s", "1B/s"),
    ] {
        assert_eq!(rate(value), full);
        assert_eq!(compact(value), short);
    }
}

fn rate(value: Option<f64>) -> String {
    value.map_or_else(
        || "—".into(),
        |value| {
            if value > 0. && value < 1. {
                return "<1 B/s".into();
            }
            let (amount, unit) = format_bytes_parts(value.round() as u64);
            format!("{amount} {unit}/s")
        },
    )
}

fn compact(value: Option<f64>) -> String {
    value.map_or_else(
        || "—".into(),
        |rate| format!("{}/s", super::compact_rate(rate)),
    )
}
