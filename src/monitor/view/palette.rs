//! Use the terminal's normal and bright ANSI colors without assuming a background.
use ratatui::style::{Color, Style};

use super::MUTED;

#[derive(Clone, Copy)]
pub(super) struct Accent(Color, Color);

pub(super) const CPU: Accent = Accent(Color::Cyan, Color::LightCyan);
pub(super) const RAM: Accent = Accent(Color::Magenta, Color::LightMagenta);
pub(super) const GPU: Accent = Accent(Color::Green, Color::LightGreen);
pub(super) const READ: Accent = Accent(Color::Yellow, Color::LightYellow);
pub(super) const WRITE: Accent = Accent(Color::Red, Color::LightRed);
pub(super) const RX: Accent = GPU;
pub(super) const TX: Accent = Accent(Color::Blue, Color::LightBlue);

impl Accent {
    pub fn gradient(self, enabled: bool) -> Gradient {
        Gradient(enabled.then_some(self))
    }

    pub fn direction(self, enabled: bool) -> Gradient {
        Gradient::solid(self.1, enabled)
    }

    pub fn style(self, enabled: bool) -> Style {
        self.gradient(enabled).at(1., 0.)
    }

    pub fn secondary(self, enabled: bool) -> Style {
        self.gradient(enabled).at(0., 0.)
    }
}

pub(super) fn swap(enabled: bool) -> Gradient {
    Gradient::solid(RAM.0, enabled)
}

pub(super) fn cache(enabled: bool) -> Gradient {
    Gradient::solid(TX.1, enabled)
}

#[derive(Clone, Copy)]
pub(super) struct Gradient(Option<Accent>);

impl Gradient {
    // Paired traces use color for identity, not magnitude.
    fn solid(color: Color, enabled: bool) -> Self {
        Accent(color, color).gradient(enabled)
    }

    pub fn at(self, level: f32, age: f32) -> Style {
        let Some(Accent(normal, bright)) = self.0 else {
            return Style::new();
        };
        let style = if age > 0.5 { MUTED } else { Style::new() };
        style.fg(if level >= 0.5 { bright } else { normal })
    }
}

pub(super) fn cpu_levels(enabled: bool) -> &'static [Style; 6] {
    const LOW: Style = MUTED.fg(CPU.0);
    const NORMAL: Style = Style::new().fg(CPU.0);
    const HIGH: Style = Style::new().fg(CPU.1);
    static LEVELS: [Style; 6] = [LOW, LOW, NORMAL, HIGH, HIGH, HIGH];
    static PLAIN: [Style; 6] = [Style::new(); 6];
    if enabled { &LEVELS } else { &PLAIN }
}

#[test]
fn terminal_colors_follow_height_and_dim_old_samples_without_setting_a_background() {
    use ratatui::style::Modifier;

    let cpu = CPU.gradient(true);
    assert_eq!(cpu.at(0., 0.), Style::new().fg(Color::Cyan));
    assert_eq!(cpu.at(1., 0.), Style::new().fg(Color::LightCyan));
    assert_eq!(cpu.at(1., 1.), cpu.at(1., 0.).add_modifier(Modifier::DIM));
    assert_eq!(CPU.gradient(false).at(1., 1.), Style::new());
}

#[test]
fn paired_traces_keep_their_label_color_at_every_height() {
    for enabled in [false, true] {
        for (plot, label) in [
            (swap(enabled), RAM.secondary(enabled)),
            (cache(enabled), TX.style(enabled)),
            (READ.direction(enabled), READ.style(enabled)),
            (WRITE.direction(enabled), WRITE.style(enabled)),
            (RX.direction(enabled), RX.style(enabled)),
            (TX.direction(enabled), TX.style(enabled)),
        ] {
            for level in [0., 0.5, 1.] {
                assert_eq!(plot.at(level, 0.), label);
                assert_eq!(plot.at(level, 1.).fg, label.fg);
            }
        }
    }
}
