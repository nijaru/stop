//! Dashboard accents. Resolve terminal capabilities once, without querying the TTY.
use std::sync::LazyLock;

use ratatui::style::{Color, Style};

use super::MUTED;

type Rgb = [u8; 3];

#[derive(Clone, Copy)]
enum Depth {
    Ansi,
    Indexed,
    Truecolor,
}

static DEPTH: LazyLock<Depth> = LazyLock::new(|| {
    // The dashboard accents are intended for dark backgrounds. If the
    // terminal advertises a light one, let its own palette supply contrast.
    if std::env::var("COLORFGBG").is_ok_and(|value| light_background(&value)) {
        return Depth::Ansi;
    }
    // SSH often forwards TERM but not COLORTERM.
    let term = std::env::var("TERM").unwrap_or_default();
    let colorterm = std::env::var("COLORTERM").unwrap_or_default();
    depth(&term, &colorterm, crossterm::style::available_color_count())
});

fn light_background(value: &str) -> bool {
    matches!(value.rsplit_once(';'), Some((_, "7" | "15" | "231")))
}

fn depth(term: &str, colorterm: &str, count: u16) -> Depth {
    if count > 256
        || term == "xterm-ghostty"
        || term.ends_with("-direct")
        || colorterm.eq_ignore_ascii_case("truecolor")
        || colorterm.eq_ignore_ascii_case("24bit")
    {
        Depth::Truecolor
    } else if count == 256 || term.contains("256color") {
        Depth::Indexed
    } else {
        Depth::Ansi
    }
}

#[derive(Clone, Copy)]
pub(super) struct Accent([Color; 2], [Rgb; 3]);

// Adapta-inspired low, midpoint and peak colors.
pub(super) const CPU: Accent = Accent(
    [Color::Cyan, Color::LightRed],
    [[0, 188, 212], [212, 212, 0], [255, 0, 64]],
);
pub(super) const RAM: Accent = Accent(
    [Color::Magenta, Color::LightMagenta],
    [[144, 92, 255], [211, 55, 203], [255, 64, 128]],
);
pub(super) const GPU: Accent = Accent(
    [Color::Green, Color::LightGreen],
    [[0, 188, 162], [154, 222, 69], [255, 220, 64]],
);
pub(super) const READ: Accent = Accent([Color::Yellow, Color::LightYellow], [[255, 209, 102]; 3]);
pub(super) const WRITE: Accent = Accent([Color::Red, Color::LightRed], [[255, 96, 112]; 3]);
pub(super) const RX: Accent = Accent([Color::Cyan, Color::LightCyan], [[0, 188, 212]; 3]);
pub(super) const TX: Accent = Accent([Color::Blue, Color::LightBlue], [[200, 105, 232]; 3]);

impl Accent {
    pub fn gradient(self, enabled: bool) -> Gradient {
        Gradient(enabled.then(|| (self, *DEPTH)))
    }

    // Paired traces use color for identity, not magnitude.
    pub fn direction(self, enabled: bool) -> Gradient {
        Accent([self.0[1]; 2], [self.1[2]; 3]).gradient(enabled)
    }

    pub fn style(self, enabled: bool) -> Style {
        self.gradient(enabled).at(1., 0.)
    }
}

pub(super) fn swap(enabled: bool) -> Gradient {
    Accent([RAM.0[0]; 2], [RAM.1[0]; 3]).gradient(enabled)
}

pub(super) fn cache(enabled: bool) -> Gradient {
    TX.direction(enabled)
}

#[derive(Clone, Copy)]
pub(super) struct Gradient(Option<(Accent, Depth)>);

impl Gradient {
    pub fn at(self, level: f32, age: f32) -> Style {
        let Some((Accent(ansi, [low, mid, high]), depth)) = self.0 else {
            return Style::new();
        };
        if matches!(depth, Depth::Ansi) {
            let style = if age > 0.5 { MUTED } else { Style::new() };
            return style.fg(ansi[usize::from(level >= 0.5)]);
        }
        let (low, high, level) = if level < 0.5 {
            (low, mid, level * 2.)
        } else {
            (mid, high, level * 2. - 1.)
        };
        let [r, g, b] = [0, 1, 2].map(|i| {
            let start = f32::from(low[i]);
            let value = start + (f32::from(high[i]) - start) * level;
            (value * (1. - 0.2 * age)).round() as u8
        });
        let color = if matches!(depth, Depth::Truecolor) {
            Color::Rgb(r, g, b)
        } else {
            // Nearest xterm cube channel: 0, 95, 135, 175, 215, 255.
            let [r, g, b] = [r, g, b].map(|v| {
                if v < 48 {
                    0
                } else {
                    1 + v.saturating_sub(75) / 40
                }
            });
            Color::Indexed(16 + 36 * r + 6 * g + b)
        };
        Style::new().fg(color)
    }
}

// RSS spans orders of magnitude. Use a stable shade per factor of four,
// from 4 MiB through 4 GiB, independent of sorting or the visible processes.
pub(super) fn memory_style(bytes: u64, enabled: bool) -> Style {
    let step = bytes.max(1).ilog2().saturating_sub(22).min(10) / 2;
    let level = step as f32 / 5.;
    RAM.gradient(enabled).at(level, (1. - level) * 0.75)
}

pub(super) fn cpu_levels(enabled: bool) -> &'static [Style; 6] {
    static LEVELS: LazyLock<[Style; 6]> = LazyLock::new(|| {
        let cpu = CPU.gradient(true);
        std::array::from_fn(|i| {
            let level = i as f32 / 5.;
            cpu.at(level, 1. - level)
        })
    });
    static PLAIN: [Style; 6] = [Style::new(); 6];
    if enabled { &LEVELS } else { &PLAIN }
}

#[test]
fn explicit_light_backgrounds_use_native_colors() {
    assert!(light_background("0;7"));
    assert!(light_background("0;default;15"));
    assert!(!light_background("15;0"));
    assert!(!light_background("unknown"));
}

#[test]
fn depth_uses_advertised_color_support_even_without_colorterm_over_ssh() {
    assert!(matches!(depth("xterm-ghostty", "", 8), Depth::Truecolor));
    assert!(matches!(
        depth("xterm-256color", "TRUECOLOR", 8),
        Depth::Truecolor
    ));
    assert!(matches!(depth("screen-256color", "", 256), Depth::Indexed));
    assert!(matches!(depth("vt100", "", 8), Depth::Ansi));
}

#[test]
fn height_and_age_vary_independently_without_setting_a_background() {
    let rgb = Gradient(Some((CPU, Depth::Truecolor)));
    assert_eq!(rgb.at(0., 0.), Style::new().fg(Color::Rgb(0, 188, 212)));
    assert_eq!(rgb.at(0.5, 0.), Style::new().fg(Color::Rgb(212, 212, 0)));
    assert_eq!(rgb.at(1., 1.), Style::new().fg(Color::Rgb(204, 0, 51)));
    let indexed = Gradient(Some((CPU, Depth::Indexed)));
    assert!(matches!(indexed.at(1., 0.).fg, Some(Color::Indexed(_))));
    assert_ne!(indexed.at(1., 0.), indexed.at(1., 1.));
    let ansi = Gradient(Some((CPU, Depth::Ansi)));
    assert_eq!(ansi.at(0., 1.), MUTED.fg(Color::Cyan));
    assert_eq!(ansi.at(1., 0.), Style::new().fg(Color::LightRed));
    assert_eq!(CPU.gradient(false).at(1., 1.), Style::new());
}

#[test]
fn memory_shades_follow_size_without_changing_the_resource_hue() {
    assert_eq!(memory_style(0, true), memory_style(4 << 20, true));
    assert_ne!(memory_style(4 << 20, true), memory_style(4 << 30, true));
    assert_eq!(memory_style(u64::MAX, true), RAM.style(true));
    assert_eq!(memory_style(512 << 20, false), Style::new());
}

#[test]
fn paired_traces_keep_their_label_color_at_every_height() {
    for enabled in [false, true] {
        for (plot, label) in [
            (swap(enabled), RAM.gradient(enabled).at(0., 0.)),
            (cache(enabled), TX.style(enabled)),
            (READ.direction(enabled), READ.style(enabled)),
            (WRITE.direction(enabled), WRITE.style(enabled)),
            (RX.direction(enabled), RX.style(enabled)),
            (TX.direction(enabled), TX.style(enabled)),
        ] {
            for level in [0., 0.5, 1.] {
                assert_eq!(plot.at(level, 0.), label);
                assert_eq!(plot.at(level, 1.), plot.at(1., 1.));
            }
        }
    }
}
