use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::widgets::Paragraph;
use stop::output::safe;
use unicode_width::UnicodeWidthStr;

use super::super::host::Host;
use super::{MUTED, fit, top};

pub(super) fn overview(host: &Host, width: usize) -> String {
    let name = host
        .name
        .as_deref()
        .map(safe)
        .unwrap_or_else(|| "stop".into());
    let info = format!("{}  ·  {}", uptime(Some(host)), load(Some(host)));
    let room = width.saturating_sub(info.width() + "  ·  ".width());
    if room == 0 {
        return fit(&name, width).trim_end().into();
    }
    format!("{}  ·  {info}", fit(&name, room).trim_end())
}

/// Reserve readouts below the plots. On a narrow screen one row is not enough
/// for both, but the two system charts always keep at least one plot row each.
pub(super) fn split(frame: &mut Frame, area: Rect, host: Option<&Host>) -> Rect {
    let uptime = uptime(host);
    let load = load(host);
    let combined = format!("{uptime}  ·  {load}");
    let width = usize::from(area.width);
    let (graph, text) = if combined.width() <= width {
        (area.height - 1, combined)
    } else {
        (area.height - 2, format!("{uptime}\n{load}"))
    };
    let (plots, facts) = top(area, graph);
    frame.render_widget(Paragraph::new(text).style(MUTED), facts);
    plots
}

fn uptime(host: Option<&Host>) -> String {
    let Some(uptime) = host.and_then(|host| host.uptime) else {
        return "Up —".into();
    };
    let minutes = uptime.as_secs() / 60;
    let hours = minutes / 60;
    if hours >= 24 {
        format!("Up {}d {:02}h", hours / 24, hours % 24)
    } else if hours > 0 {
        format!("Up {hours}h {:02}m", minutes % 60)
    } else if minutes > 0 {
        format!("Up {minutes}m")
    } else {
        format!("Up {}s", uptime.as_secs())
    }
}

pub(super) fn load(host: Option<&Host>) -> String {
    let Some([one, five, fifteen]) = host.and_then(|host| host.load) else {
        return "Load —".into();
    };
    let number = |value: f64| {
        if value < 100.0 {
            format!("{value:.2}")
        } else if value < 1000.0 {
            format!("{value:.0}")
        } else {
            format!("{:.1}k", value / 1000.0)
        }
    };
    format!("Load {} {} {}", number(one), number(five), number(fifteen))
}
