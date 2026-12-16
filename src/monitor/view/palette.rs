//! A chart uses one foreground for the entire series. Secondary colors are
//! for outlines and table text, not for different heights in the plot.

use std::sync::LazyLock;

use ratatui::style::{Color, Style};

use super::MUTED;

static EXTENDED: LazyLock<bool> =
    LazyLock::new(|| crossterm::style::available_color_count() >= 256);

#[derive(Clone, Copy)]
pub(super) struct Accent {
    primary: (Color, u8),
    secondary: (Color, u8),
}

const fn accent(primary: (Color, u8), secondary: (Color, u8)) -> Accent {
    Accent { primary, secondary }
}

pub(super) const CPU: Accent = accent((Color::LightCyan, 81), (Color::Cyan, 74));
pub(super) const RAM: Accent = accent((Color::LightMagenta, 183), (Color::Magenta, 140));
pub(super) const GPU: Accent = accent((Color::LightGreen, 84), (Color::Green, 42));
pub(super) const READ: Accent = accent((Color::LightYellow, 221), (Color::Yellow, 214));
pub(super) const WRITE: Accent = accent((Color::LightRed, 209), (Color::Red, 203));
pub(super) const RX: Accent = accent((Color::LightGreen, 79), (Color::Green, 43));
pub(super) const TX: Accent = accent((Color::LightBlue, 111), (Color::Blue, 68));

fn resolve((basic, indexed): (Color, u8), enabled: bool) -> Style {
    if !enabled {
        return Style::new();
    }
    Style::new().fg(if *EXTENDED {
        Color::Indexed(indexed)
    } else {
        basic
    })
}

impl Accent {
    pub fn style(self, enabled: bool) -> Style {
        resolve(self.primary, enabled)
    }

    pub fn secondary(self, enabled: bool) -> Style {
        resolve(self.secondary, enabled)
    }
}

// Per-core meters and process rows encode load or recency, unlike plot fills.
pub(super) fn cpu_levels(enabled: bool) -> [Style; 6] {
    if !enabled {
        return [Style::new(); 6];
    }
    if *EXTENDED {
        return [24, 31, 67, 74, 81, 159].map(|index| Style::new().fg(Color::Indexed(index)));
    }
    let base = Style::new().fg(Color::Cyan);
    let bright = Style::new().fg(Color::LightCyan);
    [
        base.patch(MUTED),
        base.patch(MUTED),
        base,
        base,
        bright,
        bright,
    ]
}
