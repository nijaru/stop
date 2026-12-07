use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};
use stop::model::{ProcessInfo, SortKey, format_bytes_parts};
use stop::output::safe;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::activity::Resource;
use super::state::{ActivitySeries, App, Detail};

mod activity;
mod cpus;
mod detail;
mod filesystems;
mod gpu;
mod graph;
mod host;
use super::tree::{Branch, Row};
use graph::{INLINE_LABEL_WIDTH, SystemChart, desktop_system, system};

const MIN_WIDTH: u16 = 24;
const MIN_HEIGHT: u16 = 9;
const MUTED: Style = Style::new().add_modifier(Modifier::DIM);
const BOLD: Style = Style::new().add_modifier(Modifier::BOLD);

/// Return the last scroll offset of the visible view. Layout determines the
/// limit; the app owns the user's scroll position.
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
        } else {
            "Resize to 24 × 9\nb back · q quit"
        };
        frame.render_widget(Paragraph::new(message).wrap(Wrap { trim: true }), notice);
        // A phone's keyboard can temporarily push the overview off-screen.
        if searching {
            controls(frame, input, app, false);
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
            processes(frame, rows, app);
            0
        };
        controls(frame, footer, app, detail.is_some());
        return end;
    }
    let (header, body) = top(area, 1);
    let (body, footer) = top(body, body.height - 1);
    let wide = body.width >= 96 && body.height >= 19;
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
        "data delayed"
    } else if app.reading.is_none() {
        "collecting…"
    } else {
        "live · 1s"
    };
    let host = app.reading.as_ref().map(|reading| &reading.host);
    let caption = if (mode == "overview" && wide || app.graphs())
        && let Some(host) = host
    {
        let width = usize::from(header.width).saturating_sub(status.width() + 1);
        if app.graphs() {
            host.name.as_deref().map_or_else(
                || "stop / graphs".into(),
                |name| fit(&safe(name), width).trim_end().into(),
            )
        } else {
            host::overview(host, width)
        }
    } else if mode == "overview"
        && area.width >= 40
        && let Some(name) = host.and_then(|host| host.name.as_deref())
    {
        let width = usize::from(header.width) - status.width() - 1;
        let label = format!("{} · 60s", safe(name));
        fit(&label, width).trim_end().into()
    } else if let Some(name) = app.activity_name() {
        let name = safe(name);
        let heading = format!("{mode} / {name}");
        let width = usize::from(area.width);
        if heading.width() <= width {
            heading
        } else {
            activity::fit_name(&name, width).trim_end().to_owned()
        }
    } else if mode == "GPU" {
        "GPU · 60s".into()
    } else if mode == "overview" && !wide {
        "stop · 60s".into()
    } else if area.width >= 30 {
        format!("stop / {mode}")
    } else {
        mode.into()
    };
    title(frame, header, &caption, status, BOLD);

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
    } else {
        if app.searching() && body.height < 12 {
            processes(frame, body, app);
        } else {
            stacked(frame, body, app, color);
        }
        0
    };
    controls(frame, footer, app, detail.is_some());
    end
}

fn desktop(
    frame: &mut Frame,
    body: Rect,
    app: &App,
    detail: Option<Detail<'_>>,
    color: bool,
) -> usize {
    let (primary, lower) = top(body, (body.height / 4).clamp(6, 10));
    let graphics = gpu::busiest(app);
    let count = if graphics.is_some() { 3 } else { 2 };
    let (cpu, _, rest) = across(primary, (primary.width - count + 1) / count, 1);
    let (ram, gpu) = if let Some(summary) = graphics {
        let (ram, _, gpu) = across(rest, (rest.width - 1) / 2, 1);
        (ram, Some((gpu, summary)))
    } else {
        (rest, None)
    };
    let cpu = desktop_panel(frame, cpu);
    let ram = desktop_panel(frame, ram);
    // Match the GPU's memory line, or leave four plot rows for the scale.
    let footer = gpu.is_some() || cpu.height >= 6;
    desktop_system(frame, cpu, app, SystemChart::Cpu, color, footer);
    desktop_system(frame, ram, app, SystemChart::Ram, color, footer);
    if let Some((area, summary @ (_, _, device))) = gpu {
        let gpu_area = desktop_panel(frame, area);
        let (chart, memory) = top(gpu_area, gpu_area.height - 1);
        gpu::overview(frame, chart, app, summary, color, INLINE_LABEL_WIDTH);
        gpu::memory(frame, memory, device, color);
    }

    // Leave 36 columns inside the rail for side-by-side I/O directions.
    let (rail, _, inventory) = across(lower, (lower.width / 3).clamp(40, 64), 1);
    let (disk, net) = top(rail, rail.height / 2);
    let disk = desktop_panel(frame, disk);
    let net = desktop_panel(frame, net);
    activity::history(
        frame,
        disk,
        app,
        ActivitySeries::Total(Resource::Disk),
        color,
    );
    activity::history(
        frame,
        net,
        app,
        ActivitySeries::Total(Resource::Network),
        color,
    );
    if let Some(detail) = detail {
        let detail_width = (inventory.width / 5 * 2).clamp(26, 44);
        let (table, _, detail_area) = across(inventory, inventory.width - detail_width - 1, 1);
        let table = desktop_panel(frame, table);
        let detail_area = desktop_panel(frame, detail_area);
        processes(frame, table, app);
        detail::render(frame, detail_area, detail, app)
    } else {
        let inventory = desktop_panel(frame, inventory);
        processes(frame, inventory, app);
        0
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

fn stacked(frame: &mut Frame, body: Rect, app: &App, color: bool) {
    let graphics = gpu::busiest(app);
    let summary_rows = if body.width >= 64 { 1 } else { 2 };
    // Keep the I/O summary and two process rows before expanding the plots
    // on GPU hosts. On other hosts keep one more process row.
    let minimum = if graphics.is_some() { 4 } else { 5 };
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
    let label = graphics.map_or(INLINE_LABEL_WIDTH, |(_, count, _)| {
        gpu::inline_label_width(count)
    });
    let (cpu, rest) = top(body, rows);
    let (ram, mut area) = top(rest, rows);
    system(frame, cpu, app, SystemChart::Cpu, color, label);
    system(frame, ram, app, SystemChart::Ram, color, label);
    if let Some(summary @ (_, _, device)) = graphics {
        let (chart, rest) = top(area, rows);
        gpu::overview(frame, chart, app, summary, color, label);
        area = rest;
        if area.height > reserved {
            let (memory, rest) = top(area, 1);
            gpu::memory(frame, memory, device, color);
            area = rest;
        }
    }
    if area.height >= reserved {
        let (traffic, inventory) = top(area, summary_rows);
        activity::overview(frame, traffic, app, color);
        area = inventory;
    }
    processes(frame, area, app);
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
    if label.width() + suffix.width() < usize::from(area.width) {
        frame.render_widget(
            Paragraph::new(Span::styled(suffix, MUTED)).alignment(Alignment::Right),
            area,
        );
    }
    frame.render_widget(Paragraph::new(Span::styled(label, style)), area);
}

fn processes(frame: &mut Frame, area: Rect, app: &App) {
    let (heading, rows) = top(area, 1);
    let data = app.reading.as_ref().map(|r| &r.data);
    let count = app.visible.len();
    let label = if app.tree.enabled {
        "Tree"
    } else {
        "Processes"
    };
    let displayed = if app.filter.is_empty() && !app.tree.enabled {
        data.map_or_else(
            || label.into(),
            |d| format!("{label} {}", d.total_processes),
        )
    } else {
        format!("{label} {count}/{}", data.map_or(0, |d| d.total_processes))
    };
    let sort = match app.sort {
        SortKey::Cpu => "CPU ↓",
        SortKey::Mem => "RAM ↓",
        _ => "PID ↑",
    };
    title(frame, heading, &displayed, sort, BOLD);
    let (labels, rows) = top(rows, 1);
    let cols = Columns::new(area.width, app.sort);
    frame.render_widget(Paragraph::new(cols.row(None, false).style(MUTED)), labels);
    let Some(data) = data else {
        frame.render_widget(Paragraph::new("Collecting processes…"), rows);
        return;
    };
    if count == 0 {
        frame.render_widget(Paragraph::new("No matching processes"), rows);
        return;
    }
    let selected = app.cursor();
    let height = usize::from(rows.height);
    let offset = selected
        .saturating_sub(height / 2)
        .min(count.saturating_sub(height));
    let lines: Vec<_> = app
        .visible
        .iter()
        .enumerate()
        .skip(offset)
        .take(height)
        .map(|(rank, row)| cols.row(Some((&data.processes[row.index], *row)), rank == selected))
        .collect();
    frame.render_widget(Paragraph::new(lines), rows);
}

struct Columns {
    name: usize,
    pid: bool,
    rss: bool,
    user: bool,
    ppid: bool,
    state: bool,
}

impl Columns {
    const PID: usize = 7; // Linux pid_max <= 2^22; macOS PIDs are smaller.
    const CPU: usize = 6;
    const RSS: usize = 7;
    const USER: usize = 13;
    const STATE: usize = 10;
    fn new(width: u16, sort: SortKey) -> Self {
        // At phone widths, use the PID column only when it is the ranking key.
        let pid = width >= 40 || sort == SortKey::Pid;
        let rss = width >= 40 || sort != SortKey::Pid;
        let user = width >= 56;
        let ppid = width >= 76;
        let state = width >= 96;
        Self {
            name: usize::from(width)
                - (1 + 1 + Self::CPU)
                - usize::from(pid) * (1 + Self::PID)
                - usize::from(rss) * (1 + Self::RSS)
                - usize::from(user) * (1 + Self::USER)
                - usize::from(ppid) * (1 + Self::PID)
                - usize::from(state) * (1 + Self::STATE),
            pid,
            rss,
            user,
            ppid,
            state,
        }
    }

    fn row(&self, record: Option<(&ProcessInfo, Row)>, selected: bool) -> Line<'static> {
        let process = record.map(|(process, _)| process);
        let name = record.map_or("NAME".into(), |(p, row)| {
            if row.depth == 0 && row.branch == Branch::Leaf {
                return safe(&p.name);
            }
            let depth = row.depth * 2;
            let indent = depth.min(self.name.saturating_sub(10).max(1));
            let branch = match row.branch {
                Branch::Leaf => '·',
                Branch::Open => '▾',
                Branch::Closed => '▸',
            };
            let guide = if depth > indent {
                format!("…{}", " ".repeat(indent - 1))
            } else {
                " ".repeat(indent)
            };
            format!("{guide}{branch} {}", safe(&p.name))
        });
        let cpu = process.map_or("CPU%".into(), |p| cpu_value(p.cpu_percent));
        let rss = process.map_or("RAM".into(), |p| {
            p.rss_bytes.map_or("—".into(), compact_bytes)
        });
        let marker = if selected { '›' } else { ' ' };
        let pid = if self.pid {
            let pid = process.map_or("PID".into(), |p| p.pid.to_string());
            format!("{pid:>width$} ", width = Self::PID)
        } else {
            String::new()
        };
        let mut line = format!(
            "{marker}{pid}{} {cpu:>cw$}",
            fit(&name, self.name),
            cw = Self::CPU
        );
        if self.rss {
            line.push_str(&format!(" {rss:>width$}", width = Self::RSS));
        }
        if self.user {
            let user = process.map_or("USER".into(), |p| {
                safe(p.user.as_deref().or(p.uid.as_deref()).unwrap_or("—"))
            });
            line.push(' ');
            line.push_str(&fit(&user, Self::USER));
        }
        if self.ppid {
            let ppid = process.map_or("PPID".into(), |p| {
                p.ppid.map_or("—".into(), |pid| pid.to_string())
            });
            line.push_str(&format!(" {ppid:>pw$}", pw = Self::PID));
        }
        if self.state {
            let state = process.map_or("STATE", |p| p.state.as_str());
            line.push(' ');
            line.push_str(&fit(state, Self::STATE));
        }
        let line = Line::raw(line);
        if selected {
            line.style(Style::new().add_modifier(Modifier::REVERSED))
        } else {
            line
        }
    }
}

fn cpu_value(value: Option<f32>) -> String {
    match value.filter(|n| n.is_finite()) {
        Some(value) if value < 1000.0 => format!("{value:.1}"),
        Some(value) => format!("{value:.0}"),
        None => "—".into(),
    }
}

fn compact_bytes(value: u64) -> String {
    let (amount, unit) = format_bytes_parts(value);
    format!("{amount}{}", unit.as_bytes()[0] as char)
}

fn fit(value: &str, width: usize) -> String {
    let display = value.width();
    if display <= width {
        return format!("{value}{}", " ".repeat(width - display));
    }
    let mut clipped = String::new();
    let mut available = width - 1;
    for grapheme in value.graphemes(true) {
        let Some(remaining) = available.checked_sub(grapheme.width()) else {
            break;
        };
        available = remaining;
        clipped.push_str(grapheme);
    }
    format!("{clipped}…{}", " ".repeat(available))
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
        ("s", "CPU / RAM / PID"),
        ("t", "Toggle tree"),
        ("←/→", "Fold/open"),
        ("/", "Filter by name"),
        ("Esc", "Clear filter"),
        ("", "While typing a filter"),
        ("↑↓", "Select match"),
        ("Enter", "Apply filter"),
        ("Esc", "Cancel edit"),
        ("", "Focused views"),
        ("g", "CPU/RAM + swap"),
        ("c", "Graphs: CPUs"),
        ("v", "GPUs and engines"),
        ("d / n", "Disk / network"),
        ("f", "Disk: capacity"),
        ("↑↓ / jk", "Select device"),
        ("a", "All devices"),
        ("↑↓ / jk", "Scroll command"),
        ("Esc / b", "Go back"),
        ("", "Anywhere outside filter"),
        ("?", "Toggle help"),
        ("q", "Quit"),
    ];
    let count = rows.len();
    let height = usize::from(body.height);
    let end = count.saturating_sub(height);
    let offset = offset.min(end);
    let progress = if end > 0 {
        format!("{}–{}/{count}", offset + 1, offset + height)
    } else {
        String::new()
    };
    title(frame, heading, "stop · keys", &progress, BOLD);
    for ((keys, action), y) in rows.into_iter().skip(offset).zip(body.y..body.bottom()) {
        let area = Rect::new(body.x, y, body.width, 1);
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

fn controls(frame: &mut Frame, area: Rect, app: &App, detail: bool) {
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
    } else if app.filesystem_cursor().is_some() {
        vec![Line::styled("↑↓ select  b I/O  ? q", MUTED)]
    } else if app.active_resource() == Some(Resource::Disk) {
        vec![Line::styled(
            if width >= 43 {
                "↑↓ select  a all  f capacity  b back  ? q"
            } else {
                "↑↓ a all f space b ? q"
            },
            MUTED,
        )]
    } else if app.active_resource() == Some(Resource::Network) {
        vec![Line::styled(
            if width >= 41 {
                "↑↓ select  a all  d/n  b back  ? help  q"
            } else {
                "↑↓ a all d/n b back ? q"
            },
            MUTED,
        )]
    } else if detail {
        vec![Line::styled("↑↓ scroll  b back  ? q", MUTED)]
    } else if app.cpu_offset().is_some() {
        vec![Line::styled("↑↓ scroll  b graphs ? q", MUTED)]
    } else if app.gpu_offset().is_some() {
        vec![Line::styled("↑↓ scroll  b back  ? q", MUTED)]
    } else if app.graphs() {
        vec![Line::styled("c CPUs v GPU b back ? q", MUTED)]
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
        vec![Line::styled("←→ fold  t list / s ? q", MUTED)]
    } else if width < 38 {
        let shortcuts = if gpu::busiest(app).is_some() {
            "↑↓ / ↵ d/n g v GPU ? q"
        } else {
            "↑↓ / ↵ d/n g t ? help q"
        };
        vec![Line::styled(shortcuts, MUTED)]
    } else if width < 76 {
        let shortcuts = if gpu::busiest(app).is_some() {
            "↑↓ /find ↵info t d/n g v GPU ? help q"
        } else {
            "↑↓ /find ↵info t tree d/n g s ? help q"
        };
        vec![Line::styled(shortcuts, MUTED)]
    } else {
        vec![Line::styled(
            "↑↓/jk /filter ↵info s sort t tree d disk n net g graphs v GPU ? help q quit",
            MUTED,
        )]
    };
    frame.render_widget(Paragraph::new(lines), area);
}
