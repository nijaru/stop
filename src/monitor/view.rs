use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use stop::model::{ProcessInfo, SortKey, format_bytes_parts};
use stop::output::safe;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::activity::Resource;
use super::state::{App, Detail};

mod activity;
mod graph;
use graph::{SystemChart, charts, system};

const MIN_WIDTH: u16 = 24;
const MIN_HEIGHT: u16 = 9;
const MUTED: Style = Style::new().add_modifier(Modifier::DIM);
const BOLD: Style = Style::new().add_modifier(Modifier::BOLD);

pub(super) fn render(frame: &mut Frame, app: &App, color: bool) {
    let area = frame.area();
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        let searching = app.searching() && area.width >= MIN_WIDTH && area.height > 0;
        let (notice, input) = top(area, area.height - u16::from(searching));
        let message = if searching {
            "Resize to 24 × 9"
        } else {
            "Resize to 24 × 9\nq quit"
        };
        frame.render_widget(Paragraph::new(message).wrap(Wrap { trim: true }), notice);
        // A phone's keyboard can temporarily push the overview off-screen.
        if searching {
            controls(frame, input, app, false);
        }
        return;
    }
    let detail = app.detail();
    let (header, body) = top(area, 1);
    let (body, footer) = top(body, body.height - 1);
    let wide = body.width >= 96 && body.height >= 19;
    let resource = app.active_resource();
    let mode = if let Some(resource) = resource {
        resource.name()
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
    let caption = if mode == "overview" && !wide && stacked_chart_height(body) == 2 {
        "stop · 60s".into()
    } else if area.width >= 30 {
        format!("stop / {mode}")
    } else {
        mode.into()
    };
    title(frame, header, &caption, status, BOLD);

    if let Some(resource) = resource {
        activity::focused(frame, body, app, resource, color);
    } else if app.graphs() {
        charts(frame, body, app, color);
    } else if wide {
        desktop(frame, body, app, detail, color);
    } else if let Some(detail) = detail {
        process_detail(frame, body, detail);
    } else {
        stacked(frame, body, app, color);
    }
    controls(frame, footer, app, detail.is_some());
}

fn desktop(frame: &mut Frame, body: Rect, app: &App, detail: Option<Detail<'_>>, color: bool) {
    let (cpu, lower) = top(body, (body.height / 4).clamp(6, 10));
    system(frame, cpu, app, SystemChart::Cpu, color);

    let (rail, gap, inventory) = across(lower, (lower.width / 3).clamp(36, 64), 3);
    let (ram, traffic) = top(rail, (rail.height / 3).clamp(4, 9));
    let (disk, net) = top(traffic, traffic.height / 2);
    system(frame, ram, app, SystemChart::Ram, color);
    activity::history(frame, disk, app, Resource::Disk, color);
    activity::history(frame, net, app, Resource::Network, color);
    for row in gap.y..gap.bottom() {
        frame.buffer_mut()[(gap.x + 1, row)]
            .set_char('│')
            .set_style(MUTED);
    }

    if let Some(detail) = detail {
        let detail_width = (inventory.width / 5 * 2).clamp(24, 44);
        let (table, _, detail_area) = across(inventory, inventory.width - detail_width - 2, 2);
        processes(frame, table, app);
        process_detail(frame, detail_area, detail);
    } else {
        processes(frame, inventory, app);
    }
}

fn stacked(frame: &mut Frame, body: Rect, app: &App, color: bool) {
    let (graphs, lower) = top(body, stacked_chart_height(body));
    if graphs.height == 2 {
        let (cpu, ram) = top(graphs, 1);
        system(frame, cpu, app, SystemChart::Cpu, color);
        system(frame, ram, app, SystemChart::Ram, color);
    } else {
        charts(frame, graphs, app, color);
    }
    stacked_processes(frame, lower, app, color);
}

fn stacked_chart_height(body: Rect) -> u16 {
    // On tablets, spend surplus height on side-by-side graphs only after
    // reserving room for the rate strip, headers, and ten processes.
    if body.width >= 64 {
        body.height.saturating_sub(13).clamp(2, 8)
    } else {
        2
    }
}

fn stacked_processes(frame: &mut Frame, area: Rect, app: &App, color: bool) {
    let summary_rows = if area.width >= 64 { 1 } else { 2 };
    // Two headings plus at least three process rows after the rate summary.
    if area.height >= summary_rows + 5 {
        let (traffic, inventory) = top(area, summary_rows);
        activity::overview(frame, traffic, app, color);
        processes(frame, inventory, app);
    } else {
        processes(frame, area, app);
    }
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
    let displayed = if app.filter.is_empty() {
        data.map_or_else(
            || "Processes".into(),
            |d| format!("Processes {}", d.total_processes),
        )
    } else {
        format!(
            "Processes {count}/{}",
            data.map_or(0, |d| d.total_processes)
        )
    };
    let sort = match app.sort {
        SortKey::Cpu => "CPU ↓",
        SortKey::Mem => "RSS ↓",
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
        .map(|(rank, &index)| cols.row(Some(&data.processes[index]), rank == selected))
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

    fn row(&self, process: Option<&ProcessInfo>, selected: bool) -> Line<'static> {
        let name = process.map_or("NAME".into(), |p| safe(&p.name));
        let cpu = process.map_or("CPU%".into(), |p| cpu_value(p.cpu_percent));
        let rss = process.map_or("RSS".into(), |p| {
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

fn process_detail(frame: &mut Frame, area: Rect, detail: Detail<'_>) {
    let (heading, body) = top(area, 1);
    let record = match detail {
        Detail::Live(p) | Detail::Frozen(p) => p,
        Detail::Gone(pid) => {
            title(frame, heading, &format!("Process {pid}"), "", BOLD);
            frame.render_widget(
                Paragraph::new("Process no longer observed.\nThe PID may have been reused.")
                    .wrap(Wrap { trim: true }),
                body,
            );
            return;
        }
    };
    title(frame, heading, &format!("Process {}", record.pid), "", BOLD);
    let bytes = |value: Option<u64>| {
        value.map_or("—".into(), |n| {
            let (amount, unit) = format_bytes_parts(n);
            format!("{amount} {unit}")
        })
    };
    let cpu = record
        .cpu_percent
        .filter(|v| v.is_finite())
        .map_or("—".into(), |v| format!("{v:.1}%"));
    let mut lines = vec![
        Line::styled(fit(&safe(&record.name), usize::from(body.width)), BOLD),
        Line::raw(format!("CPU: {cpu}")),
        Line::raw(format!("RSS: {}", bytes(record.rss_bytes))),
        Line::raw(format!(
            "User: {}",
            safe(
                record
                    .user
                    .as_deref()
                    .or(record.uid.as_deref())
                    .unwrap_or("—")
            )
        )),
        Line::raw(format!("State: {}", safe(&record.state))),
        Line::raw(format!(
            "Parent PID: {}",
            record.ppid.map_or("—".into(), |p| p.to_string())
        )),
        Line::raw(format!("Virtual: {}", bytes(record.virtual_bytes))),
        Line::styled("CPU: one core = 100%", MUTED),
    ];
    if matches!(detail, Detail::Frozen(_)) {
        lines.insert(0, Line::styled("Identity unverified", MUTED));
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), body);
}

fn controls(frame: &mut Frame, area: Rect, app: &App, detail: bool) {
    let width = usize::from(area.width);
    let lines = if app.searching() {
        let hint = "↵ apply · Esc cancel";
        let input = safe(&app.filter);
        let space = width - hint.width() - 3;
        let tail: String = input
            .graphemes(true)
            .rev()
            .scan(space, |remaining, grapheme| {
                *remaining = remaining.checked_sub(grapheme.width())?;
                Some(grapheme)
            })
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let label = format!("/{tail}▏");
        title(frame, area, &label, hint, BOLD);
        return;
    } else if app.active_resource().is_some() {
        vec![Line::styled(
            if width >= 38 {
                "↑↓/jk scroll  d disk  n net  b back  q"
            } else {
                "↑↓  d/n  b back  q"
            },
            MUTED,
        )]
    } else if app.graphs() || detail {
        vec![Line::styled("Esc/b back    q quit", MUTED)]
    } else if !app.filter.is_empty() {
        let hint = "Esc clear";
        let label = fit(&format!("/{}", safe(&app.filter)), width - hint.width() - 1);
        title(frame, area, &label, hint, BOLD);
        return;
    } else if width < 30 {
        vec![Line::styled("↑↓ / ↵info d/n g s q", MUTED)]
    } else if width < 56 {
        vec![Line::styled("↑↓ /filter ↵info d/n g s q", MUTED)]
    } else {
        vec![Line::styled(
            "↑↓/jk /filter ↵info s sort  d disk n net g graphs q quit",
            MUTED,
        )]
    };
    frame.render_widget(Paragraph::new(lines), area);
}
