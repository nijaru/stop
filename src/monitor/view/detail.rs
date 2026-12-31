use std::cell::Ref;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use stop::model::format_bytes_parts;
use stop::output::{command_lines, safe};
use unicode_width::UnicodeWidthStr;

use super::super::state::{App, Command, Detail, Scroll, Status, WrappedCommand};
use super::graph::{normalize, paint, sparkline};
use super::{BOLD, MUTED, compact_bytes, cpu_value, fit, palette, title_line, top};

fn field(label: &'static str, value: String, style: Style) -> Line<'static> {
    let value_style = if value == "—" {
        MUTED
    } else {
        Style::default()
    };
    Line::from(vec![
        Span::styled(label, style),
        Span::styled(value, value_style),
    ])
}

#[derive(Clone, Copy)]
enum Layout {
    Page,
    Panel,
}

impl Layout {
    fn bytes(self, value: Option<u64>) -> String {
        let Some(n) = value else { return "—".into() };
        match self {
            Self::Panel => compact_bytes(n),
            Self::Page => {
                let (amount, unit) = format_bytes_parts(n);
                format!("{amount} {unit}")
            }
        }
    }
}

impl Detail {
    fn verified(&self) -> bool {
        !matches!(self.status, Status::Frozen)
    }

    fn label(&self) -> Option<&'static str> {
        match self.status {
            Status::Exited => Some("Exited"),
            Status::Unavailable(_) => Some("Unavailable"),
            Status::Frozen => Some("Snapshot"),
            Status::Live(_) => None,
        }
    }

    fn heading(&self, width: usize, layout: Layout, color: bool) -> Line<'static> {
        let mut line = Line::default();
        if let Some(status) = self.label() {
            let warning = if color {
                BOLD.fg(Color::LightYellow)
            } else {
                BOLD
            };
            line.push_span(Span::styled(status, warning));
            line.push_span(Span::styled(" · ", MUTED));
        }
        let pid = self.record.pid.to_string();
        let prefix = match layout {
            Layout::Panel => "Process ",
            Layout::Page if self.label().is_some() => {
                if line.width() + 4 + pid.len() <= width {
                    "PID "
                } else {
                    ""
                }
            }
            Layout::Page if 8 + pid.len() < width => "Process ",
            Layout::Page => "PID ",
        };
        line.push_span(Span::styled(format!("{prefix}{pid}"), MUTED));
        if matches!(layout, Layout::Panel) {
            let room = width.saturating_sub(line.width() + 1);
            let name = format!(" · {}", safe(&self.record.name));
            line.push_span(Span::styled(super::clip(&name, room).0.into_owned(), BOLD));
        }
        line
    }

    fn facts(&self, layout: Layout, color: bool) -> Vec<Line<'static>> {
        let p = &self.record;
        let user = safe(p.user.as_deref().or(p.uid.as_deref()).unwrap_or("—"));
        // A snapshot still has an observed state, just no verified identity.
        let status = self.label().filter(|_| self.verified());
        let state = status.map_or_else(|| safe(&p.state), String::from);
        let parent = p.ppid.map_or("—".into(), |p| p.to_string());
        let state_style = if !color {
            Style::default()
        } else if status.is_some() {
            BOLD.fg(Color::LightYellow)
        } else if matches!(state.as_str(), "running" | "run") {
            Style::default().fg(Color::LightGreen)
        } else {
            Style::default()
        };
        let mut facts = vec![
            field("User: ", user, MUTED),
            Line::from(vec![
                Span::styled("State: ", MUTED),
                Span::styled(state, state_style),
            ]),
            field("Parent PID: ", parent, MUTED),
            field("Virtual: ", layout.bytes(p.virtual_bytes), MUTED),
        ];
        if self.verified() {
            let runtime = self
                .runtime
                .map(|secs| format!("{}h {:02}m {:02}s", secs / 3600, secs / 60 % 60, secs % 60));
            let threads = self.threads().map_or_else(|| "—".into(), |n| n.to_string());
            facts.push(field("Runtime: ", runtime.unwrap_or("—".into()), MUTED));
            facts.push(field("Threads: ", threads, MUTED));
        }
        facts
    }
}

// Two plots, eight detail rows, a gap and a five-row process table.
const SPLIT_ROWS: u16 = 16;

pub(super) fn render(
    frame: &mut Frame,
    area: Rect,
    detail: &Detail,
    app: &App,
    color: bool,
) -> Scroll {
    let (heading, rest) = top(area, 1);
    let (summary, body) = top(rest, if rest.height >= 4 { 2 } else { 1 });
    page_summary(frame, summary, detail, color);
    // Keep room for the command and facts before sharing the page with
    // the process list. The keyboard-height view stays fully scrollable.
    let page_height = body.height;
    let split = page_height >= SPLIT_ROWS;
    let plot_height = if split && detail.verified() {
        (body.height / 10).min(5)
    } else {
        0
    };
    let mut body = body;
    if plot_height > 0 {
        for (cpu, label, accent, minimum) in [
            (true, "CPU", palette::CPU, 100.),
            (false, "RAM", palette::RAM, 1.),
        ] {
            let (row, rest) = top(body, plot_height);
            body = rest;
            let (name, _, plot) = super::across(row, 3, 1);
            let name = top(name, plot_height - 1).1;
            frame.render_widget(Paragraph::new(label).style(accent.style(color)), name);
            let mut values = detail.peaks(app, cpu, usize::from(plot.width) * 2);
            normalize(&mut values, minimum);
            paint(frame, plot, &values, accent.gradient(color));
        }
    }
    let lines = compose(
        detail,
        app,
        Layout::Page,
        body.width.into(),
        page_height,
        color,
    );
    if split {
        // Reserve a heading, column labels and at least three neighbours.
        let used = lines.len().min(usize::from(body.height - 6)) as u16;
        let (content, rest) = top(body, used);
        super::processes::render(frame, top(rest, 1).1, app, color);
        body = content;
    }
    scroll(
        frame,
        (heading, body),
        detail,
        app.detail_offset,
        Layout::Page,
        lines,
        color,
    )
}

pub(super) fn panel(
    frame: &mut Frame,
    cap: Rect,
    detail: &Detail,
    app: &App,
    color: bool,
) -> (Scroll, u16) {
    let height = cap.height - 2;
    let lines = compose(
        detail,
        app,
        Layout::Panel,
        usize::from(cap.width - 4),
        height,
        color,
    );
    let used = lines.len().min(usize::from(height)) as u16 + 2;
    let area = super::desktop_panel(frame, top(cap, used).0);
    let end = scroll(
        frame,
        top(area, 1),
        detail,
        app.detail_offset,
        Layout::Panel,
        lines,
        color,
    );
    (end, used)
}

// Keep the wrapped text contiguous. Only visible command rows need spans.
struct Content<'a> {
    head: Vec<Line<'static>>,
    command: Ref<'a, WrappedCommand>,
    tail: Vec<Line<'static>>,
}

impl Content<'_> {
    fn len(&self) -> usize {
        self.head.len() + self.command.rows + self.tail.len()
    }
}

fn scroll(
    frame: &mut Frame,
    (heading, body): (Rect, Rect),
    detail: &Detail,
    offset: usize,
    layout: Layout,
    lines: Content<'_>,
    color: bool,
) -> Scroll {
    let width = usize::from(body.width);
    let height = usize::from(body.height);
    let end = lines.len().saturating_sub(height);
    let offset = offset.min(end);
    let mut suffix = if end > 0 {
        format!("{}–{}/{}", offset + 1, offset + height, lines.len())
    } else {
        String::new()
    };
    let available = width.saturating_sub(suffix.width());
    let label = detail.heading(available, layout, color);
    if end > 0 && label.width() >= available {
        suffix = format!("{}/{}", offset + height, lines.len());
    }
    title_line(frame, heading, label, &suffix);
    frame.render_widget(
        Paragraph::new(
            lines
                .head
                .into_iter()
                .chain(lines.command.text.lines().map(Line::raw))
                .chain(lines.tail)
                .skip(offset)
                .take(height)
                .collect::<Vec<_>>(),
        ),
        body,
    );
    Scroll {
        max: end,
        page: height,
    }
}

fn page_summary(frame: &mut Frame, area: Rect, detail: &Detail, color: bool) {
    let record = &detail.record;
    let width = usize::from(area.width);
    let cpu = cpu_value(record.cpu_percent);
    let cpu = if cpu == "—" { cpu } else { format!("{cpu}%") };
    let ram = Layout::Page.bytes(record.rss_bytes);
    let (separator, ram) = if "CPU  · RAM ".width() + cpu.width() + ram.width() <= width {
        (" · ", ram)
    } else {
        (" ", Layout::Panel.bytes(record.rss_bytes))
    };
    let mut metrics = field("CPU ", cpu, palette::CPU.style(color));
    metrics.push_span(Span::styled(separator, MUTED));
    metrics
        .spans
        .extend(field("RAM ", ram, palette::RAM.style(color)).spans);
    frame.render_widget(
        Paragraph::new(vec![
            Line::styled(fit(&safe(&record.name), width), BOLD),
            metrics,
        ]),
        area,
    );
}

fn compose<'a>(
    detail: &'a Detail,
    app: &App,
    layout: Layout,
    width: usize,
    height: u16,
    color: bool,
) -> Content<'a> {
    let mut lines = Vec::new();
    let io =
        (detail.verified() && cfg!(any(target_os = "linux", target_os = "macos"))).then(|| {
            detail
                .rates
                .map(|v| v.map_or("—".into(), |n| format!("{}/s", super::compact_rate(n))))
        });
    let mut deferred = None;
    match layout {
        Layout::Panel => {
            let cpu = detail
                .record
                .cpu_percent
                .map_or("—".into(), |v| format!("{v:.1}%"));
            let mut fields = vec![
                field("CPU ", cpu, palette::CPU.style(color)),
                field(
                    "RAM ",
                    layout.bytes(detail.record.rss_bytes),
                    palette::RAM.style(color),
                ),
            ];
            if let Some([read, write]) = io {
                fields.extend([
                    field("Read ", read, palette::READ.style(color)),
                    field("Write ", write, palette::WRITE.style(color)),
                ]);
            }
            if !detail.verified() {
                fields.push(Line::styled("Identity unverified", MUTED));
            }
            pack(&mut lines, fields, width);
        }
        Layout::Page => {
            if !detail.verified() {
                lines.push(Line::styled("Identity unverified", MUTED));
            }
            if let Some([read, write]) = io {
                let (r, sep, w) =
                    if "Read  · Write ".width() + read.width() + write.width() <= width {
                        ("Read ", " · ", "Write ")
                    } else {
                        ("R ", "  ", "W ")
                    };
                let mut line = field(r, read, palette::READ.style(color));
                line.push_span(Span::styled(sep, MUTED));
                line.spans
                    .extend(field(w, write, palette::WRITE.style(color)).spans);
                // Reserve the command heading and an argument at keyboard height.
                if height >= 3 {
                    lines.push(line);
                } else {
                    deferred = Some(line);
                }
            }
        }
    }
    if detail.verified() {
        let graph = |cells, cpu| process_sparkline(detail, app, cells, cpu, color);
        match layout {
            Layout::Panel => {
                let half = (width - 2) / 2;
                let mut row = graph(half, true);
                row.push_span("  ");
                row.spans.extend(graph(half, false).spans);
                lines.push(row);
            }
            Layout::Page if (10..SPLIT_ROWS).contains(&height) => {
                lines.push(graph(width, true));
                lines.push(graph(width, false));
                lines.push(Line::default());
            }
            Layout::Page => {}
        }
    }
    if height > 1 {
        lines.push(Line::styled("Command", BOLD));
    }
    match detail.command() {
        Command::Loading => lines.push(Line::styled("Reading arguments…", MUTED)),
        Command::Unavailable => lines.push(Line::styled("Arguments unavailable", MUTED)),
        Command::Ready(args) => {
            let mut wrapped = detail.wrapped_command.borrow_mut();
            if wrapped.width != width {
                let text = command_lines(display_args(args, &detail.record.name), width);
                *wrapped = WrappedCommand {
                    width,
                    rows: text.lines().count(),
                    text,
                };
            }
        }
    }
    let facts = detail.facts(layout, color);
    let mut tail = Vec::new();
    match layout {
        Layout::Panel => pack(&mut tail, facts, width),
        Layout::Page => {
            tail.push(Line::default());
            tail.extend(deferred);
            // Pair related facts on portrait screens, but never truncate
            // a long account name or runtime to make the pair fit.
            let column = width / 2;
            let mut facts = facts.into_iter();
            while let Some(mut left) = facts.next() {
                let Some(right) = facts.next() else {
                    tail.push(left);
                    break;
                };
                if left.width() + 2 <= column && column + right.width() <= width {
                    left.push_span(" ".repeat(column - left.width()));
                    left.spans.extend(right.spans);
                    tail.push(left);
                } else {
                    tail.extend([left, right]);
                }
            }
        }
    }
    Content {
        head: lines,
        command: detail.wrapped_command.borrow(),
        tail,
    }
}

fn pack(lines: &mut Vec<Line<'static>>, fields: Vec<Line<'static>>, width: usize) {
    let mut row = Line::default();
    for value in fields {
        if !row.spans.is_empty() {
            if row.width() + 3 + value.width() > width {
                lines.push(std::mem::take(&mut row));
            } else {
                row.push_span(Span::styled(" · ", MUTED));
            }
        }
        row.spans.extend(value.spans);
    }
    lines.push(row);
}

fn display_args<'a>(args: &'a [String], name: &str) -> &'a [String] {
    // Rewriting the process title can leave argc unchanged. Empty slots
    // alone aren't evidence of a rewrite when argv[0] names the executable.
    match args {
        [title, rest @ ..]
            if !title.is_empty()
                && title.rsplit('/').next() != Some(name)
                && rest.iter().all(String::is_empty) =>
        {
            &args[..1]
        }
        _ => args,
    }
}

fn process_sparkline(
    detail: &Detail,
    app: &App,
    width: usize,
    cpu: bool,
    color: bool,
) -> Line<'static> {
    // Keep a one-core scale until a multithreaded process exceeds it.
    let (label, accent, minimum) = if cpu {
        ("CPU ", palette::CPU, 100.)
    } else {
        ("RAM ", palette::RAM, 1.)
    };
    let cells = width.saturating_sub(label.len());
    let mut line = Line::from(Span::styled(label, accent.style(color)));
    let peaks = detail.peaks(app, cpu, cells * 2);
    for (symbol, style) in sparkline(peaks, cells, minimum, accent.gradient(color)) {
        line.push_span(Span::styled(symbol.to_string(), style));
    }
    line
}
