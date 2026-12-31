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

// Low, half and full utilization. Shift hue as well as brightness so
// adjacent bands survive quantization to the SSH terminal's color cube.
pub(super) const CPU: Accent = Accent(
    [Color::Blue, Color::LightBlue],
    [[59, 102, 206], [0, 183, 241], [124, 249, 255]],
);
pub(super) const RAM: Accent = Accent(
    [Color::Magenta, Color::LightMagenta],
    [[111, 84, 198], [173, 116, 249], [255, 175, 241]],
);
pub(super) const GPU: Accent = Accent(
    [Color::Green, Color::LightGreen],
    [[0, 130, 125], [29, 207, 137], [189, 250, 110]],
);

pub(super) const READ: Accent = Accent::solid(Color::LightYellow, [253, 205, 76]);
pub(super) const WRITE: Accent = Accent::solid(Color::LightRed, [255, 135, 82]);
pub(super) const RX: Accent = Accent::solid(Color::LightCyan, [65, 227, 211]);
pub(super) const TX: Accent = Accent::solid(Color::LightBlue, [132, 169, 253]);

impl Accent {
    const fn solid(ansi: Color, rgb: Rgb) -> Self {
        Self([ansi; 2], [rgb; 3])
    }

    pub fn gradient(self, enabled: bool) -> Gradient {
        Gradient(enabled.then(|| (self, *DEPTH)))
    }

    pub fn style(self, enabled: bool) -> Style {
        self.gradient(enabled).at(1., 0.)
    }
}

pub(super) fn swap(enabled: bool) -> Gradient {
    Accent::solid(RAM.0[0], RAM.1[0]).gradient(enabled)
}

pub(super) fn cache(enabled: bool) -> Gradient {
    Accent::solid(Color::Blue, [101, 117, 221]).gradient(enabled)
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
    let ramp = Accent(CPU.0, [[50, 100, 150], [60, 160, 200], [100, 200, 250]]);
    let rgb = Gradient(Some((ramp, Depth::Truecolor)));
    assert_eq!(rgb.at(0., 0.), Style::new().fg(Color::Rgb(50, 100, 150)));
    assert_eq!(rgb.at(0.5, 0.), Style::new().fg(Color::Rgb(60, 160, 200)));
    assert_eq!(rgb.at(1., 1.), Style::new().fg(Color::Rgb(80, 160, 200)));
    let indexed = Gradient(Some((CPU, Depth::Indexed)));
    assert!(matches!(indexed.at(1., 0.).fg, Some(Color::Indexed(_))));
    assert_ne!(indexed.at(1., 0.), indexed.at(1., 1.));
    let ansi = Gradient(Some((CPU, Depth::Ansi)));
    assert_eq!(ansi.at(0., 1.), MUTED.fg(Color::Blue));
    assert_eq!(ansi.at(1., 0.), Style::new().fg(Color::LightBlue));
    assert_eq!(CPU.gradient(false).at(1., 1.), Style::new());
}

#[test]
fn utilization_bands_survive_ssh_color_quantization() {
    for accent in [CPU, GPU, RAM] {
        let ramp = Gradient(Some((accent, Depth::Indexed)));
        for age in [0., 1.] {
            let bands = [0., 0.5, 1.].map(|level| ramp.at(level, age).fg);
            assert_ne!(bands[0], bands[1]);
            assert_ne!(bands[1], bands[2]);
            assert_ne!(bands[0], bands[2]);
        }
    }
}

#[test]
fn paired_traces_keep_their_label_color_at_every_height() {
    for enabled in [false, true] {
        for (plot, label) in [
            (swap(enabled), RAM.gradient(enabled).at(0., 0.)),
            (cache(enabled), cache(enabled).at(0., 0.)),
            (READ.gradient(enabled), READ.style(enabled)),
            (WRITE.gradient(enabled), WRITE.style(enabled)),
            (RX.gradient(enabled), RX.style(enabled)),
            (TX.gradient(enabled), TX.style(enabled)),
        ] {
            for level in [0., 0.5, 1.] {
                assert_eq!(plot.at(level, 0.), label);
                assert_eq!(plot.at(level, 1.), plot.at(1., 1.));
            }
        }
    }
}
