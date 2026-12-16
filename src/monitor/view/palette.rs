//! One color family per signal, from the base of a plot to its leading edge.
//! Leave backgrounds and ordinary text to the terminal theme.

use std::sync::LazyLock;

use ratatui::style::{Color, Style};

use super::{BOLD, MUTED};

static EXTENDED: LazyLock<bool> =
    LazyLock::new(|| crossterm::style::available_color_count() >= 256);

#[derive(Clone, Copy)]
pub(super) struct Ramp(Color, Color, [u8; 6]);

pub(super) const CPU: Ramp = Ramp(Color::Cyan, Color::LightCyan, [24, 31, 67, 74, 81, 159]);
pub(super) const RAM: Ramp = Ramp(
    Color::Magenta,
    Color::LightMagenta,
    [60, 61, 98, 140, 183, 225],
);
pub(super) const GPU: Ramp = Ramp(Color::Green, Color::LightGreen, [22, 29, 35, 42, 84, 157]);
pub(super) const READ: Ramp = Ramp(
    Color::Yellow,
    Color::LightYellow,
    [94, 130, 172, 214, 221, 229],
);
pub(super) const WRITE: Ramp = Ramp(Color::Red, Color::LightRed, [95, 131, 167, 203, 209, 223]);
pub(super) const RX: Ramp = Ramp(Color::Green, Color::LightGreen, [23, 29, 36, 43, 79, 122]);
pub(super) const TX: Ramp = Ramp(Color::Blue, Color::LightBlue, [25, 26, 62, 68, 111, 153]);

impl Ramp {
    pub fn shades(self, color: bool) -> [Style; 6] {
        self.resolve(color, *EXTENDED)
    }

    fn resolve(self, color: bool, extended: bool) -> [Style; 6] {
        if !color {
            return [Style::new(); 6];
        }
        if extended {
            return self.2.map(|index| Style::new().fg(Color::Indexed(index)));
        }
        let base = Style::new().fg(self.0);
        let bright = Style::new().fg(self.1);
        [
            base.patch(MUTED),
            base.patch(MUTED),
            base,
            base,
            bright,
            bright.patch(BOLD),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ramps_respect_terminal_capabilities() {
        for ramp in [CPU, RAM, GPU, READ, WRITE, RX, TX] {
            assert_eq!(ramp.resolve(false, true), [Style::new(); 6]);
            let basic = ramp.resolve(true, false);
            assert_eq!(basic[3].fg, Some(ramp.0));
            assert_eq!(basic[5].fg, Some(ramp.1));
            let rich = ramp.resolve(true, true);
            assert!(rich.windows(2).all(|pair| pair[0] != pair[1]));
        }
    }
}
