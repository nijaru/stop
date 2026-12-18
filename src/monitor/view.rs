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
use super::state::{ActivitySeries, App, Detail, Metric};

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
const MUTED: Style = Style::new().add_modifier(Modifier::DIM);
// Headings occupy a dim panel border. Explicitly clear its inherited dimness.
const BOLD: Style = Style::new()
    .remove_modifier(Modifier::DIM)
    .add_modifier(Modifier::BOLD);

/// Return the process page size on the overview or the maximum scroll
/// offset in a focused view. The app owns the cursor and scroll position.
pub(super) fn render(frame: &mut Frame, app: &App, color: bool) -> usize {
    let area = frame.area();
    if let Some(offset) = app.help_offset
        && area.width >= MIN_WIDTH
        && area.height >= 3
    {
        return key_guide(frame, area, offset);
    }
    let detail = app.detail();
    let series = app.activity_series();
    let filesystem_cursor = app.filesystem_cursor();
    let cpu_offset = app.cpu_offset();
    let gpu_offset = app.gpu_offset();
    let short_view = area.height >= 4 && !app.graphs() && series.is_none();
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
            controls(frame, input, app, false, false);
        }
        return 0;
    }
    if area.height < MIN_HEIGHT {
        let (rows, footer) = top(area, area.height - 1);
        let end = if let Some(cursor) = filesystem_cursor {
            filesystems::render(frame, rows, app, cursor)
        } else if let Some(offset) = cpu_offset {
            cpus::render(frame, rows, app, offset, color)
        } else if let Some(offset) = gpu_offset {
            gpu::render(frame, rows, app, offset, color)
        } else if let Some(detail) = detail {
            detail::render(frame, rows, detail, app)
        } else {
            processes::render(frame, rows, app, false)
        };
        controls(frame, footer, app, detail.is_some(), end > 0);
        return end;
    }
    let (header, body) = top(area, 1);
    let (body, footer) = top(body, body.height - 1);
    let wide = body.width >= 96;
    let mode = if gpu_offset.is_some() {
        "GPU"
    } else if cpu_offset.is_some() {
        "CPU"
    } else if filesystem_cursor.is_some() {
        "Filesystems"
    } else if let Some(series) = series {
        series.resource().name()
    } else if app.graphs() {
        "graphs"
    } else if detail.is_some() {
        "process"
    } else {
        "overview"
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
        && area.width >= 40
        && let Some(name) = host.and_then(|host| host.name.as_deref())
    {
        let span = format!(" · {}s", app.window_secs());
        let host = fit_name(&safe(name), caption_width.saturating_sub(span.width()));
        format!("{}{span}", host.trim_end())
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
        let model = fit_name(
            &model,
            room.saturating_sub(window.width() + topology.width()),
        );
        format!("{}{topology}{window}", model.trim_end())
    } else if mode == "GPU" || mode == "CPU" {
        format!("{mode} · {}s", app.window_secs())
    } else if mode == "overview" && !wide {
        format!("stop · {}s", app.window_secs())
    } else if (area.width >= 30 || app.graphs()) && mode.width() + "stop / ".len() <= caption_width
    {
        format!("stop / {mode}")
    } else {
        mode.into()
    };
    heading(frame, header, Line::styled(caption, BOLD), status);

    let end = if let Some(cursor) = filesystem_cursor {
        filesystems::render(frame, body, app, cursor)
    } else if let Some(offset) = cpu_offset {
        cpus::render(frame, body, app, offset, color)
    } else if let Some(offset) = gpu_offset {
        gpu::render(frame, body, app, offset, color)
    } else if let Some(series) = series {
        activity::focused(frame, body, app, series, color);
        0
    } else if app.graphs() {
        graph::expanded(frame, body, app, color);
        0
    } else if wide {
        desktop(frame, body, app, detail, color)
    } else if let Some(detail) = detail {
        detail::render(frame, body, detail, app)
    } else if app.searching() && body.height < 12 {
        processes::render(frame, body, app, false)
    } else {
        stacked(frame, body, app, color)
    };
    controls(frame, footer, app, detail.is_some(), end > 0);
    end
}

fn desktop(
    frame: &mut Frame,
    body: Rect,
    app: &App,
    detail: Option<&Detail>,
    color: bool,
) -> usize {
    let rail_width = (u32::from(body.width) * 3 / 8) as u16;
    let (rail, _, inventory) = across(body, rail_width, 1);
    monitoring(frame, rail, app, color);
    if let Some(detail) = detail {
        if inventory.height < 11 {
            let area = desktop_panel(frame, inventory);
            return detail::render(frame, area, detail, app);
        }
        let (cap, _) = top(inventory, (inventory.height / 2).clamp(7, 14));
        let (end, used) = detail::panel(frame, cap, detail, app);
        let (_, table) = top(inventory, used);
        let table = desktop_panel(frame, table);
        processes::render(frame, table, app, color);
        end
    } else {
        let inventory = desktop_panel(frame, inventory);
        processes::render(frame, inventory, app, color)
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
    let budget = rail.height - mount - if histories { 12 } else { 2 };
    let traces = [Metric::Swap, Metric::Cache]
        .into_iter()
        .filter(|metric| app.peaks(*metric, 1).iter().any(Option::is_some))
        .count() as u16;
    // Grow the main plots together, reserving one row per available RAM
    // trace first. Beyond the preferred size, share space with I/O as well.
    let trace_rows = budget.saturating_sub(7 * count).min(traces);
    let surplus = budget.saturating_sub(10 * count + trace_rows);
    let io_extra = if histories {
        surplus / (count + 2) * 2
    } else {
        0
    };
    let main = budget - trace_rows - io_extra;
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
        gpu::memory(frame, memory, summary, color);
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
    processes::render(frame, area, app, false)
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
            gpu::memory(frame, memory, summary, color);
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

fn key_guide(frame: &mut Frame, area: Rect, offset: usize) -> usize {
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
        ("p", "Pause/resume"),
        ("PgUp/Dn", "Page processes"),
        ("t", "Toggle tree"),
        ("←/→", "Fold Σ / open"),
        ("/ or f", "Filter by name"),
        ("/pid:", "Exact PID"),
        ("/user:", "User or UID"),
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
        ("↑↓ / jk", "Scroll details"),
        ("Esc / b", "Go back"),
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
                Span::styled(fit(keys, 8), MUTED),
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

fn controls(frame: &mut Frame, area: Rect, app: &App, detail: bool, scrollable: bool) {
    let width = usize::from(area.width);
    let lines = if app.searching() {
        let hint = if width >= 30 {
            "↑↓ ↵ apply · Esc"
        } else {
            "↵ apply · Esc"
        };
        let input = safe(&app.filter);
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
        title(frame, area, &label, hint, BOLD);
        return;
    } else if !app.at_overview() {
        let action = if app.filesystem_cursor().is_some() {
            "↑↓ select  f I/O"
        } else if app.active_resource() == Some(Resource::Disk) {
            if width >= 44 {
                "↑↓ select  a all  f capacity"
            } else {
                "↑↓ a all f space"
            }
        } else if app.active_resource() == Some(Resource::Network) {
            "↑↓ select  a all"
        } else if scrollable {
            "↑↓ scroll"
        } else {
            ""
        };
        let back = if action.width() + 10 <= width {
            "b back  ?"
        } else {
            "b ?"
        };
        let mut hints = action.to_owned();
        if app.filesystem_cursor().is_none() && !detail {
            let room = width - back.len() - 1;
            let related = if app.graphs() {
                "c CPUs  v GPU  h span"
            } else if app.cpu_offset().is_some() {
                "g graphs  v GPU  h span"
            } else if app.gpu_offset().is_some() {
                "g graphs  c CPUs  h span"
            } else if app.active_resource() == Some(Resource::Disk) {
                "n net  h span"
            } else {
                "d disk  h span"
            };
            for options in [related, "h span"] {
                let label = if action.is_empty() {
                    options.to_owned()
                } else {
                    format!("{action}  {options}")
                };
                if label.width() <= room {
                    hints = label;
                    break;
                }
            }
        }
        title(frame, area, &hints, back, MUTED);
        return;
    } else if !app.filter.is_empty() {
        let hint = if width < 32 {
            "Esc clear  ?"
        } else {
            "Esc clear  ? help"
        };
        let label = fit(&format!("/{}", safe(&app.filter)), width - hint.width() - 1);
        title(frame, area, &label, hint, BOLD);
        return;
    } else if app.tree.enabled {
        vec![Line::styled("←→ fold t list / f s ? q", MUTED)]
    } else if width < 38 {
        let shortcuts = match (gpu::busiest(app).is_some(), width) {
            (true, 26..) => "↑↓ / f ↵ d/n g c v GPU ? q",
            (true, _) => "↑↓ / f ↵ dn gc v GPU ? q",
            (false, 25..) => "↑↓ / f ↵ d/n g c ? help q",
            (false, _) => "↑↓ / f ↵ d/n g c ? q",
        };
        vec![Line::styled(shortcuts, MUTED)]
    } else if width < 91 {
        let shortcuts = if gpu::busiest(app).is_some() {
            "↑↓ / f find ↵info t d/n g c v GPU ? q"
        } else {
            "↑↓ / f find ↵info t tree d/n g c s ? q"
        };
        vec![Line::styled(shortcuts, MUTED)]
    } else {
        let keys = [
            ("↑↓/jk", " move"),
            ("/ f", " filter"),
            ("↵", " info"),
            ("s", " sort"),
            ("t", " tree"),
            ("d", " disk"),
            ("n", " net"),
            ("g", " graphs"),
            ("c", " CPUs"),
            ("v", " GPU"),
            ("?", " help"),
            ("q", " quit"),
        ];
        let gap = if width >= 102 { "  " } else { " " };
        let mut spans = Vec::with_capacity(keys.len() * 3);
        for (key, label) in keys {
            if !spans.is_empty() {
                spans.push(Span::raw(gap));
            }
            spans.push(Span::styled(key, BOLD));
            spans.push(Span::styled(label, MUTED));
        }
        vec![Line::from(spans)]
    };
    frame.render_widget(Paragraph::new(lines), area);
}
