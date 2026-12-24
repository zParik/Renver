//! Which keys the input overlay shows, and where: the built-in keyboard, or
//! one that the player wrote into a file.

mod nohboard;

use std::path::Path;

use nvr_input_helper::{WHEEL_DOWN, WHEEL_UP, bit};
use serde::Deserialize;

use super::Shown;
use crate::config::Colors;
use crate::overlay::canvas::{Color, Rect};

/// The keys that a layout can show, with the kernel's codes, the texts they
/// have unless the file gives others, and their numbers on Windows, which the
/// files of NohBoard use. The names are those of a US keyboard: `Q` is the key
/// to the right of Tab, whatever is printed on it.
#[rustfmt::skip]
const KEYS: [(&str, u16, &str, u16); 109] = [
    ("Escape", 1, "Esc", 27), ("1", 2, "1", 49), ("2", 3, "2", 50), ("3", 4, "3", 51), ("4", 5, "4", 52), ("5", 6, "5", 53),
    ("6", 7, "6", 54), ("7", 8, "7", 55), ("8", 9, "8", 56), ("9", 10, "9", 57), ("0", 11, "0", 48), ("Minus", 12, "-", 189),
    ("Equal", 13, "=", 187), ("Backspace", 14, "Back", 8), ("Tab", 15, "Tab", 9), ("Q", 16, "Q", 81), ("W", 17, "W", 87),
    ("E", 18, "E", 69), ("R", 19, "R", 82), ("T", 20, "T", 84), ("Y", 21, "Y", 89), ("U", 22, "U", 85), ("I", 23, "I", 73),
    ("O", 24, "O", 79), ("P", 25, "P", 80), ("LeftBracket", 26, "[", 219), ("RightBracket", 27, "]", 221), ("Enter", 28, "Enter", 13),
    ("Ctrl", 29, "Ctrl", 162), ("A", 30, "A", 65), ("S", 31, "S", 83), ("D", 32, "D", 68), ("F", 33, "F", 70), ("G", 34, "G", 71),
    ("H", 35, "H", 72), ("J", 36, "J", 74), ("K", 37, "K", 75), ("L", 38, "L", 76), ("Semicolon", 39, ";", 186),
    ("Apostrophe", 40, "'", 222), ("Grave", 41, "`", 192), ("Shift", 42, "Shift", 160), ("Backslash", 43, "\\", 220), ("Z", 44, "Z", 90),
    ("X", 45, "X", 88), ("C", 46, "C", 67), ("V", 47, "V", 86), ("B", 48, "B", 66), ("N", 49, "N", 78), ("M", 50, "M", 77),
    ("Comma", 51, ",", 188), ("Period", 52, ".", 190), ("Slash", 53, "/", 191), ("RightShift", 54, "Shift", 161),
    ("NumMultiply", 55, "*", 106), ("Alt", 56, "Alt", 164), ("Space", 57, "Space", 32), ("CapsLock", 58, "Caps", 20), ("F1", 59, "F1", 112),
    ("F2", 60, "F2", 113), ("F3", 61, "F3", 114), ("F4", 62, "F4", 115), ("F5", 63, "F5", 116), ("F6", 64, "F6", 117),
    ("F7", 65, "F7", 118), ("F8", 66, "F8", 119), ("F9", 67, "F9", 120), ("F10", 68, "F10", 121), ("NumLock", 69, "Num", 144),
    ("ScrollLock", 70, "Scroll", 145), ("Num7", 71, "7", 103), ("Num8", 72, "8", 104), ("Num9", 73, "9", 105), ("NumMinus", 74, "-", 109),
    ("Num4", 75, "4", 100), ("Num5", 76, "5", 101), ("Num6", 77, "6", 102), ("NumPlus", 78, "+", 107), ("Num1", 79, "1", 97),
    ("Num2", 80, "2", 98), ("Num3", 81, "3", 99), ("Num0", 82, "0", 96), ("NumPeriod", 83, ".", 110), ("Less", 86, "<", 226),
    ("F11", 87, "F11", 122), ("F12", 88, "F12", 123), ("NumEnter", 96, "Enter", 1025), ("RightCtrl", 97, "Ctrl", 163),
    ("NumSlash", 98, "/", 111), ("Print", 99, "Print", 44), ("RightAlt", 100, "Alt", 165), ("Home", 102, "Home", 36), ("Up", 103, "↑", 38),
    ("PageUp", 104, "PgUp", 33), ("Left", 105, "←", 37), ("Right", 106, "→", 39), ("End", 107, "End", 35), ("Down", 108, "↓", 40),
    ("PageDown", 109, "PgDn", 34), ("Insert", 110, "Ins", 45), ("Delete", 111, "Del", 46), ("Win", 125, "Win", 91),
    ("RightWin", 126, "Win", 92), ("Menu", 127, "Menu", 93), ("MouseLeft", 0x110, "LMB", 0), ("MouseRight", 0x111, "RMB", 0),
    ("MouseMiddle", 0x112, "MMB", 0), ("MouseBack", 0x113, "M4", 0), ("MouseForward", 0x114, "M5", 0),
];
/// A step of the wheel, which is no key and has no code.
const WHEEL: [(&str, u128, &str); 2] = [("WheelUp", WHEEL_UP, "Up"), ("WheelDown", WHEEL_DOWN, "Down")];

/// The input that a layout calls `name`, its name as this file writes it, and
/// its usual text.
fn known(name: &str) -> Option<(u128, &'static str, &'static str)> {
    let keys = KEYS.iter().filter_map(|(key, code, text, _)| Some((bit(*code)?, *key, *text)));
    keys.chain(WHEEL.map(|(key, input, text)| (input, key, text))).find(|(_, key, _)| key.eq_ignore_ascii_case(name))
}

/// The largest overlay, in its own units: as wide and high as the video.
const LARGEST: (f32, f32) = (1920.0, 1080.0);
/// The buttons of the drawn mouse.
const MOUSE: [u16; 5] = [0x110, 0x111, 0x112, 0x113, 0x114];
/// More keys than any keyboard has.
const MOST_KEYS: usize = 200;

/// One key of a layout.
#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    /// Its bit in a message of the key reader.
    pub input: u128,
    name: &'static str,
    pub text: String,
    pub rect: Rect,
}

/// The keys and the mouse. One unit is one pixel of a video that is 1080
/// pixels high.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub keys: Vec<Key>,
    /// The top left corner of the drawn mouse, and the size of one of its
    /// units, of which it is 100 wide and 170 high.
    pub mouse: Option<(f32, f32, f32)>,
    /// The colors that it has in the standard theme.
    pub colors: Colors,
    pub width: f32,
    pub height: f32,
}

/// The file as it is written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    colors: FileColors,
    mouse: Option<FileMouse>,
    #[serde(default)]
    key: Vec<FileKey>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct FileColors {
    held: Option<Color>,
    held_letter: Option<Color>,
    idle: Option<Color>,
    letter: Option<Color>,
    mouse: Option<Color>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileMouse {
    x: f32,
    y: f32,
    #[serde(default = "one")]
    scale: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileKey {
    key: String,
    text: Option<String>,
    x: f32,
    y: f32,
    #[serde(default = "forty")]
    width: f32,
    #[serde(default = "forty")]
    height: f32,
}

fn one() -> f32 {
    1.0
}

fn forty() -> f32 {
    40.0
}

/// Collects the keys of a file and checks them.
#[derive(Default)]
struct Builder {
    keys: Vec<Key>,
    size: (f32, f32),
}

impl Builder {
    /// Makes sure that something fits, and makes room for it.
    fn fit(&mut self, name: &str, rect: Rect) -> Result<(), String> {
        // Also false for what is not a number.
        let fits = rect.x >= 0.0 && rect.y >= 0.0 && rect.w >= 4.0 && rect.h >= 4.0 && rect.right() <= LARGEST.0 && rect.bottom() <= LARGEST.1;
        self.size = (self.size.0.max(rect.right()), self.size.1.max(rect.bottom()));
        fits.then_some(()).ok_or_else(|| format!("{name} does not fit: a layout is up to {} wide and {} high, and starts at 0", LARGEST.0, LARGEST.1))
    }

    fn key(&mut self, name: &str, text: Option<String>, rect: Rect) -> Result<(), String> {
        let (input, name, usual) = known(name).ok_or_else(|| format!("there is no key {name:?}, the README lists them"))?;
        self.fit(name, rect)?;
        if self.keys.len() == MOST_KEYS {
            return Err(format!("it has more than {MOST_KEYS} keys"));
        }
        // The overlay has one line for each key.
        let text = text.map_or_else(|| usual.to_string(), |text| text.replace(char::is_control, " "));
        self.keys.push(Key { input, name, text, rect });
        Ok(())
    }

    fn build(self, mouse: Option<(f32, f32, f32)>, colors: Colors) -> Layout {
        Layout { keys: self.keys, mouse, colors, width: self.size.0, height: self.size.1 }
    }
}

impl Key {
    /// The text that the key has unless a file gives another.
    pub fn usual_text(&self) -> &'static str {
        known(self.name).map_or("", |(.., text)| text)
    }
}

impl Layout {
    /// The left half of a keyboard, and a mouse.
    pub fn built_in() -> Self {
        // The name of the key, and its left edge and width in key widths, by
        // row. The keys sit where they do on a keyboard.
        #[rustfmt::skip]
        const ROWS: [&[(&str, f32, f32)]; 5] = [
            &[("1", 1.0, 1.0), ("2", 2.0, 1.0), ("3", 3.0, 1.0), ("4", 4.0, 1.0)],
            &[("Tab", 0.0, 1.5), ("Q", 1.5, 1.0), ("W", 2.5, 1.0), ("E", 3.5, 1.0), ("R", 4.5, 1.0), ("T", 5.5, 1.0)],
            &[("A", 1.75, 1.0), ("S", 2.75, 1.0), ("D", 3.75, 1.0), ("F", 4.75, 1.0), ("G", 5.75, 1.0)],
            &[("Shift", 0.0, 2.25), ("Z", 2.25, 1.0), ("X", 3.25, 1.0), ("C", 4.25, 1.0), ("V", 5.25, 1.0)],
            &[("Ctrl", 0.0, 1.5), ("Alt", 1.5, 1.5), ("Space", 3.0, 3.75)],
        ];
        // From one key to the next, and the space between two keys.
        const PITCH: f32 = 45.0;
        const GAP: f32 = 5.0;
        let mut builder = Builder::default();
        for (row, keys) in ROWS.iter().enumerate() {
            for (name, left, width) in *keys {
                let rect = Rect::new(left * PITCH, row as f32 * PITCH, width * PITCH - GAP, PITCH - GAP);
                builder.key(name, None, rect).expect("the built-in keys are known and fit");
            }
        }
        Self { width: 440.0, height: 220.0, ..builder.build(Some((328.0, 14.0, 1.12)), Colors::STANDARD) }
    }

    /// Reads a layout, or a `keyboard.json` of NohBoard with the style beside
    /// it.
    pub fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
        if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("json")) {
            let style = nohboard::style_beside(path);
            return nohboard::parse(&text, style.as_deref()).map_err(|error| format!("{}: {error}", path.display()));
        }
        Self::parse(&text).map_err(|error| format!("{}: {error}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let file: File = toml::from_str(text).map_err(|error| {
            let line = error.span().map(|span| text[..span.start].matches('\n').count() + 1);
            line.map_or_else(|| error.message().to_string(), |line| format!("line {line}: {}", error.message()))
        })?;
        if file.key.is_empty() && file.mouse.is_none() {
            return Err("it has neither a [[key]] nor a [mouse]".to_string());
        }
        let mut builder = Builder::default();
        for key in file.key {
            builder.key(&key.key, key.text, Rect::new(key.x, key.y, key.width, key.height))?;
        }
        let mouse = file.mouse.map(|mouse| (mouse.x, mouse.y, mouse.scale));
        if let Some((x, y, scale)) = mouse {
            builder.fit("the mouse", Rect::new(x, y, 100.0 * scale, 170.0 * scale))?;
        }
        let (own, usual) = (file.colors, Colors::STANDARD);
        let colors = Colors {
            held: own.held.unwrap_or(usual.held),
            held_letter: own.held_letter.unwrap_or(usual.held_letter),
            idle: own.idle.unwrap_or(usual.idle),
            letter: own.letter.unwrap_or(usual.letter),
            mouse: own.mouse.or(own.held).unwrap_or(usual.mouse),
            ..usual
        };
        Ok(builder.build(mouse, colors))
    }

    /// The layout as a file that `parse` reads.
    pub fn to_file(&self) -> String {
        let mut text = "# Keys for the input overlay of Renver. One unit is one pixel of a 1080p video.\n".to_string();
        let Colors { held, held_letter, idle, letter, mouse, .. } = self.colors;
        text += &format!("\n[colors]\nheld = \"{held}\"\nheld_letter = \"{held_letter}\"\nidle = \"{idle}\"\nletter = \"{letter}\"\nmouse = \"{mouse}\"\n");
        if let Some((x, y, scale)) = self.mouse {
            text += &format!("\n[mouse]\nx = {x}\ny = {y}\nscale = {scale}\n");
        }
        for Key { name, text: letters, rect: Rect { x, y, w, h }, .. } in &self.keys {
            let letters = toml_edit::Value::from(letters.as_str());
            text += &format!("\n[[key]]\nkey = \"{name}\"\ntext = {letters}\nx = {x}\ny = {y}\nwidth = {w}\nheight = {h}\n");
        }
        text
    }

    /// Everything that it shows.
    fn shows(&self) -> u128 {
        let mouse = if self.mouse.is_some() { MOUSE.iter().filter_map(|code| bit(*code)).sum::<u128>() | WHEEL_UP | WHEEL_DOWN } else { 0 };
        self.keys.iter().fold(mouse, |all, key| all | key.input)
    }

    /// The inputs to read for it.
    pub fn inputs(&self) -> u128 {
        let (shows, wheel) = (self.shows(), WHEEL_UP | WHEEL_DOWN);
        // A device is read for its buttons, so the wheel needs one of them.
        let button = if shows & wheel != 0 { bit(MOUSE[0]).unwrap_or_default() } else { 0 };
        shows & !wheel | button
    }

    /// `shown` without what the layout does not have.
    pub fn seen(&self, shown: Shown) -> Shown {
        Shown { inputs: shown.inputs & self.shows(), motion: if self.mouse.is_some() { shown.motion } else { [0, 0] } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_that_can_be_read_has_a_name() {
        assert_eq!(KEYS.map(|(_, code, ..)| code), nvr_input_helper::INPUTS);
        for (index, (name, ..)) in KEYS.iter().enumerate() {
            assert!(!KEYS[..index].iter().any(|(other, ..)| other.eq_ignore_ascii_case(name)), "{name} is there twice");
        }
    }

    #[test]
    fn the_font_has_every_usual_text() {
        let fonts = crate::overlay::canvas::Fonts::new();
        for text in KEYS.iter().map(|(_, _, text, _)| *text).chain(WHEEL.map(|(.., text)| text)) {
            assert!(fonts.has(crate::overlay::canvas::Face::SemiBold, text), "{text}");
        }
    }

    #[test]
    fn a_layout_survives_its_file() {
        let layout = Layout::built_in();
        let read = Layout::parse(&layout.to_file()).unwrap();
        assert_eq!((&read.keys, read.mouse, read.colors), (&layout.keys, layout.mouse, layout.colors));
        let mut builder = Builder::default();
        builder.key("space", Some("say \"hi\" \\ ü".to_string()), Rect::new(0.5, 0.0, 300.25, 40.0)).unwrap();
        let odd = builder.build(None, Colors { held: Color(0x12_34_56), ..Colors::STANDARD });
        assert_eq!(Layout::parse(&odd.to_file()).unwrap(), odd);
    }

    #[test]
    fn a_short_file_is_enough() {
        let layout = Layout::parse("[[key]]\nkey = \"w\"\nx = 45\ny = 0\n[[key]]\nkey = \"MouseLeft\"\ntext = \"Shoot\"\nx = 0\ny = 45\nwidth = 130\n").unwrap();
        assert_eq!((layout.width, layout.height, layout.mouse), (130.0, 85.0, None));
        assert_eq!((layout.keys[0].text.as_str(), layout.keys[1].text.as_str()), ("W", "Shoot"));
        let (w, left) = (bit(17).unwrap(), bit(0x110).unwrap());
        assert_eq!(layout.inputs(), w | left);
        // Nothing else is shown, so nothing else changes the picture.
        assert_eq!(layout.seen(Shown { inputs: u128::MAX, motion: [3, 4] }), Shown { inputs: w | left, motion: [0, 0] });
    }

    #[test]
    fn only_what_is_shown_is_read() {
        let codes = [2, 3, 4, 5, 15, 16, 17, 18, 19, 20, 29, 30, 31, 32, 33, 34, 42, 44, 45, 46, 47, 56, 57, 0x110, 0x111, 0x112, 0x113, 0x114];
        assert_eq!(Layout::built_in().inputs(), codes.iter().map(|code| bit(*code).unwrap()).sum::<u128>());
        let wheel = Layout::parse("[[key]]\nkey = \"WheelUp\"\nx = 0\ny = 0").unwrap();
        assert_eq!(wheel.inputs(), bit(0x110).unwrap(), "a mouse has to be read for its wheel");
        assert_eq!(wheel.seen(Shown { inputs: u128::MAX, motion: [0, 0] }).inputs, WHEEL_UP);
    }

    #[test]
    fn a_wrong_file_is_refused_with_the_reason() {
        for (text, reason) in [
            ("", "neither"),
            ("[[key]]\nkey = \"Fire\"\nx = 0\ny = 0", "no key \"Fire\""),
            ("[[key]]\nkey = \"W\"\nx = 1900\ny = 0", "does not fit"),
            ("[[key]]\nkey = \"W\"\nx = nan\ny = 0", "does not fit"),
            ("[[key]]\nkey = \"W\"\nx = -1\ny = 0", "does not fit"),
            ("[mouse]\nx = 0\ny = 0\nscale = inf", "does not fit"),
            ("[[key]]\nkey = \"W\"\nx = 0\ny = 0\ncolour = 3", "line 5"),
            ("[colors]\nheld = \"pink\"\n[mouse]\nx = 0\ny = 0", "line 2"),
            ("[[key]]\nkey = \"W\"", "missing field"),
        ] {
            let error = Layout::parse(text).unwrap_err();
            assert!(error.contains(reason), "{text:?}: {error}");
        }
        let many = "[[key]]\nkey = \"W\"\nx = 0\ny = 0\n".repeat(MOST_KEYS + 1);
        assert!(Layout::parse(&many).unwrap_err().contains("more than"));
    }
}
