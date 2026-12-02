use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use stop::model::{ProcessInfo, SortKey, format_bytes_parts};
use stop::output::safe;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::state::{App, Detail, Metric};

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
    let (body, footer) = top(
        body,
        body.height - footer_height(area, app, detail.is_some()),
    );
    let mode = if app.graphs() {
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
    let caption = if area.width >= 30 {
        format!("stop / {mode}")
    } else {
        mode.into()
    };
    title(frame, header, &caption, status, BOLD);

    if app.graphs() {
        charts(frame, body, app, color);
    } else if let Some(detail) = detail.filter(|_| body.width < 90) {
        process_detail(frame, body, detail);
    } else {
        // Grow the plots with the terminal, but leave at least one process
        // row at the compact floor.
        let chart_height = if body.width >= 64 {
            (body.height / 3 + 2).clamp(4, 12)
        } else {
            2 * (body.height / 6 + 1).clamp(2, 6)
        };
        let (graphs, inventory) = top(body, chart_height);
        charts(frame, graphs, app, color);
        if let Some(detail) = detail {
            let table_width = (u32::from(inventory.width) * 3 / 5) as u16;
            let (table, _, detail_area) = across(inventory, table_width, 2);
            processes(frame, table, app);
            process_detail(frame, detail_area, detail);
        } else {
            processes(frame, inventory, app);
        }
    }
    controls(frame, footer, app, detail.is_some());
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

fn charts(frame: &mut Frame, area: Rect, app: &App, color: bool) {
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
    let (label, accent) = match metric {
        Metric::Cpu => (
            format!(
                "CPU  {}",
                system
                    .and_then(|m| m.cpu_percent)
                    .map_or_else(|| "—".into(), |v| format!("{v:.1}%"))
            ),
            Color::Cyan,
        ),
        Metric::Ram => (
            format!(
                "RAM  {}",
                system.filter(|m| m.memory_total_bytes > 0).map_or_else(
                    || "—".into(),
                    |m| {
                        let (used, used_unit) = format_bytes_parts(m.memory_used_bytes);
                        let (total, total_unit) = format_bytes_parts(m.memory_total_bytes);
                        if used_unit == total_unit {
                            format!("{used} / {total} {total_unit}")
                        } else {
                            format!("{used} {used_unit} / {total} {total_unit}")
                        }
                    }
                )
            ),
            Color::Green,
        ),
    };
    let (heading, plot) = top(area, 1);
    let style = if color {
        Style::new().fg(accent)
    } else {
        Style::new()
    };
    title(
        frame,
        heading,
        &label,
        "60s",
        style.add_modifier(Modifier::BOLD),
    );
    let width = usize::from(plot.width);
    let bins = app.peaks(metric, width.min(60));
    const BLOCKS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let height = i32::from(plot.height);
    for row in 0..height {
        let line: String = (0..width)
            .map(|col| {
                let Some(value) = bins[col * bins.len() / width] else {
                    return ' ';
                };
                let level = (value.clamp(0.0, 100.0) * (height * 8) as f32 / 100.0).round() as i32;
                if level == 0 && row + 1 == height {
                    // A measured zero (or sub-cell load) is not an empty bucket.
                    '·'
                } else {
                    BLOCKS[(level - (height - row - 1) * 8).clamp(0, 8) as usize]
                }
            })
            .collect();
        let y = plot.y + row as u16;
        frame.render_widget(
            Paragraph::new(Span::styled(line, style)),
            Rect::new(plot.x, y, plot.width, 1),
        );
    }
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
    let cols = Columns::new(area.width);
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
    fn new(width: u16) -> Self {
        let pid = width >= 30;
        let user = width >= 50;
        let ppid = width >= 76;
        let state = width >= 96;
        Self {
            name: usize::from(width)
                - (1 + 2 + Self::CPU + Self::RSS)
                - usize::from(pid) * (1 + Self::PID)
                - usize::from(user) * (1 + Self::USER)
                - usize::from(ppid) * (1 + Self::PID)
                - usize::from(state) * (1 + Self::STATE),
            pid,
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
            "{marker}{pid}{} {cpu:>cw$} {rss:>rw$}",
            fit(&name, self.name),
            cw = Self::CPU,
            rw = Self::RSS
        );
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

fn footer_height(area: Rect, app: &App, detail: bool) -> u16 {
    let two_lines = area.height >= 12 && (area.width < 56 || !app.filter.is_empty());
    1 + u16::from(two_lines && !app.searching() && !app.graphs() && !detail)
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
    } else if app.graphs() || detail {
        vec![Line::styled("Esc/b back    q quit", MUTED)]
    } else if !app.filter.is_empty() && area.height == 1 {
        let hint = "Esc clear";
        let label = fit(&format!("/{}", safe(&app.filter)), width - hint.width() - 1);
        title(frame, area, &label, hint, BOLD);
        return;
    } else if !app.filter.is_empty() {
        vec![
            Line::styled(format!("/{}", safe(&app.filter)), BOLD),
            Line::styled("↑↓/jk ↵info s sort  Esc clear", MUTED),
        ]
    } else if area.height > 1 {
        vec![
            Line::styled("↑↓/jk move  / filter  ↵ info", MUTED),
            Line::styled("g graphs    s sort    q quit", MUTED),
        ]
    } else if width < 56 {
        vec![Line::styled("↑↓  /filter  ↵info  q", MUTED)]
    } else {
        vec![Line::styled(
            "↑↓/jk move  / filter  ↵ info  g graphs  s sort  q quit",
            MUTED,
        )]
    };
    frame.render_widget(Paragraph::new(lines), area);
}
