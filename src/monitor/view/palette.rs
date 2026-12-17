//! Graphs interpolate normal → bright vertically and fade older samples.
use std::sync::LazyLock;

use super::MUTED;
use ratatui::style::{Color, Style};

static COLORS: LazyLock<u16> = LazyLock::new(crossterm::style::available_color_count);
static SCHEME: LazyLock<Option<serde_json::Value>> = LazyLock::new(|| {
    let path = std::env::var_os("STOP_THEME")?;
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
});

type Rgb = [u8; 3];
#[derive(Clone, Copy)]
pub(super) struct Accent {
    keys: [&'static str; 2],
    ansi: [Color; 2],
    defaults: [Rgb; 2],
}

const fn accent(keys: [&'static str; 2], ansi: [Color; 2], defaults: [Rgb; 2]) -> Accent {
    Accent {
        keys,
        ansi,
        defaults,
    }
}

pub(super) const CPU: Accent = accent(
    ["cyan", "brightCyan"],
    [Color::Cyan, Color::LightCyan],
    [[70, 145, 220], [95, 215, 255]],
);
pub(super) const RAM: Accent = accent(
    ["purple", "brightPurple"],
    [Color::Magenta, Color::LightMagenta],
    [[155, 110, 220], [215, 175, 255]],
);
pub(super) const GPU: Accent = accent(
    ["green", "brightGreen"],
    [Color::Green, Color::LightGreen],
    [[40, 180, 155], [95, 255, 135]],
);
pub(super) const READ: Accent = accent(
    ["yellow", "brightYellow"],
    [Color::Yellow, Color::LightYellow],
    [[255, 145, 50], [255, 215, 95]],
);
pub(super) const WRITE: Accent = accent(
    ["red", "brightRed"],
    [Color::Red, Color::LightRed],
    [[210, 75, 110], [255, 135, 95]],
);
pub(super) const RX: Accent = accent(
    ["green", "brightGreen"],
    [Color::Green, Color::LightGreen],
    [[35, 180, 155], [95, 215, 175]],
);
pub(super) const TX: Accent = accent(
    ["blue", "brightBlue"],
    [Color::Blue, Color::LightBlue],
    [[100, 110, 220], [135, 175, 255]],
);

impl Accent {
    fn stops(self, scheme: Option<&serde_json::Value>) -> [Rgb; 2] {
        let Some(scheme) = scheme else {
            return self.defaults;
        };
        match self
            .keys
            .map(|key| scheme.get(key)?.as_str()?.parse::<Color>().ok())
        {
            [Some(Color::Rgb(r, g, b)), Some(Color::Rgb(x, y, z))] => [[r, g, b], [x, y, z]],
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
        Gradient::Rich(self.stops(SCHEME.as_ref()), *COLORS > 256)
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
    let scheme = serde_json::json!({"cyan":"#0064c8", "brightCyan":"#64c8fa","purple":"#abcdef"});
    let stops = CPU.stops(Some(&scheme));
    assert_eq!(RAM.stops(Some(&scheme)), RAM.defaults);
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
