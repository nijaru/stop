//! Graphs interpolate normal → bright vertically and fade older samples.
use std::sync::LazyLock;

use super::MUTED;
use ratatui::style::{Color, Style};

static COLORS: LazyLock<u16> = LazyLock::new(crossterm::style::available_color_count);
type Rgb = [u8; 3];
type Scheme = [Option<Rgb>; 16];

static SCHEME: LazyLock<Scheme> = LazyLock::new(|| {
    std::env::var_os("STOP_THEME")
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map_or([None; 16], |text| ghostty_palette(&text))
});

fn ghostty_palette(text: &str) -> Scheme {
    let mut colors = [None; 16];
    for line in text.lines() {
        let Some((key, entry)) = line.split_once('=') else {
            continue;
        };
        if key.trim() != "palette" {
            continue;
        }
        let Some((index, value)) = entry.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let hex = value.strip_prefix('#').unwrap_or(value);
        if let Ok(index) = index.trim().parse::<usize>()
            && let Some(slot) = colors.get_mut(index)
            && hex.len() == 6
            && hex.bytes().all(|b| b.is_ascii_hexdigit())
            && let Ok(rgb) = u32::from_str_radix(hex, 16)
        {
            let [_, r, g, b] = rgb.to_be_bytes();
            *slot = Some([r, g, b]);
        }
    }
    colors
}

#[derive(Clone, Copy)]
pub(super) struct Accent {
    index: usize,
    ansi: [Color; 2],
    defaults: [Rgb; 2],
}

const fn accent(index: usize, ansi: [Color; 2], defaults: [Rgb; 2]) -> Accent {
    Accent {
        index,
        ansi,
        defaults,
    }
}

pub(super) const CPU: Accent = accent(
    6,
    [Color::Cyan, Color::LightCyan],
    [[70, 145, 220], [95, 215, 255]],
);
pub(super) const RAM: Accent = accent(
    5,
    [Color::Magenta, Color::LightMagenta],
    [[155, 110, 220], [215, 175, 255]],
);
pub(super) const GPU: Accent = accent(
    2,
    [Color::Green, Color::LightGreen],
    [[40, 180, 155], [95, 255, 135]],
);
pub(super) const READ: Accent = accent(
    3,
    [Color::Yellow, Color::LightYellow],
    [[255, 145, 50], [255, 215, 95]],
);
pub(super) const WRITE: Accent = accent(
    1,
    [Color::Red, Color::LightRed],
    [[210, 75, 110], [255, 135, 95]],
);
pub(super) const RX: Accent = accent(
    2,
    [Color::Green, Color::LightGreen],
    [[35, 180, 155], [95, 215, 175]],
);
pub(super) const TX: Accent = accent(
    4,
    [Color::Blue, Color::LightBlue],
    [[100, 110, 220], [135, 175, 255]],
);

impl Accent {
    fn stops(self, scheme: &Scheme) -> [Rgb; 2] {
        match (scheme[self.index], scheme[self.index + 8]) {
            (Some(low), Some(high)) => [low, high],
            _ => self.defaults,
        }
    }

    pub fn gradient(self, enabled: bool) -> Gradient {
        if !enabled {
            return Gradient::Plain;
        }
        if *COLORS < 256 {
            return Gradient::Basic(self.ansi);
        }
        Gradient::Rich(self.stops(&SCHEME), *COLORS > 256)
    }
    pub fn style(self, enabled: bool) -> Style {
        self.gradient(enabled).at(1., 0.)
    }
    pub fn secondary(self, enabled: bool) -> Style {
        self.gradient(enabled).at(0., 0.)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Gradient {
    Plain,
    Basic([Color; 2]),
    Rich([Rgb; 2], bool),
}

impl Gradient {
    pub fn at(self, level: f32, age: f32) -> Style {
        let color = match self {
            Self::Plain => return Style::new(),
            Self::Basic(pair) => pair[usize::from(level >= 0.5)],
            Self::Rich([low, high], truecolor) => {
                let rgb = [0, 1, 2].map(|i| {
                    let start = f32::from(low[i]);
                    ((start + (f32::from(high[i]) - start) * level) * (1. - 0.4 * age)).round()
                        as u8
                });
                if truecolor {
                    Color::Rgb(rgb[0], rgb[1], rgb[2])
                } else {
                    // Nearest channel in the xterm cube: 0, 95, 135, 175, 215, 255.
                    let [r, g, b] = rgb.map(|v| {
                        if v < 48 {
                            0
                        } else {
                            1 + v.saturating_sub(75) / 40
                        }
                    });
                    Color::Indexed(16 + 36 * r + 6 * g + b)
                }
            }
        };
        Style::new().fg(color)
    }
}

#[test]
fn scheme_pairs_control_height_and_age_independently() {
    let scheme = ghostty_palette(
        "palette = 6=#0064c8\npalette=14=64c8fa\npalette = 5=#abcdef\npalette = 13=invalid\npalette = 256=#ffffff\nforeground = #ffffff",
    );
    let stops = CPU.stops(&scheme);
    assert_eq!(RAM.stops(&scheme), RAM.defaults);
    let gradient = Gradient::Rich(stops, true);
    assert_eq!(gradient.at(0., 0.).fg, Some(Color::Rgb(0, 100, 200)));
    assert_eq!(gradient.at(1., 0.).fg, Some(Color::Rgb(100, 200, 250)));
    assert_eq!(gradient.at(1., 1.).fg, Some(Color::Rgb(60, 120, 150)));
    let indexed = Gradient::Rich(stops, false);
    assert_ne!(indexed.at(1., 0.), indexed.at(1., 1.));
}

pub(super) fn cpu_levels(enabled: bool) -> [Style; 6] {
    let gradient = CPU.gradient(enabled);
    std::array::from_fn(|i| {
        let style = gradient.at(i as f32 / 5., 1. - i as f32 / 5.);
        if matches!(gradient, Gradient::Basic(_)) && i < 2 {
            style.patch(MUTED)
        } else {
            style
        }
    })
}
