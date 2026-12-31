use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::widgets::Paragraph;
use stop::model::ProcessInfo;
use stop::output::safe;
use unicode_width::UnicodeWidthStr;

use super::super::state::{App, Identity, Metric, SortKey};
use super::super::tree::{Branch, Row};
use super::graph::sparkline;
use super::palette::{self, CPU, RAM};
use super::{BOLD, MUTED, clip, compact_bytes, compact_rate, cpu_value, fit_name, title, top};

// Keep selection and sort cues at every width. Reserve per-cell color
// for roomier tables to limit terminal traffic while scrolling over SSH.
const RICH_WIDTH: u16 = 54;
pub(super) fn render(frame: &mut Frame, area: Rect, app: &App, color: bool) -> usize {
    let (heading, rows) = top(area, 1);
    let table = app.table();
    let data = table.map(|(data, _)| data);
    let count = app.visible.len();
    let cols = Columns::new(area.width, app.sort);
    let row_color = color && area.width >= RICH_WIDTH;
    let selected = app.highlighted_row();
    let (label, short) = match (app.paused.is_some(), app.tree.enabled) {
        (true, true) => ("Paused tree", "Paused T"),
        (true, false) => ("Paused", "Paused"),
        (false, true) => ("Tree", "Tree"),
        (false, false) => ("Processes", "Procs"),
    };
    let counts = if app.filter.is_empty() && !app.tree.enabled {
        data.map_or_else(String::new, |d| format!(" {}", d.total_processes))
    } else {
        format!(" {count}/{}", data.map_or(0, |d| d.total_processes))
    };
    let (follow, flag) = if app.following.is_some() {
        (" · Follow", " F")
    } else {
        ("", "")
    };
    let sort = match (app.sort, app.reversed) {
        (SortKey::Cpu, false) => "CPU ↓",
        (SortKey::Cpu, true) => "CPU ↑",
        (SortKey::Mem, false) => "RAM ↓",
        (SortKey::Mem, true) => "RAM ↑",
        (SortKey::Read, false) => "Read ↓",
        (SortKey::Read, true) => "Read ↑",
        (SortKey::Write, false) => "Write ↓",
        (SortKey::Write, true) => "Write ↑",
        (_, false) => "PID ↑",
        (_, true) => "PID ↓",
    };
    // Keep the sort direction visible even when filtering a large process tree.
    let room = usize::from(heading.width) - sort.width() - 1;
    // At phone widths the table may not have a PID column. Distinguish
    // same-name processes without taking space from their names or rates.
    let displayed = if cols.pid.is_none()
        && app.at_overview()
        && app.paused.is_none()
        && app.following.is_none()
        && !app.tree.enabled
        && app.filter.is_empty()
        && let Some(rank) = selected
        && let Some(row) = app.visible.get(rank)
        && let Some(data) = data
        && let caption = format!(
            "PID {}  {}/{count}",
            data.processes[row.index].pid,
            rank + 1
        )
        && caption.width() <= room
    {
        caption
    } else if let Some(id) = &app.following
        && let tracked = format!(" · Follow PID {}", id.process.pid)
        && label.len() + counts.len() + tracked.width() <= room
    {
        format!("{label}{counts}{tracked}")
    } else if label.len() + follow.width() + counts.len() <= room {
        format!("{label}{counts}{follow}")
    } else if short.len() + flag.len() + counts.len() <= room {
        format!("{short}{flag}{counts}")
    } else {
        let compact = format!("{short}{flag} {count}");
        if compact.width() <= room {
            compact
        } else {
            format!("{short}{flag}")
        }
    };
    let scale = format!("100% = 1 core  {sort}");
    let suffix = if app.sort == SortKey::Cpu
        && app.following.is_none()
        && app.paused.is_none()
        && displayed.width() + scale.width() < usize::from(heading.width)
    {
        &scale
    } else {
        sort
    };
    title(frame, heading, &displayed, suffix, BOLD);

    let (labels, rows) = top(rows, 1);
    cols.header(
        frame.buffer_mut(),
        labels.as_position(),
        color,
        app.window_secs(),
    );
    let Some((data, history)) = table else {
        frame.render_widget(Paragraph::new("Collecting processes…"), rows);
        return 0;
    };
    if count == 0 {
        frame.render_widget(Paragraph::new("No matching processes"), rows);
        return usize::from(rows.height);
    }
    let height = usize::from(rows.height);
    let offset = app
        .cursor()
        .saturating_sub(height / 2)
        .min(count.saturating_sub(height));
    let end = (offset + height).min(count);
    let buf = frame.buffer_mut();
    for (index, row) in app.visible[offset..end].iter().enumerate() {
        let origin = Position::new(rows.x, rows.y + index as u16);
        let process = &data.processes[row.index];
        let selected = Some(offset + index) == selected;
        if let Some(trace) = cols.trace {
            if let Some(totals) = row.branch.totals() {
                // History belongs to one identity, not a changing set of descendants.
                // The name also carries Σ. Prefer the exact count to a redundant marker.
                let digits = totals.count.to_string();
                let count = match usize::from(trace.width).checked_sub(digits.len()) {
                    Some(0) => digits,
                    Some(1) => format!("Σ{digits}"),
                    Some(_) => format!("Σ {digits}"),
                    None => format!(">{}k", "9".repeat(usize::from(trace.width) - 3)),
                };
                trace.right(buf, origin, &count, MUTED);
            } else if let Some(id) = Identity::new(data, process) {
                let width = usize::from(trace.width);
                let peaks = history.peaks(Metric::ProcessCpu(&id), width * 2, app.window_secs());
                let line = sparkline(peaks, width, 100., CPU.gradient(row_color && !selected));
                for (x, (symbol, style)) in line.enumerate() {
                    buf[(origin.x + trace.offset + x as u16, origin.y)]
                        .set_char(symbol)
                        .set_style(style);
                }
            } else {
                trace.right(buf, origin, "—", MUTED);
            }
        }
        cols.row(buf, origin, process, *row, selected, row_color);
        for (column, key, _) in cols.disk() {
            let value = history.disk_rate(data, process, key).map(compact_rate);
            column.right(
                buf,
                origin,
                value.as_deref().unwrap_or("—"),
                if key == app.sort && !selected {
                    BOLD
                } else {
                    Style::new()
                },
            );
        }
        if selected {
            buf[origin].set_char('›');
            // Apply last, including the trailing cells of multi-cell glyphs.
            buf.set_style(
                Rect::new(origin.x, origin.y, area.width, 1),
                palette::selection(color),
            );
        }
    }
    height
}

#[derive(Clone, Copy)]
struct Column {
    offset: u16,
    width: u16,
}

impl Column {
    fn left(self, buf: &mut Buffer, at: Position, value: &str, style: Style) {
        let value = clip(value, usize::from(self.width)).0;
        buf.set_stringn(
            at.x + self.offset,
            at.y,
            value,
            usize::from(self.width),
            style,
        );
    }

    fn right(self, buf: &mut Buffer, at: Position, value: &str, style: Style) {
        let pad = usize::from(self.width).saturating_sub(value.width()) as u16;
        buf.set_stringn(
            at.x + self.offset + pad,
            at.y,
            value,
            usize::from(self.width - pad),
            style,
        );
    }
}

struct Columns {
    sort: SortKey,
    width: u16,
    name: Column,
    cpu: Column,
    trace: Option<Column>,
    pid: Option<Column>,
    rss: Option<Column>,
    read: Option<Column>,
    write: Option<Column>,
    user: Option<Column>,
    state: Option<Column>,
}

impl Columns {
    fn new(width: u16, sort: SortKey) -> Self {
        const PID: u16 = 7; // Linux pid_max <= 2^22; macOS PIDs are smaller.
        const CPU: u16 = 6;
        const RSS: u16 = 7;
        const USER: u16 = 13;
        const STATE: u16 = 10;
        // Reserve the name and a five-cell trace before adding secondary columns.
        const HISTORY: u16 = 14 + 1 + 5;
        let both = width >= 82 && cfg!(any(target_os = "linux", target_os = "macos"));
        let read = both || sort == SortKey::Read;
        let write = both || sort == SortKey::Write;
        let pid = sort == SortKey::Pid;
        let rss = matches!(sort, SortKey::Cpu | SortKey::Mem);
        let mut remaining = width
            - (1 + 1 + CPU)
            - u16::from(pid) * (1 + PID)
            - (u16::from(rss) + u16::from(read) + u16::from(write)) * (1 + RSS);
        let mut reserve = |size: u16| {
            if remaining <= HISTORY + size {
                return false;
            }
            remaining -= 1 + size;
            true
        };
        let pid = pid || reserve(PID);
        let rss = rss || reserve(RSS);
        let user = width >= 64 && reserve(USER);
        let state = width >= 96 && reserve(STATE);
        let trace = (remaining >= HISTORY).then(|| remaining.saturating_sub(21).clamp(5, 10));
        let name = remaining - trace.map_or(0, |cells| cells + 1);
        let mut offset = 1; // selection marker
        let mut next = |width| {
            let column = Column { offset, width };
            offset += width + 1;
            column
        };
        let pid = pid.then(|| next(PID));
        let name = next(name);
        let trace = trace.map(&mut next);
        let cpu = next(CPU);
        let rss = rss.then(|| next(RSS));
        let read = read.then(|| next(RSS));
        let write = write.then(|| next(RSS));
        Self {
            sort,
            width,
            pid,
            trace,
            name,
            cpu,
            rss,
            read,
            write,
            user: user.then(|| next(USER)),
            state: state.then(|| next(STATE)),
        }
    }

    fn disk(&self) -> impl Iterator<Item = (Column, SortKey, &'static str)> {
        [
            (self.read, SortKey::Read, "READ/s"),
            (self.write, SortKey::Write, "WRITE/s"),
        ]
        .into_iter()
        .filter_map(|(column, key, label)| Some((column?, key, label)))
    }

    fn header(&self, buf: &mut Buffer, at: Position, color: bool, window_secs: usize) {
        let heading = |key, accent: Style| match self.sort == key {
            true => accent.patch(BOLD),
            false => MUTED,
        };
        if let Some(pid) = self.pid {
            pid.right(buf, at, "PID", heading(SortKey::Pid, Style::new()));
        }
        if let Some(trace) = self.trace {
            trace.right(buf, at, &format!("{window_secs}s"), MUTED);
        }
        self.name.left(buf, at, "NAME", MUTED);
        self.cpu
            .right(buf, at, "CPU%", heading(SortKey::Cpu, CPU.style(color)));
        if let Some(rss) = self.rss {
            rss.right(buf, at, "RAM", heading(SortKey::Mem, RAM.style(color)));
        }
        for (column, key, label) in self.disk() {
            column.right(buf, at, label, heading(key, Style::new()));
        }
        if let Some(user) = self.user {
            user.left(buf, at, "USER", MUTED);
        }
        if let Some(state) = self.state {
            state.left(buf, at, "STATE", MUTED);
        }
    }

    fn row(
        &self,
        buf: &mut Buffer,
        at: Position,
        process: &ProcessInfo,
        row: Row,
        selected: bool,
        color: bool,
    ) {
        let subtle = if color && !selected {
            MUTED
        } else {
            Style::new()
        };
        // Weight follows the sort, hue follows the resource. Compact tables
        // keep the emphasis in the header to limit styling traffic over SSH.
        let ranked = |key, style: Style| {
            if self.width >= RICH_WIDTH && !selected && key == self.sort {
                style.patch(BOLD)
            } else {
                style
            }
        };
        if let Some(pid) = self.pid {
            pid.right(
                buf,
                at,
                &process.pid.to_string(),
                ranked(SortKey::Pid, subtle),
            );
        }
        let name = display_name(process, row, usize::from(self.name.width));
        self.name.left(buf, at, &name, Style::new());
        let (usage, memory) = row
            .branch
            .totals()
            .map_or((process.cpu_percent, process.rss_bytes), |t| (t.cpu, t.rss));
        let cpu = match usage {
            Some(n) if n.is_finite() && n > 0.0 => {
                let shade = match n {
                    100.0.. => 5,
                    50.0.. => 4,
                    10.0.. => 3,
                    _ => 2,
                };
                ranked(
                    SortKey::Cpu,
                    super::palette::cpu_levels(color && !selected)[shade],
                )
            }
            _ => subtle,
        };
        self.cpu.right(buf, at, &cpu_value(usage), cpu);
        if let Some(rss) = self.rss {
            let value = memory.map(compact_bytes);
            rss.right(
                buf,
                at,
                value.as_deref().unwrap_or("—"),
                if value.is_some() {
                    ranked(SortKey::Mem, RAM.style(color && !selected))
                } else {
                    subtle
                },
            );
        }
        if let Some(user) = self.user {
            let value = safe(
                process
                    .user
                    .as_deref()
                    .or(process.uid.as_deref())
                    .unwrap_or("—"),
            );
            user.left(buf, at, &value, subtle);
        }
        if let Some(state) = self.state {
            state.left(buf, at, &process.state, subtle);
        }
    }
}

#[test]
fn columns_preserve_the_ranking_and_history_as_the_table_grows() {
    use SortKey::*;
    for sort in [Cpu, Mem, Pid, Read, Write] {
        for width in 24..=160 {
            let cols = Columns::new(width, sort);
            let ranked = match sort {
                Cpu => Some(cols.cpu),
                Mem => cols.rss,
                Pid => cols.pid,
                Read => cols.read,
                Write => cols.write,
            }
            .unwrap();
            assert!(ranked.offset + ranked.width <= width);
            assert!(cols.name.width >= 8);
            if width >= 36 {
                assert!(
                    cols.trace.is_some_and(|col| col.width >= 5),
                    "{sort:?} at {width}"
                );
                assert!(cols.name.width >= 14);
            }
        }
    }
}

fn display_name(process: &ProcessInfo, row: Row, width: usize) -> String {
    let name = safe(&process.name);
    // Preserve the identifying suffix only when both ends remain readable.
    // The tree guide must never consume the retained prefix.
    let fit = |room: usize| {
        if room >= 20 && name.width() > room {
            fit_name(&name, room)
        } else {
            name
        }
    };
    if row.depth == 0 && row.branch == Branch::Leaf {
        return fit(width);
    }
    let depth = row.depth * 2;
    let indent = depth.min(width.saturating_sub(10).max(1));
    let branch = match row.branch {
        Branch::Leaf => '·',
        Branch::Open => '▾',
        Branch::Closed(_) => 'Σ',
    };
    let guide = if depth > indent {
        format!("…{}", " ".repeat(indent - 1))
    } else {
        " ".repeat(indent)
    };
    let name = fit(width.saturating_sub(indent + 2));
    format!("{guide}{branch} {name}")
}
