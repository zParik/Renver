//! The accent of Renver's windows: its own pink, or the colour that the desktop
//! asks for. Black, white and grey are the same with either.

use serde::Deserialize;

use super::canvas::{BLACK, Color, DEEP_PINK, PALE_PINK, PINK, WHITE};
use crate::config::{Config, Scheme};

/// The least contrast of text that is easy to read, by WCAG.
const READABLE: f32 = 4.5;

/// The least contrast of two colours that are told apart at a glance.
const APART: f32 = 1.25;

/// One colour in the shades that the windows use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accent {
    /// Fills and outlines. Text on it is black.
    pub main: Color,
    /// The same below the pointer.
    pub lit: Color,
    /// What is on its way out. Text on it is white.
    pub deep: Color,
    /// Text on black that stands out.
    pub pale: Color,
}

/// The file that a program such as Matugen writes.
#[derive(Deserialize)]
struct File {
    accent: Color,
}

impl Accent {
    pub const PINK: Self = Self { main: PINK, lit: Color(0xff5a9f), deep: DEEP_PINK, pale: PALE_PINK };

    /// The shades of `color`, which gets lighter if black text on it, or the
    /// colour itself on a black window, would be hard to see.
    pub fn from_color(color: Color) -> Self {
        let main = mixed_until(color, 0.0, WHITE, BLACK);
        let deep = mixed_until(main, 0.35, BLACK, WHITE);
        let pale = mix(main, WHITE, 0.7);
        if contrast(pale, WHITE) < APART {
            // Nothing lighter would differ from the white text around it.
            return Self { main, lit: mix(main, BLACK, 0.12), deep, pale: mix(main, BLACK, 0.25) };
        }
        Self { main, lit: mix(main, WHITE, 0.2), deep, pale }
    }

    /// The accent in the text of a theme file, if it holds one.
    fn parse(text: &str) -> Option<Self> {
        toml::from_str(text).ok().map(|File { accent }| Self::from_color(accent))
    }

    /// The accent in `theme.toml` beside the config file. Nothing where no
    /// program writes one, and on Windows.
    pub fn of_system() -> Option<Self> {
        if cfg!(windows) {
            return None;
        }
        Self::parse(&std::fs::read_to_string(Config::path().with_file_name("theme.toml")).ok()?)
    }

    /// The accent that `config` asks for, where `system` is that of the desktop.
    pub fn chosen(config: &Config, system: Option<Self>) -> Self {
        system.filter(|_| config.theme == Scheme::System).unwrap_or(Self::PINK)
    }
}

/// `color` with a share of `other` in it, from 0 to 1.
fn mix(color: Color, other: Color, share: f32) -> Color {
    let part = |shift: u32| {
        let [from, to] = [color, other].map(|color| (color.0 >> shift & 0xff) as f32);
        ((from + (to - from) * share).round() as u32) << shift
    };
    Color(part(16) | part(8) | part(0))
}

/// `color` with at least `share` of `other` in it, and as much more as makes it
/// readable with `against`.
fn mixed_until(color: Color, share: f32, other: Color, against: Color) -> Color {
    (0..=20).map(|step| mix(color, other, share + (1.0 - share) * step as f32 / 20.0)).find(|mixed| contrast(*mixed, against) >= READABLE).unwrap_or(other)
}

/// How far apart two colours are in brightness, from 1 to 21, by WCAG.
fn contrast(a: Color, b: Color) -> f32 {
    let light = |color: Color| {
        let part = |shift: u32| {
            let value = (color.0 >> shift & 0xff) as f32 / 255.0;
            if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0) + 0.05
    };
    let (a, b) = (light(a), light(b));
    a.max(b) / a.min(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_accent_can_be_read() {
        for color in [0x000000, 0xffffff, 0x808080, 0x0000ff, 0x00ff00, 0xff0000, 0xffff00, 0x1a0033, 0x737bde, 0xffb4ab, 0xff2e88] {
            let Accent { main, lit, deep, pale } = Accent::from_color(Color(color));
            for (text, ground) in [(BLACK, main), (BLACK, lit), (BLACK, pale), (WHITE, deep)] {
                assert!(contrast(text, ground) >= READABLE, "{text} on {ground}, from {color:06x}");
            }
        }
    }

    #[test]
    fn the_shades_of_a_light_accent_can_be_told_apart() {
        // Matugen's own colours for dark themes are all about as light as the first.
        for color in [0xbec2ff, 0xffffff, 0xffff00, 0x00ff00, 0xffb4ab, 0x808080, 0x737bde, 0x000000] {
            let Accent { main, lit, deep, pale } = Accent::from_color(Color(color));
            for (one, other, least) in [(pale, WHITE, 1.25), (pale, main, 1.25), (deep, main, 1.25), (lit, main, 1.08)] {
                assert!(contrast(one, other) >= least, "{one} and {other}, from {color:06x}");
            }
        }
    }

    #[test]
    fn a_colour_that_can_be_read_stays_as_it_is() {
        assert_eq!(Accent::from_color(Color(0x737bde)).main, Color(0x737bde));
        assert_eq!(Accent::from_color(PINK).main, PINK);
    }

    #[test]
    fn a_theme_file_names_the_accent() {
        let blue = Some(Accent::from_color(Color(0x737bde)));
        assert_eq!(Accent::parse("# by Matugen\naccent = \"#737BDE\"\n"), blue);
        assert_eq!(Accent::parse("accent = \"#737bde\"\nlater = 1\n"), blue, "a newer file");
        for broken in ["", "accent = \"\"", "accent = \"737bde\"", "accent = \"#737b", "accent = \"{{colors.primary.dark.hex}}\""] {
            assert_eq!(Accent::parse(broken), None, "{broken}");
        }
    }

    #[test]
    fn the_accent_is_pink_unless_the_settings_ask_for_another() {
        let blue = Accent::from_color(Color(0x737bde));
        let system = Config { theme: Scheme::System, ..Config::default() };
        assert_eq!(Accent::chosen(&Config::default(), Some(blue)), Accent::PINK);
        assert_eq!(Accent::chosen(&system, Some(blue)), blue);
        assert_eq!(Accent::chosen(&system, None), Accent::PINK);
    }
}
