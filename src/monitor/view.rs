use std::borrow::Cow;

use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};
use stop::output::safe;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::activity::Resource;
use super::state::{ActivitySeries, App, Detail, Focus, Metric, Scroll};

mod activity;
mod cpus;
mod detail;
mod filesystems;
mod gpu;
mod graph;
mod host;
mod palette;
mod processes;
use graph::{INLINE_LABEL_WIDTH, SystemChart, desktop_system, system};

const MIN_WIDTH: u16 = 24;
const MIN_HEIGHT: u16 = 9;
// SSH may not forward the background color. Reverse the terminal's own pair.
const SELECTION: Style = Style::new()
    .fg(Color::Reset)
    .bg(Color::Reset)
    .remove_modifier(Modifier::DIM)
    .add_modifier(Modifier::REVERSED);
const MUTED: Style = Style::new().add_modifier(Modifier::DIM);
// Headings occupy a dim panel border. Explicitly clear its inherited dimness.
const BOLD: Style = Style::new()
    .remove_modifier(Modifier::DIM)
    .add_modifier(Modifier::BOLD);

/// Return the viewport geometry. The app owns the cursor and scroll position.
pub(super) fn render(frame: &mut Frame, app: &App, color: bool) -> Scroll {
    let area = frame.area();
    if let Some(offset) = app.help_offset
        && area.width >= MIN_WIDTH
        && area.height >= 3
    {
        return Scroll::lines(key_guide(frame, area, offset, color));
    }
    let short_view = area.height >= 4 && !matches!(app.focus, Focus::Graphs | Focus::Activity(_));
    if area.width < MIN_WIDTH || (area.height < MIN_HEIGHT && !short_view) {
        let searching = app.searching() && area.width >= MIN_WIDTH && area.height > 0;
        let (notice, input) = top(area, area.height - u16::from(searching));
        let message = if searching || area.height >= MIN_HEIGHT {
            "Resize to 24 × 9"
        } else if app.at_overview() {
            "Resize to 24 × 9\nq quit"
        } else {
            "Resize to 24 × 9\nq back · ^C quit"
        };
        frame.render_widget(Paragraph::new(message).wrap(Wrap { trim: true }), notice);
        // A phone's keyboard can temporarily push the overview off-screen.
        if searching {
            controls(frame, input, app, false, color);
        }
        return Scroll::default();
    }
    let short = area.height < MIN_HEIGHT;
    let (header, body) = top(area, u16::from(!short));
    let (body, footer) = top(body, body.height - 1);
    let wide = !short && body.width >= 96;
    if !short {
        render_header(frame, header, app, wide, color);
    }
    let scroll = match &app.focus {
        Focus::Filesystems { cursor, .. } => {
            Scroll::lines(filesystems::render(frame, body, app, *cursor))
        }
        Focus::Cpus { offset, .. } => Scroll::lines(cpus::render(frame, body, app, *offset, color)),
        Focus::Gpu { offset, .. } => Scroll::lines(gpu::render(frame, body, app, *offset, color)),
        Focus::Activity(focus) => {
            activity::focused(frame, body, app, focus.series(), color);
            Scroll::default()
        }
        Focus::Graphs => {
            graph::expanded(frame, body, app, color);
            Scroll::default()
        }
        Focus::Overview | Focus::Process(_) if wide => {
            desktop(frame, body, app, app.detail(), color)
        }
        Focus::Process(detail) => detail::render(frame, body, detail, app, color),
        Focus::Overview if short || (app.searching() && body.height < 12) => {
            Scroll::list(processes::render(frame, body, app, color))
        }
        Focus::Overview => Scroll::list(stacked(frame, body, app, color)),
    };
    controls(frame, footer, app, scroll.max > 0, color);
    scroll
}

fn render_header(frame: &mut Frame, header: Rect, app: &App, wide: bool, color: bool) {
    let mode = match &app.focus {
        Focus::Gpu { .. } => "GPU",
        Focus::Cpus { .. } => "CPU",
        Focus::Filesystems { .. } => "Filesystems",
        Focus::Activity(focus) => focus.series().resource().name(),
        Focus::Graphs => "graphs",
        Focus::Process(_) => "process",
        Focus::Overview => "overview",
    };
    let status = if app.stale {
        Span::styled(
            "data delayed",
            if color {
                BOLD.fg(Color::LightRed)
            } else {
                BOLD
            },
        )
    } else if app.reading.is_none() {
        Span::styled("collecting…", MUTED)
    } else {
        Span::styled("live · 1s", MUTED)
    };
    let host = app.reading.as_ref().map(|reading| &reading.host);
    let caption_width = usize::from(header.width).saturating_sub(status.width() + 1);
    let with_span = |name: &str| {
        let span = format!(" · {}s", app.window_secs());
        let name = fit_name(&safe(name), caption_width.saturating_sub(span.width()));
        format!("{}{span}", name.trim_end())
    };
    let caption = if mode == "overview"
        && wide
        && let Some(host) = host
    {
        host::overview(host, caption_width)
    } else if app.graphs()
        && let Some(name) = host.and_then(|host| host.name.as_deref())
    {
        fit(&safe(name), caption_width).trim_end().into()
    } else if mode == "overview"
        && header.width >= 40
        && let Some(name) = host.and_then(|host| host.name.as_deref())
    {
        with_span(name)
    } else if activity::inline_heading(app, frame.area()) {
        with_span(app.activity_name().unwrap_or(mode))
    } else if let Some(name) = app.activity_name() {
        let name = safe(name);
        let heading = format!("{mode} / {name}");
        let width = caption_width;
        if heading.width() <= width {
            heading
        } else {
            fit_name(&name, width).trim_end().to_owned()
        }
    } else if mode == "CPU"
        && let Some(info) = app
            .reading
            .as_ref()
            .and_then(|r| r.cpu_sensors.info.as_ref())
    {
        let room = caption_width;
        let model = if info.model.is_empty() {
            "CPU".to_owned()
        } else {
            safe(&info.model)
        };
        let window = format!(" · {}s", app.window_secs());
        let topology = info
            .topology
            .as_ref()
            .map(|s| format!(" · {s}"))
            .filter(|s| room >= s.width() + window.width() + 12)
            .unwrap_or_default();
        let width = room.saturating_sub(window.width() + topology.width());
        let model = if model.width() > width {
            model.strip_prefix("Apple ").unwrap_or(&model)
        } else {
            &model
        };
        if topology.is_empty()
            && let Some(topology) = info.topology.as_ref().filter(|s| s.width() <= width)
        {
            format!("{topology}{window}")
        } else {
            let model = fit_name(model, width);
            format!("{}{topology}{window}", model.trim_end())
        }
    } else if mode == "GPU" || mode == "CPU" {
        format!("{mode} · {}s", app.window_secs())
    } else if mode == "overview" && !wide {
        format!("stop · {}s", app.window_secs())
    } else if (header.width >= 30 || app.graphs())
        && mode.width() + "stop / ".len() <= caption_width
    {
        format!("stop / {mode}")
    } else {
        mode.into()
    };
    heading(frame, header, Line::styled(caption, BOLD), status);
}

fn desktop(
    frame: &mut Frame,
    body: Rect,
    app: &App,
    detail: Option<&Detail>,
    color: bool,
) -> Scroll {
    let rail_width = (u32::from(body.width) * 3 / 8) as u16;
    let (rail, _, inventory) = across(body, rail_width, 1);
    monitoring(frame, rail, app, color);
    if let Some(detail) = detail {
        if inventory.height < 11 {
            let area = desktop_panel(frame, inventory);
            return detail::render(frame, area, detail, app, color);
        }
        let (cap, _) = top(inventory, (inventory.height / 2).clamp(7, 14));
        let (end, used) = detail::panel(frame, cap, detail, app, color);
        let (_, table) = top(inventory, used);
        let table = desktop_panel(frame, table);
        processes::render(frame, table, app, color);
        end
    } else {
        let inventory = desktop_panel(frame, inventory);
        Scroll::list(processes::render(frame, inventory, app, color))
    }
}

fn monitoring(frame: &mut Frame, rail: Rect, app: &App, color: bool) {
    let graphics = gpu::busiest(app);
    let count = 2 + u16::from(graphics.is_some());
    if rail.height < count * 5 + 2 {
        compact_charts(frame, rail, app, color, 0);
        return;
    }

    // Reserve two rows for rates until both directions can have a plot.
    let capacity = filesystems::primary(app);
    let mount = u16::from(capacity.is_some());
    let histories = rail.height >= count * 6 + 12 + mount;
    let budget = rail.height - mount;
    let minimum_io = if histories { 12 } else { 2 };
    let traces = [Metric::Swap, Metric::Cache]
        .into_iter()
        .filter(|metric| app.peaks(*metric, 1).iter().any(Option::is_some))
        .count() as u16;
    // Reserve RAM traces and filesystem capacity outside the weighted split.
    // Each system panel gets three shares, each I/O panel two (at least six rows).
    let trace_rows = budget.saturating_sub(minimum_io + 7 * count).min(traces);
    let available = budget - trace_rows;
    let io = if histories {
        let shares = u32::from(3 * count + 4);
        let rows = (u32::from(available) * 4 + shares / 2) / shares;
        minimum_io.max(rows as u16)
    } else {
        minimum_io
    };
    let main = available - io;
    let base = main / count;
    let remainder = main % count;
    let (cpu, rest) = top(rail, base + u16::from(remainder > 0));
    let cpu = desktop_panel(frame, cpu);
    desktop_system(frame, cpu, app, SystemChart::Cpu, color);
    let rest = if let Some(summary) = graphics {
        let (gpu, rest) = top(rest, base + u16::from(remainder > 1));
        let gpu = desktop_panel(frame, gpu);
        let (chart, memory) = top(gpu, gpu.height - 1);
        gpu::overview(frame, chart, app, summary, color, INLINE_LABEL_WIDTH);
        gpu::memory(frame, memory, summary, color, false);
        rest
    } else {
        rest
    };
    let (ram, traffic) = top(rest, base + trace_rows);
    let ram = desktop_panel(frame, ram);
    desktop_system(frame, ram, app, SystemChart::Ram, color);
    if !histories {
        activity::overview(frame, traffic, app, color, capacity);
        return;
    }
    io_histories(frame, traffic, app, color);
}

fn io_histories(frame: &mut Frame, traffic: Rect, app: &App, color: bool) {
    let capacity = filesystems::primary(app);
    let (disk, net) = top(
        traffic,
        (traffic.height + u16::from(capacity.is_some())) / 2,
    );
    let mut disk = desktop_panel(frame, disk);
    let net = desktop_panel(frame, net);
    if let Some(primary) = capacity {
        let (activity, mount) = top(disk, disk.height - 1);
        filesystems::summary(frame, mount, primary);
        disk = activity;
    }
    for (area, resource) in [(disk, Resource::Disk), (net, Resource::Network)] {
        activity::history(frame, area, app, ActivitySeries::Total(resource), color);
    }
}

// Keep each sensor label with its value, and pack whole fields across a row.
fn field_rows(fields: Vec<String>, width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    let mut row = String::new();
    for field in fields {
        if !row.is_empty() {
            if row.width() + 2 + field.width() > width {
                rows.push(std::mem::take(&mut row));
            } else {
                row.push_str("  ");
            }
        }
        row.push_str(&field);
    }
    if !row.is_empty() {
        rows.push(row);
    }
    rows
}

fn fits_graph_panel(area: Rect) -> bool {
    // Leave room for a heading, four plot rows and the bottom border.
    area.width >= 36 && area.height >= 6
}

fn graph_panel(frame: &mut Frame, area: Rect) -> Rect {
    if fits_graph_panel(area) {
        desktop_panel(frame, area)
    } else {
        area
    }
}

fn desktop_panel(frame: &mut Frame, area: Rect) -> Rect {
    frame.render_widget(
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(MUTED),
        area,
    );
    // The view's existing heading occupies the top border, rather than
    // spending another row on a title. Leave a cell at either corner.
    Rect::new(area.x + 2, area.y, area.width - 4, area.height - 1)
}

fn stacked(frame: &mut Frame, body: Rect, app: &App, color: bool) -> usize {
    let minimum = if gpu::busiest(app).is_some() { 4 } else { 5 };
    let area = compact_charts(frame, body, app, color, minimum);
    processes::render(frame, area, app, color)
}

fn compact_charts(frame: &mut Frame, body: Rect, app: &App, color: bool, minimum: u16) -> Rect {
    let graphics = gpu::busiest(app);
    let summary_rows = if body.width >= 64 { 1 } else { 2 };
    let chart_count = 2 + u16::from(graphics.is_some());
    let reserved = summary_rows + minimum;
    let budget = body
        .height
        .saturating_sub(reserved + u16::from(graphics.is_some()));
    // Use the same presentation for all three charts. At the height floor
    // only the inline form fits; elsewhere give the histories full rows.
    let rows = if budget >= 3 * chart_count + 4 {
        3
    } else if budget >= 2 * chart_count {
        2
    } else {
        1
    };
    let label = graphics.map_or(INLINE_LABEL_WIDTH, |summary| {
        gpu::inline_label_width(summary.count)
    });
    let (cpu, rest) = top(body, rows);
    system(frame, cpu, app, SystemChart::Cpu, color, label, false);
    let mut area = rest;
    if let Some(summary) = graphics {
        let (chart, rest) = top(area, rows);
        gpu::overview(frame, chart, app, summary, color, label);
        area = rest;
        if area.height > reserved + rows {
            let (memory, rest) = top(area, 1);
            gpu::memory(frame, memory, summary, color, rows == 1);
            area = rest;
        }
    }
    let (ram, mut area) = top(area, rows);
    let spare = area
        .height
        .saturating_sub(summary_rows + if minimum == 0 { 0 } else { 14 });
    let details = body.width >= 32 && spare > 0;
    let before = area.y;
    if details {
        area = graph::memory_traces(frame, area, app, color, spare.saturating_sub(2).min(2), top);
    }
    system(
        frame,
        ram,
        app,
        SystemChart::Ram,
        color,
        label,
        area.y != before,
    );
    if details {
        let (memory, rest) = top(area, 1);
        graph::memory_line(frame, memory, app, true, color);
        area = rest;
    }
    if area.height >= reserved {
        let capacity = filesystems::primary(app).filter(|_| details && spare >= 2);
        let history_rows = 12 + u16::from(capacity.is_some());
        let histories = minimum > 0 && area.width >= 32 && area.height >= history_rows + 22;
        let rows = if histories {
            history_rows
        } else {
            summary_rows + u16::from(capacity.is_some())
        };
        let (traffic, inventory) = top(area, rows);
        if histories {
            io_histories(frame, traffic, app, color);
        } else {
            activity::overview(frame, traffic, app, color, capacity);
        }
        area = inventory;
    }
    area
}

fn top(area: Rect, height: u16) -> (Rect, Rect) {
    (
        Rect::new(area.x, area.y, area.width, height),
        Rect::new(area.x, area.y + height, area.width, area.height - height),
    )
}

fn across(area: Rect, width: u16, gap: u16) -> (Rect, Rect, Rect) {
    (
        Rect::new(area.x, area.y, width, area.height),
        Rect::new(area.x + width, area.y, gap, area.height),
        Rect::new(
            area.x + width + gap,
            area.y,
            area.width - width - gap,
            area.height,
        ),
    )
}

fn title(frame: &mut Frame, area: Rect, label: &str, suffix: &str, style: Style) {
    title_line(frame, area, Line::styled(label, style), suffix);
}

// Color identifies the signal. Keep the number in the terminal's own
// high-contrast foreground, regardless of the terminal theme.
fn measurement<'a>(label: &'a str, value: &'a str, accent: Style) -> Line<'a> {
    let value_style = if value == "—" { MUTED } else { BOLD };
    Line::from(vec![
        Span::styled(label, accent.remove_modifier(Modifier::DIM)),
        Span::styled(value, value_style.fg(Color::Reset)),
    ])
}

fn title_line(frame: &mut Frame, area: Rect, label: Line<'_>, suffix: &str) {
    heading(
        frame,
        area,
        label,
        Span::styled(suffix, MUTED.fg(Color::Reset)),
    );
}

fn heading(frame: &mut Frame, area: Rect, label: Line<'_>, suffix: Span<'_>) {
    if suffix.width() > 0 && label.width() + suffix.width() < usize::from(area.width) {
        frame.render_widget(Paragraph::new(suffix).alignment(Alignment::Right), area);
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

fn cpu_value(value: Option<f32>) -> String {
    match value.filter(|n| n.is_finite()) {
        Some(value) if value < 1000.0 => format!("{value:.1}"),
        Some(value) => format!("{value:.0}"),
        None => "—".into(),
    }
}

// Compact dashboard values get at most three significant digits below
// 1000, and never more than one decimal. Keep raw bytes exact.
fn compact_parts(bytes: u64) -> (String, char) {
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1023.5 {
        value /= 1024.;
        unit += 1;
    }
    let amount = if unit == 0 || value >= 99.95 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    };
    (amount, b"BKMGTPE"[unit] as char)
}

fn compact_rate(bytes_per_sec: f64) -> String {
    if bytes_per_sec > 0.0 && bytes_per_sec < 1.0 {
        "<1B".into()
    } else {
        compact_bytes(bytes_per_sec.round() as u64)
    }
}

fn compact_bytes(value: u64) -> String {
    let (amount, unit) = compact_parts(value);
    format!("{amount}{unit}")
}

#[test]
fn compact_sizes_round_instead_of_truncating() {
    for (bytes, expected) in [
        (692, "692B"),
        (6923 << 20, "6.8G"),
        (99 << 30, "99.0G"),
        (100 << 30, "100G"),
        ((692 * 1024 + 800) << 20, "693G"),
        (1023 << 30, "1023G"),
        ((1 << 40) - 1, "1.0T"),
        (1023, "1023B"),
    ] {
        assert_eq!(compact_bytes(bytes), expected);
    }
}

fn fit(value: &str, width: usize) -> String {
    let (clipped, used) = clip(value, width);
    format!("{clipped}{}", " ".repeat(width - used))
}

fn fit_name(name: &str, width: usize) -> String {
    if name.width() <= width || width < 3 {
        return fit(name, width);
    }
    // Device numbers and process roles often differ only at the end.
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

fn clip(value: &str, width: usize) -> (Cow<'_, str>, usize) {
    let display = value.width();
    if display <= width {
        return (Cow::Borrowed(value), display);
    }
    if width == 0 {
        return (Cow::Borrowed(""), 0);
    }
    let mut end = 0;
    let mut available = width - 1;
    for (index, grapheme) in value.grapheme_indices(true) {
        let Some(remaining) = available.checked_sub(grapheme.width()) else {
            break;
        };
        available = remaining;
        end = index + grapheme.len();
    }
    (Cow::Owned(format!("{}…", &value[..end])), width - available)
}

fn key_guide(frame: &mut Frame, area: Rect, offset: usize, color: bool) -> usize {
    let (heading, body) = top(area, 1);
    let (body, footer) = top(body, body.height - 1);
    // Keep each shortcut and its action together at the 24-column floor.
    let rows = [
        ("", "Processes"),
        ("↑↓ / jk", "Select process"),
        ("Home/End", "First/last row"),
        ("Enter", "Inspect process"),
        ("s", "Cycle sort key"),
        ("r", "Reverse sort"),
        ("p", "Pause list"),
        ("F", "Follow process"),
        ("PgUp/Dn", "Page processes"),
        ("t", "Toggle tree"),
        ("←/→", "Fold Σ / open"),
        ("/ or f", "Filter by name"),
        ("/pid:", "Exact PID"),
        ("/user:", "User or UID"),
        ("⌫", "Erase one char"),
        ("Esc", "Clear filter"),
        ("", "While typing a filter"),
        ("↑↓", "Select match"),
        ("Enter", "Apply filter"),
        ("Esc", "Cancel edit"),
    ];
    let focused = [
        ("", "Views · repeat to exit"),
        ("g", "System graphs"),
        ("h", "15/30/60s span"),
        ("c", "Logical CPUs"),
        ("v", "GPU details"),
        ("d / n", "Disk / network"),
        ("f", "Disk: capacity"),
        ("↑↓ / jk", "Select device"),
        ("a", "All devices"),
        ("↑↓ / jk", "Scroll CPU/GPU"),
        ("", "Process details"),
        ("↑↓", "Switch process"),
        ("j / k", "Scroll down/up"),
        ("PgUp/Dn", "Page details"),
        ("Home/End", "Top/bottom"),
        ("/ or ⌫", "Edit filter"),
        ("Esc / b", "Go back"),
        ("CPU%", "100% = one core"),
        ("", "Anywhere outside filter"),
        ("?", "Toggle help"),
        ("q", "Back or quit"),
        ("Ctrl-C", "Quit"),
    ];
    let columns = body.width >= 52;
    let count = if columns {
        rows.len().max(focused.len())
    } else {
        rows.len() + focused.len()
    };
    let height = usize::from(body.height);
    let end = count.saturating_sub(height);
    let offset = offset.min(end);
    let progress = if end > 0 {
        format!("{}–{}/{count}", offset + 1, offset + height)
    } else {
        String::new()
    };
    title(frame, heading, "stop · keys", &progress, BOLD);
    for (index, (keys, action)) in rows.into_iter().chain(focused).enumerate() {
        let (x, row) = if columns && index >= rows.len() {
            (body.width / 2, index - rows.len())
        } else {
            (0, index)
        };
        if !(offset..offset + height).contains(&row) {
            continue;
        }
        let area = Rect::new(
            body.x + x,
            body.y + (row - offset) as u16,
            if columns { body.width / 2 } else { body.width },
            1,
        );
        let line = if keys.is_empty() {
            Line::styled(action, BOLD)
        } else {
            Line::from(vec![
                Span::styled(fit(keys, 8), palette::focus(color).patch(BOLD)),
                Span::raw(" "),
                Span::raw(action),
            ])
        };
        frame.render_widget(Paragraph::new(line), area);
    }
    let hint = if end > 0 {
        "↑↓ scroll · Esc/b back"
    } else {
        "Esc/b back"
    };
    frame.render_widget(Paragraph::new(Span::styled(hint, MUTED)), footer);
    end
}

fn controls(frame: &mut Frame, area: Rect, app: &App, scrollable: bool, color: bool) {
    let accent = palette::focus(color).patch(BOLD);
    let width = usize::from(area.width);
    if app.searching() {
        let input = safe(&app.filter);
        let context = if app.detail().is_some() {
            match app.visible.len() {
                1 => "1 row".into(),
                count => format!("{count} rows"),
            }
        } else {
            "↑↓ select".into()
        };
        let full = format!("{context} · ↵ apply · Esc cancel");
        let hint = if width >= full.width() + 3 + input.width().min(12) {
            full.as_str()
        } else if width >= 3 + input.width().min(10) + "↵ apply · Esc cancel".width() {
            "↵ apply · Esc cancel"
        } else {
            "↵ apply · Esc"
        };
        let space = width - hint.width() - 3;
        let clipped = input.width() > space;
        let tail: String = input
            .graphemes(true)
            .rev()
            .scan(space - usize::from(clipped), |remaining, grapheme| {
                *remaining = remaining.checked_sub(grapheme.width())?;
                Some(grapheme)
            })
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let label = if clipped {
            format!("/…{tail}▏")
        } else {
            format!("/{tail}▏")
        };
        title(frame, area, &label, hint, accent);
        return;
    }

    if app.at_overview() && app.follow_failed() {
        title(frame, area, "F: ID unverified", "? keys", MUTED);
        return;
    }

    // Help lists every binding. Here, spend space on complete, actionable
    // hints in priority order, never on a row of unexplained keys.
    let filtered = (app.at_overview() || app.detail().is_some()) && !app.filter.is_empty();
    let compact_detail = app.detail().is_some()
        && !filtered
        && width < "↑↓ select · jk scroll ? keys · q back".width();
    let mut end = if app.at_overview() && app.following.is_some() && width < 26 {
        "q quit"
    } else if app.at_overview() {
        "? keys · q quit"
    } else if compact_detail {
        "q back"
    } else {
        "? keys · q back"
    };
    let mut line = Line::default();
    if filtered {
        let query = format!("/{}", safe(&app.filter));
        // Reserve the longer suffix in both views so neither clipping nor spacing shifts.
        let full = "Esc clear · ? keys";
        let short = "Esc clear";
        let compact = width < query.width().min(12) + " · ⌫ edit ".width() + full.width();
        let reserved = if compact { short } else { full };
        if app.at_overview() {
            end = reserved;
        } else if compact {
            end = "q back";
        }
        let separator = if compact { " " } else { " · " };
        let room = width - reserved.width() - 1 - separator.width() - "⌫ edit".width();
        line.push_span(Span::styled(
            fit_name(&query, room).trim_end().to_owned(),
            BOLD,
        ));
        line.push_span(Span::styled(separator, MUTED));
        line.push_span(Span::styled("⌫", accent));
        line.push_span(Span::styled(" edit", MUTED));
    }
    let mut room = width - end.width() - 1 - line.width();
    let (active, action) = match &app.focus {
        Focus::Graphs => ("g", "graphs"),
        Focus::Cpus { .. } => ("c", "CPUs"),
        Focus::Gpu { .. } => ("v", "GPU"),
        Focus::Filesystems { .. } => ("d", "disk"),
        Focus::Activity(focus) => match focus.series().resource() {
            Resource::Disk => ("d", "disk"),
            Resource::Network => ("n", "net"),
        },
        _ => ("", ""),
    };
    let scroll = if room < "↑↓ scroll".width() {
        "more"
    } else {
        "scroll"
    };
    let select = if room < "↑↓ select".width() {
        "pick"
    } else {
        "select"
    };
    let mut hint = |key: &'static str, action: &'static str| {
        let separator = if line.spans.is_empty() { 0 } else { 3 };
        let cost = separator + key.width() + 1 + action.width();
        if cost > room {
            return;
        }
        room -= cost;
        if separator > 0 {
            line.push_span(Span::styled(" · ", MUTED));
        }
        let style = if key == active {
            SELECTION.patch(BOLD)
        } else {
            accent
        };
        line.push_span(Span::styled(key, style));
        line.push_span(Span::styled(format!(" {action}"), MUTED));
    };
    // The guide owns the full navigation map. Keep nearby actions here.
    match &app.focus {
        Focus::Overview => {
            // Make the way out of a mode visible even at keyboard height.
            if app.paused.is_some() {
                hint("p", "resume");
            }
            if app.following.is_some() {
                hint("F", "unfollow");
            }
            if !filtered {
                hint("/", "find");
            }
            hint("↵", "info");
            if app.tree.enabled {
                hint("←→", "fold");
            }
            hint("s", "sort");
            if app.paused.is_none() {
                hint("p", "pause");
            }
            hint("t", if app.tree.enabled { "list" } else { "tree" });
            if app.following.is_none() {
                hint("F", "follow");
            }
            hint("r", "reverse");
            hint("g", "graphs");
            hint("h", "span");
        }
        Focus::Filesystems { .. } => {
            hint("↑↓", select);
            hint("f", "I/O");
            hint(active, action);
        }
        Focus::Activity(_) => {
            hint("↑↓", select);
            if active == "d" {
                hint("f", "space");
            }
            if app.activity_name().is_some() {
                hint("a", "all");
            }
            hint(active, action);
            hint("h", "span");
        }
        Focus::Process(_) => {
            hint("↑↓", if compact_detail { "pick" } else { "select" });
            if scrollable {
                hint("jk", if compact_detail { "more" } else { "scroll" });
            }
            if !filtered {
                hint("/", "find");
            }
            hint("h", "span");
        }
        Focus::Graphs => {
            hint("h", "span");
            hint("g", "graphs");
            hint("c", "CPUs");
            hint("v", "GPU");
            hint("d", "disk");
            hint("n", "net");
        }
        Focus::Cpus { .. } | Focus::Gpu { .. } => {
            if scrollable {
                hint("↑↓", scroll);
            }
            hint(active, action);
            hint("h", "span");
        }
    }
    title_line(frame, area, line, end);
}
