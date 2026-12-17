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
    // SSH often forwards TERM but not COLORTERM.
    let term = std::env::var("TERM").unwrap_or_default();
    let colorterm = std::env::var("COLORTERM").unwrap_or_default();
    depth(&term, &colorterm, crossterm::style::available_color_count())
});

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
pub(super) struct Accent([Color; 2], [Rgb; 2]);

// Basalt Shore accents. The terminal still owns the background and text.
pub(super) const CPU: Accent = Accent(
    [Color::Blue, Color::LightBlue],
    [[114, 159, 192], [143, 184, 212]],
);
pub(super) const RAM: Accent = Accent(
    [Color::Magenta, Color::LightMagenta],
    [[166, 143, 192], [188, 170, 212]],
);
pub(super) const GPU: Accent = Accent(
    [Color::Green, Color::LightGreen],
    [[124, 191, 160], [151, 213, 183]],
);
pub(super) const READ: Accent = Accent(
    [Color::Yellow, Color::LightYellow],
    [[210, 176, 113], [227, 199, 142]],
);
pub(super) const WRITE: Accent = Accent(
    [Color::Red, Color::LightRed],
    [[221, 122, 114], [234, 148, 141]],
);
pub(super) const RX: Accent = Accent(
    [Color::Cyan, Color::LightCyan],
    [[102, 194, 181], [134, 217, 204]],
);
pub(super) const TX: Accent = CPU;

impl Accent {
    pub fn gradient(self, enabled: bool) -> Gradient {
        Gradient(enabled.then(|| (self, *DEPTH)))
    }

    // Paired traces use color for identity, not magnitude.
    pub fn direction(self, enabled: bool) -> Gradient {
        Accent([self.0[1]; 2], [self.1[1]; 2]).gradient(enabled)
    }

    pub fn style(self, enabled: bool) -> Style {
        self.gradient(enabled).at(1., 0.)
    }

    pub fn secondary(self, enabled: bool) -> Style {
        self.gradient(enabled).at(0., 0.)
    }
}

pub(super) fn swap(enabled: bool) -> Gradient {
    Accent([RAM.0[0]; 2], [RAM.1[0]; 2]).gradient(enabled)
}

pub(super) fn cache(enabled: bool) -> Gradient {
    TX.direction(enabled)
}

#[derive(Clone, Copy)]
pub(super) struct Gradient(Option<(Accent, Depth)>);

impl Gradient {
    pub fn at(self, level: f32, age: f32) -> Style {
        let Some((Accent(ansi, [low, high]), depth)) = self.0 else {
            return Style::new();
        };
        if matches!(depth, Depth::Ansi) {
            let style = if age > 0.5 { MUTED } else { Style::new() };
            return style.fg(ansi[usize::from(level >= 0.5)]);
        }
        let [r, g, b] = [0, 1, 2].map(|i| {
            let start = f32::from(low[i]);
            let value = start + (f32::from(high[i]) - start) * level;
            (value * (1. - 0.4 * age)).round() as u8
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
    assert_eq!(rgb.at(0., 0.), Style::new().fg(Color::Rgb(114, 159, 192)));
    assert_eq!(rgb.at(0.5, 0.), Style::new().fg(Color::Rgb(129, 172, 202)));
    assert_eq!(rgb.at(1., 1.), Style::new().fg(Color::Rgb(86, 110, 127)));
    let indexed = Gradient(Some((CPU, Depth::Indexed)));
    assert!(matches!(indexed.at(1., 0.).fg, Some(Color::Indexed(_))));
    assert_ne!(indexed.at(1., 0.), indexed.at(1., 1.));
    let ansi = Gradient(Some((CPU, Depth::Ansi)));
    assert_eq!(ansi.at(0., 1.), MUTED.fg(Color::Blue));
    assert_eq!(ansi.at(1., 0.), Style::new().fg(Color::LightBlue));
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
            (swap(enabled), RAM.secondary(enabled)),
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
