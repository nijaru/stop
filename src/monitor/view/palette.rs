//! Graphs interpolate normal → bright vertically and fade older samples.
use std::sync::LazyLock;

use super::MUTED;
use ratatui::style::{Color, Style};

static COLORS: LazyLock<u16> = LazyLock::new(crossterm::style::available_color_count);
type Rgb = [u8; 3];
#[derive(Default)]
struct Scheme {
    colors: [Option<Rgb>; 16],
    background: Rgb,
}

static SCHEME: LazyLock<Scheme> = LazyLock::new(|| {
    std::env::var_os("STOP_THEME")
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map_or_else(Scheme::default, |text| ghostty_palette(&text))
});

fn ghostty_palette(text: &str) -> Scheme {
    let mut scheme = Scheme::default();
    for line in text.lines() {
        let Some((key, entry)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "background" => {
                if let Some(rgb) = parse_rgb(entry) {
                    scheme.background = rgb;
                }
            }
            "palette" => {
                if let Some((index, value)) = entry.split_once('=')
                    && let Ok(index) = index.trim().parse::<usize>()
                    && let Some(slot) = scheme.colors.get_mut(index)
                    && let Some(rgb) = parse_rgb(value)
                {
                    *slot = Some(rgb);
                }
            }
            _ => {}
        }
    }
    scheme
}

fn parse_rgb(value: &str) -> Option<Rgb> {
    let value = value.trim();
    let hex = value.strip_prefix('#').unwrap_or(value);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
    Some([r, g, b])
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
pub(super) const TX: Accent = BLUE;
const BLUE: Accent = accent(
    4,
    [Color::Blue, Color::LightBlue],
    [[100, 110, 220], [135, 175, 255]],
);

pub(super) fn swap(enabled: bool) -> Gradient {
    RAM.gradient(enabled).solid(Tone::Normal)
}

pub(super) fn cache(enabled: bool) -> Gradient {
    BLUE.gradient(enabled).solid(Tone::Bright)
}

enum Tone {
    Normal,
    Bright,
}

impl Accent {
    fn stops(self, scheme: &Scheme) -> [Rgb; 2] {
        match (scheme.colors[self.index], scheme.colors[self.index + 8]) {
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
        Gradient::Rich(self.stops(&SCHEME), SCHEME.background, *COLORS > 256)
    }

    pub fn direction(self, enabled: bool) -> Gradient {
        self.gradient(enabled).solid(Tone::Bright)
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
    Rich([Rgb; 2], Rgb, bool),
}

#[test]
fn direction_matches_its_label_at_every_height() {
    for accent in [READ, WRITE, RX, TX] {
        for enabled in [false, true] {
            let plot = accent.direction(enabled);
            for level in [0., 0.5, 1.] {
                assert_eq!(plot.at(level, 0.), accent.style(enabled));
                assert_eq!(plot.at(level, 1.), plot.at(1., 1.));
            }
        }
    }
}

impl Gradient {
    // In small paired traces color identifies the series, not magnitude.
    // Keep the background and age fade, but use one theme entry at every height.
    fn solid(self, tone: Tone) -> Self {
        let index = tone as usize;
        match self {
            Self::Plain => Self::Plain,
            Self::Basic(pair) => Self::Basic([pair[index]; 2]),
            Self::Rich(pair, bg, rgb) => Self::Rich([pair[index]; 2], bg, rgb),
        }
    }

    pub fn at(self, level: f32, age: f32) -> Style {
        let color = match self {
            Self::Plain => return Style::new(),
            Self::Basic(pair) => pair[usize::from(level >= 0.5)],
            Self::Rich([low, high], background, truecolor) => {
                let rgb = [0, 1, 2].map(|i| {
                    let start = f32::from(low[i]);
                    let color = start + (f32::from(high[i]) - start) * level;
                    (color + (f32::from(background[i]) - color) * 0.4 * age).round() as u8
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
fn memory_traces_use_theme_entries_without_blending_series() {
    let theme = ghostty_palette(
        "palette=5=#8844cc\npalette=13=#eeaaff\npalette=4=#335599\npalette=12=#5599ff",
    );
    for (accent, tone, expected) in [
        (RAM, Tone::Normal, Color::Rgb(136, 68, 204)),
        (BLUE, Tone::Bright, Color::Rgb(85, 153, 255)),
    ] {
        let trace = Gradient::Rich(accent.stops(&theme), theme.background, true).solid(tone);
        assert_eq!(trace.at(0., 0.).fg, Some(expected));
        assert_eq!(trace.at(1., 0.).fg, Some(expected));
        assert_ne!(trace.at(1., 1.).fg, Some(expected));
    }
    for enabled in [false, true] {
        assert_eq!(swap(enabled).at(1., 0.), RAM.secondary(enabled));
        assert_eq!(cache(enabled).at(0., 0.), BLUE.style(enabled));
    }
}

#[test]
fn scheme_pairs_control_height_and_age_independently() {
    let scheme = ghostty_palette(
        "palette = 6=#0064c8\npalette=14=64c8fa\npalette = 5=#abcdef\npalette = 13=invalid\npalette = 256=#ffffff\nforeground = #ffffff",
    );
    let stops = CPU.stops(&scheme);
    assert_eq!(RAM.stops(&scheme), RAM.defaults);
    let gradient = Gradient::Rich(stops, scheme.background, true);
    assert_eq!(gradient.at(0., 0.).fg, Some(Color::Rgb(0, 100, 200)));
    assert_eq!(gradient.at(1., 0.).fg, Some(Color::Rgb(100, 200, 250)));
    assert_eq!(gradient.at(1., 1.).fg, Some(Color::Rgb(60, 120, 150)));
    let light = ghostty_palette("background = #ffffff");
    let faded = Gradient::Rich(stops, light.background, true);
    assert_eq!(faded.at(1., 1.).fg, Some(Color::Rgb(162, 222, 252)));
    assert_eq!(faded.at(1., 0.), gradient.at(1., 0.));
    let indexed = Gradient::Rich(stops, scheme.background, false);
    assert_ne!(indexed.at(1., 0.), indexed.at(1., 1.));
}

pub(super) fn cpu_levels(enabled: bool) -> &'static [Style; 6] {
    static LEVELS: LazyLock<[Style; 6]> = LazyLock::new(|| {
        let gradient = CPU.gradient(true);
        std::array::from_fn(|i| {
            let style = gradient.at(i as f32 / 5., 1. - i as f32 / 5.);
            if matches!(gradient, Gradient::Basic(_)) && i < 2 {
                style.patch(MUTED)
            } else {
                style
            }
        })
    });
    static PLAIN: [Style; 6] = [Style::new(); 6];
    if enabled { &LEVELS } else { &PLAIN }
}
