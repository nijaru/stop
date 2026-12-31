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
    [Color::Cyan, Color::LightCyan],
    [[64, 129, 192], [52, 180, 241], [133, 226, 255]],
);
pub(super) const RAM: Accent = Accent(
    [Color::Blue, Color::LightBlue],
    [[129, 112, 196], [152, 135, 232], [184, 173, 255]],
);
pub(super) const GPU: Accent = Accent(
    [Color::Green, Color::LightGreen],
    [[33, 144, 119], [53, 194, 147], [127, 238, 179]],
);

// Paired traces retain distinct hues even when both reach the same level.
pub(super) const READ: Accent = Accent(
    [Color::Yellow, Color::LightYellow],
    [[167, 119, 54], [227, 163, 66], [255, 211, 117]],
);
pub(super) const WRITE: Accent = Accent(
    [Color::Red, Color::LightRed],
    [[189, 96, 98], [231, 115, 114], [255, 160, 127]],
);
pub(super) const RX: Accent = Accent(
    [Color::Cyan, Color::LightCyan],
    [[25, 144, 164], [34, 188, 198], [99, 227, 224]],
);
pub(super) const TX: Accent = Accent(
    [Color::Blue, Color::LightBlue],
    [[93, 124, 191], [112, 149, 233], [151, 187, 255]],
);
pub(super) const SWAP: Accent = Accent(
    [Color::Magenta, Color::LightMagenta],
    [[147, 108, 173], [162, 125, 204], [199, 161, 237]],
);
pub(super) const CACHE: Accent = Accent(
    [Color::Blue, Color::LightBlue],
    [[80, 131, 172], [99, 147, 203], [137, 194, 237]],
);

impl Accent {
    pub fn gradient(self, enabled: bool) -> Gradient {
        Gradient(enabled.then(|| (self, *DEPTH)))
    }

    pub fn style(self, enabled: bool) -> Style {
        self.gradient(enabled).at(1., 0.)
    }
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
        Style::new().fg(rgb(depth, [r, g, b]))
    }
}

fn rgb(depth: Depth, [r, g, b]: Rgb) -> Color {
    if matches!(depth, Depth::Truecolor) {
        return Color::Rgb(r, g, b);
    }
    // Nearest xterm cube channel: 0, 95, 135, 175, 215, 255.
    let [r, g, b] = [r, g, b].map(|v| {
        if v < 48 {
            0
        } else {
            1 + v.saturating_sub(75) / 40
        }
    });
    Color::Indexed(16 + 36 * r + 6 * g + b)
}

// Controls and focus share a quieter ink than the live data. Reverse the
// foreground for selection so the terminal still supplies the text color.
pub(super) fn focus(color: bool) -> Style {
    if !color || matches!(*DEPTH, Depth::Ansi) {
        Style::new()
    } else {
        Style::new().fg(rgb(*DEPTH, [151, 184, 217]))
    }
}

pub(super) fn selection(color: bool) -> Style {
    focus(color)
        .remove_modifier(ratatui::style::Modifier::DIM)
        .add_modifier(ratatui::style::Modifier::REVERSED)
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
    assert_eq!(ansi.at(0., 1.), MUTED.fg(Color::Cyan));
    assert_eq!(ansi.at(1., 0.), Style::new().fg(Color::LightCyan));
    assert_eq!(CPU.gradient(false).at(1., 1.), Style::new());
}

#[test]
fn faintest_history_stays_visible_on_dark_backgrounds() {
    // Relative luminance in linear sRGB. Check the oldest low-activity
    // dots against the dark canvas used in the dashboard examples.
    let luminance = |rgb: Rgb| {
        let [r, g, b] = rgb.map(|v| {
            let v = f32::from(v) / 255.;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    for accent in [CPU, GPU, RAM, READ, WRITE, RX, TX, SWAP, CACHE] {
        let ramp = Gradient(Some((accent, Depth::Truecolor)));
        let Some(Color::Rgb(r, g, b)) = ramp.at(0., 1.).fg else {
            unreachable!()
        };
        let contrast = (luminance([r, g, b]) + 0.05) / (luminance([16, 21, 30]) + 0.05);
        assert!(contrast >= 3., "{r}, {g}, {b}: {contrast}");
    }
}

#[test]
fn utilization_bands_survive_ssh_color_quantization() {
    for accent in [CPU, GPU, RAM, READ, WRITE, RX, TX, SWAP, CACHE] {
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
fn paired_traces_stay_distinguishable_at_matched_levels() {
    for (a, b) in [(READ, WRITE), (RX, TX), (SWAP, CACHE)] {
        for depth in [Depth::Ansi, Depth::Indexed, Depth::Truecolor] {
            for level in [0., 0.5, 1.] {
                let style = |accent| Gradient(Some((accent, depth))).at(level, 0.);
                assert_ne!(style(a), style(b));
            }
        }
    }
}
