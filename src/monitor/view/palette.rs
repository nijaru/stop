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
pub(super) fn swap(enabled: bool) -> Gradient {
    match RAM.gradient(enabled) {
        Gradient::Rich(_, bg, rgb) => swap_ramp(&SCHEME, bg, rgb),
        Gradient::Basic(_) => Gradient::Basic([Color::Magenta, Color::LightMagenta]),
        Gradient::Plain => Gradient::Plain,
    }
}

fn swap_ramp(scheme: &Scheme, bg: Rgb, rgb: bool) -> Gradient {
    // Widen the theme's pink range before quantizing to the xterm cube.
    let ram = RAM.stops(scheme);
    let red = WRITE.stops(scheme);
    let pink = [0, 1].map(|i| [0, 1, 2].map(|c| ram[i][c].midpoint(red[i][c])));
    let low = pink[0].map(|v| v.saturating_sub(40));
    let high = pink[1].map(|v| v.saturating_add(40));
    Gradient::Rich([low, high], bg, rgb)
}

#[test]
fn swap_levels_remain_distinct_in_indexed_color() {
    let ramp = swap_ramp(&Scheme::default(), [0; 3], false);
    for age in [0., 0.5, 1.] {
        let levels = [0.25, 0.5, 0.75, 1.].map(|level| ramp.at(level, age).fg);
        assert!(
            levels.windows(2).all(|pair| pair[0] != pair[1]),
            "{levels:?}"
        );
    }
}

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
    // Direction is encoded by hue. Fade older points without changing
    // the hue of low rates to one that resembles the opposite direction.
    pub fn direction(self, enabled: bool) -> Gradient {
        match self.gradient(enabled) {
            Gradient::Plain => Gradient::Plain,
            Gradient::Basic([_, high]) => Gradient::Basic([high; 2]),
            Gradient::Rich([_, high], bg, rgb) => Gradient::Rich([high; 2], bg, rgb),
        }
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
