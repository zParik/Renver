//! Reads the keyboards of NohBoard, for players who come from it: where the
//! keys are, their texts, and the colors of the style. Pictures, fonts and the
//! circle that shows the speed of the mouse are left out.

use std::path::Path;

use serde::Deserialize;

use super::{Builder, KEYS, Layout, WHEEL};
use crate::config::Colors;
use crate::overlay::canvas::{Color, Rect};

/// The buttons and the wheel in the order of NohBoard's numbers. It also has
/// numbers for a wheel that goes sideways.
const BUTTONS: [&str; 5] = ["MouseLeft", "MouseRight", "MouseMiddle", "MouseBack", "MouseForward"];

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Keyboard {
    elements: Vec<Element>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Element {
    #[serde(rename = "__type")]
    kind: String,
    #[serde(default)]
    boundaries: Vec<Point>,
    #[serde(default)]
    key_codes: Vec<u32>,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Point {
    x: f32,
    y: f32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Style {
    default_key_style: States,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct States {
    loose: Look,
    pressed: Look,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Look {
    background: Rgb,
    text: Rgb,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "PascalCase")]
struct Rgb {
    red: u8,
    green: u8,
    blue: u8,
}

impl Rgb {
    /// How bright it looks, up to 2550.
    fn light(self) -> u32 {
        u32::from(self.red) * 3 + u32::from(self.green) * 6 + u32::from(self.blue)
    }

    /// Whether it can be seen on a key that is not held, which is nearly black.
    fn bright(self) -> bool {
        self.light() > 700
    }

    fn color(self) -> Color {
        Color(u32::from_be_bytes([0, self.red, self.green, self.blue]))
    }
}

impl Style {
    fn colors(&self) -> Colors {
        let (loose, pressed, usual) = (&self.default_key_style.loose, &self.default_key_style.pressed, Colors::STANDARD);
        // A held key has to differ from the others.
        let (held, held_letter) = if pressed.background.bright() { (pressed.background, pressed.text) } else { (pressed.text, pressed.background) };
        if !held.bright() {
            return usual;
        }
        let idle = [loose.background, loose.text].into_iter().find(|color| color.bright()).map_or(usual.idle, Rgb::color);
        let letter = if loose.text.bright() { loose.text.color() } else { idle };
        // Some styles hide the letters, or have them in a picture.
        let readable = held.light().abs_diff(held_letter.light()) > 500;
        let held_letter = if readable { held_letter.color() } else { usual.held_letter };
        Colors { held: held.color(), held_letter, idle, letter, mouse: held.color(), ..usual }
    }
}

/// The style in the folder of a keyboard, if there is only one. With more of
/// them only NohBoard knows which was in use.
pub fn style_beside(keyboard: &Path) -> Option<String> {
    let files = std::fs::read_dir(keyboard.parent()?).ok()?.flatten().map(|file| file.path());
    let mut styles = files.filter(|path| path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("style")));
    let only = styles.next().filter(|_| styles.next().is_none())?;
    std::fs::read_to_string(only).ok()
}

/// `text` as strict JSON. NohBoard writes a mark at the start, and accepts a
/// comma after the last item of a list, which some of its own files have.
fn strict(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut quoted, mut escaped) = (false, false);
    for letter in text.trim_start_matches('\u{feff}').chars() {
        if !quoted && matches!(letter, ']' | '}') {
            let end = out.trim_end().len();
            if out[..end].ends_with(',') {
                out.truncate(end - 1);
            }
        }
        out.push(letter);
        (quoted, escaped) = match letter {
            '"' if !escaped => (!quoted, false),
            '\\' => (quoted, quoted && !escaped),
            _ => (quoted, false),
        };
    }
    out
}

/// The name in our own files of what `element` shows, if Renver can show it.
fn name(element: &Element) -> Option<&'static str> {
    let [code] = element.key_codes[..] else { return None };
    match element.kind.split(':').next()? {
        "KeyboardKey" => KEYS.iter().find(|(.., number)| *number != 0 && u32::from(*number) == code).map(|(name, ..)| *name),
        "MouseKey" => BUTTONS.get(code as usize).copied(),
        "MouseScroll" => WHEEL.get(code as usize).map(|(name, ..)| *name),
        _ => None,
    }
}

/// The smallest rectangle around a shape. Nearly all of them are rectangles.
fn around(points: &[Point]) -> Option<Rect> {
    let first = points.first()?;
    let (mut left, mut top, mut right, mut bottom) = (first.x, first.y, first.x, first.y);
    for point in points {
        (left, right) = (left.min(point.x), right.max(point.x));
        (top, bottom) = (top.min(point.y), bottom.max(point.y));
    }
    Some(Rect::new(left, top, right - left, bottom - top))
}

pub fn parse(keyboard: &str, style: Option<&str>) -> Result<Layout, String> {
    let read = |error: serde_json::Error| format!("this is no keyboard of NohBoard: {error}");
    let keyboard: Keyboard = serde_json::from_str(&strict(keyboard)).map_err(read)?;
    let colors = match style {
        Some(style) => serde_json::from_str::<Style>(&strict(style)).map_err(|error| format!("the style beside it: {error}"))?.colors(),
        None => Colors::STANDARD,
    };
    let keys: Vec<_> = keyboard.elements.iter().filter_map(|element| Some((name(element)?, element.text.clone(), around(&element.boundaries)?))).collect();
    if keys.is_empty() {
        return Err("it has no key that Renver knows".to_string());
    }
    // Without the empty space around the keys.
    let (left, top) = keys.iter().fold((f32::MAX, f32::MAX), |(left, top), (.., rect)| (left.min(rect.x), top.min(rect.y)));
    let mut builder = Builder::default();
    for (name, text, rect) in keys {
        builder.key(name, text, Rect::new(rect.x - left, rect.y - top, rect.w, rect.h))?;
    }
    Ok(builder.build(None, colors))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYBOARD: &str = r#"{"Version": 2, "Width": 300, "Height": 100, "Elements": [
        {"__type": "KeyboardKey", "Id": 1, "Boundaries": [{"X": 109, "Y": 9}, {"X": 152, "Y": 9}, {"X": 152, "Y": 52}, {"X": 109, "Y": 52}],
         "KeyCodes": [90], "Text": "say \"}, ]", "ShiftText": "Z", "ChangeOnCaps": true, "TextPosition": {"X": 120, "Y": 20}},
        {"__type": "MouseScroll", "Id": 2, "Boundaries": [{"X": 9, "Y": 60}, {"X": 40, "Y": 55}, {"X": 40, "Y": 80}], "KeyCodes": [1], "Text": "", "TextPosition": {"X": 0, "Y": 0}},
        {"__type": "MouseScroll", "Id": 3, "Boundaries": [{"X": 9, "Y": 60}], "KeyCodes": [2], "Text": ""},
        {"__type": "MouseSpeedIndicator", "Id": 4, "Location": {"X": 200, "Y": 50}, "Radius": 30},
    ]}"#;

    fn style(loose: [u8; 6], pressed: [u8; 6]) -> String {
        let look = |[a, b, c, d, e, f]: [u8; 6]| format!(r#"{{"Background": {{"Red": {a}, "Green": {b}, "Blue": {c}}}, "Text": {{"Red": {d}, "Green": {e}, "Blue": {f}}}, "ShowOutline": false}}"#);
        format!("\u{feff}{{\"DefaultKeyStyle\": {{\"Loose\": {}, \"Pressed\": {}}}, \"ElementStyles\": []}}", look(loose), look(pressed))
    }

    #[test]
    fn a_keyboard_keeps_its_places_and_texts() {
        let layout = parse(KEYBOARD, None).unwrap();
        let keys: Vec<_> = layout.keys.iter().map(|key| (key.name, key.text.as_str(), key.rect)).collect();
        assert_eq!(keys, [("Z", "say \"}, ]", Rect::new(100.0, 0.0, 43.0, 43.0)), ("WheelDown", "", Rect::new(0.0, 46.0, 31.0, 25.0))]);
        assert_eq!((layout.width, layout.height, layout.colors), (143.0, 71.0, Colors::STANDARD));
        // And it becomes a file of our own.
        assert_eq!(Layout::parse(&layout.to_file()).unwrap(), layout);
    }

    #[test]
    fn the_colors_stay_readable_on_dark_keys() {
        let colors = |loose, pressed| parse(KEYBOARD, Some(&style(loose, pressed))).unwrap().colors;
        let light = colors([200, 0, 0, 0, 250, 0], [255, 255, 0, 0, 0, 0]);
        assert_eq!([light.held, light.held_letter, light.idle, light.letter], [Color(0xffff00), Color(0), Color(0x00fa00), Color(0x00fa00)]);
        // Black letters on grey keys, and held keys that are black.
        let dark = colors([120, 120, 120, 0, 0, 0], [0, 0, 0, 255, 255, 255]);
        assert_eq!([dark.held, dark.held_letter, dark.idle, dark.letter], [Color(0xffffff), Color(0), Color(0x787878), Color(0x787878)]);
        assert_eq!(colors([0; 6], [0; 6]), Colors::STANDARD);
        assert_eq!(colors([0; 6], [255; 6]), Colors { held: Color(0xffffff), mouse: Color(0xffffff), ..Colors::STANDARD });
    }

    #[test]
    fn other_files_are_refused() {
        assert!(parse("{}", None).unwrap_err().contains("no keyboard of NohBoard"));
        assert!(parse(r#"{"Elements": []}"#, None).unwrap_err().contains("no key"));
        assert!(parse(KEYBOARD, Some("{}")).unwrap_err().contains("style"));
    }

    /// Reads every keyboard in the folder `NVR_NOHBOARD`.
    #[test]
    fn real_keyboards_are_read() {
        let Some(folder) = std::env::var_os("NVR_NOHBOARD") else { return };
        let mut read = 0;
        for path in std::fs::read_dir(folder).unwrap().map(|file| file.unwrap().path()) {
            if path.extension().is_some_and(|extension| extension == "json") {
                let layout = match parse(&std::fs::read_to_string(&path).unwrap(), None) {
                    // One of them shows the speed of the mouse and no key.
                    Err(error) if error.contains("no key that") => continue,
                    layout => layout.unwrap_or_else(|error| panic!("{}: {error}", path.display())),
                };
                assert_eq!(Layout::parse(&layout.to_file()).unwrap(), layout, "{}", path.display());
                read += 1;
            }
        }
        assert!(read > 50, "only {read}");
    }
}
