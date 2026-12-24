//! Key combinations for the global hotkeys: the `ALT+F10` form of the config
//! file, and the forms that compositors want.

use std::fmt;

#[cfg(not(windows))]
use xkbcommon::xkb;

/// The modifier keys of a combination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub logo: bool,
}

impl Mods {
    /// Config-file names of the held modifiers, in the order they are written.
    fn names(self) -> impl Iterator<Item = &'static str> {
        [(self.ctrl, "CTRL"), (self.alt, "ALT"), (self.shift, "SHIFT"), (self.logo, "SUPER")].into_iter().filter(|(held, _)| *held).map(|(_, name)| name)
    }

    /// The bit mask Hyprland reports for these modifiers.
    pub fn hyprland_mask(self) -> u32 {
        self.shift as u32 | (self.ctrl as u32) << 2 | (self.alt as u32) << 3 | (self.logo as u32) << 6
    }
}

/// The keys Windows can register as a hotkey: the XKB name the config file
/// uses, and the virtual-key code. Punctuation is where a US layout has it.
#[cfg(windows)]
#[rustfmt::skip]
const KEYS: [(&str, u32); 96] = [
    ("a", 0x41), ("b", 0x42), ("c", 0x43), ("d", 0x44), ("e", 0x45), ("f", 0x46), ("g", 0x47), ("h", 0x48),
    ("i", 0x49), ("j", 0x4a), ("k", 0x4b), ("l", 0x4c), ("m", 0x4d), ("n", 0x4e), ("o", 0x4f), ("p", 0x50),
    ("q", 0x51), ("r", 0x52), ("s", 0x53), ("t", 0x54), ("u", 0x55), ("v", 0x56), ("w", 0x57), ("x", 0x58),
    ("y", 0x59), ("z", 0x5a),
    ("0", 0x30), ("1", 0x31), ("2", 0x32), ("3", 0x33), ("4", 0x34), ("5", 0x35), ("6", 0x36), ("7", 0x37), ("8", 0x38), ("9", 0x39),
    ("F1", 0x70), ("F2", 0x71), ("F3", 0x72), ("F4", 0x73), ("F5", 0x74), ("F6", 0x75), ("F7", 0x76), ("F8", 0x77),
    ("F9", 0x78), ("F10", 0x79), ("F11", 0x7a), ("F12", 0x7b), ("F13", 0x7c), ("F14", 0x7d), ("F15", 0x7e), ("F16", 0x7f),
    ("F17", 0x80), ("F18", 0x81), ("F19", 0x82), ("F20", 0x83), ("F21", 0x84), ("F22", 0x85), ("F23", 0x86), ("F24", 0x87),
    ("space", 0x20), ("Return", 0x0d), ("Tab", 0x09), ("Escape", 0x1b), ("BackSpace", 0x08),
    ("Insert", 0x2d), ("Delete", 0x2e), ("Home", 0x24), ("End", 0x23), ("Prior", 0x21), ("Next", 0x22),
    ("Left", 0x25), ("Up", 0x26), ("Right", 0x27), ("Down", 0x28),
    ("Print", 0x2c), ("Pause", 0x13), ("Scroll_Lock", 0x91),
    ("minus", 0xbd), ("equal", 0xbb), ("bracketleft", 0xdb), ("bracketright", 0xdd), ("backslash", 0xdc), ("semicolon", 0xba),
    ("apostrophe", 0xde), ("grave", 0xc0), ("comma", 0xbc), ("period", 0xbe), ("slash", 0xbf),
    ("XF86AudioPlay", 0xb3), ("XF86AudioStop", 0xb2), ("XF86AudioPrev", 0xb1), ("XF86AudioNext", 0xb0),
    ("XF86AudioMute", 0xad), ("XF86AudioLowerVolume", 0xae), ("XF86AudioRaiseVolume", 0xaf),
];

/// A key with its modifiers, for example ALT+F10.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Combo {
    pub mods: Mods,
    /// XKB name of the key as it is without modifiers: `F10`, `z`, `space`.
    key: String,
}

impl Combo {
    /// Builds a combination from an XKB key name in any letter case. Fails
    /// when XKB has no key of that name.
    #[cfg(not(windows))]
    pub fn new(mods: Mods, key: &str) -> Result<Self, String> {
        let named = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        let symbol = if named { xkb::keysym_from_name(key, xkb::KEYSYM_CASE_INSENSITIVE) } else { xkb::Keysym::NoSymbol };
        if symbol == xkb::Keysym::NoSymbol || symbol.is_modifier_key() {
            return Err(format!("{key:?} is not a key name"));
        }
        Ok(Self { mods, key: xkb::keysym_get_name(symbol) })
    }

    /// Builds a combination from an XKB key name in any letter case. Fails
    /// for a name that `KEYS` does not hold.
    #[cfg(windows)]
    pub fn new(mods: Mods, key: &str) -> Result<Self, String> {
        let (name, _) = KEYS.iter().find(|(name, _)| name.eq_ignore_ascii_case(key)).ok_or_else(|| format!("{key:?} is not a key name"))?;
        Ok(Self { mods, key: name.to_string() })
    }

    /// The code `RegisterHotKey` takes for the key.
    #[cfg(windows)]
    pub fn virtual_key(&self) -> u32 {
        KEYS.iter().find(|(name, _)| *name == self.key).expect("`new` only takes names from the table").1
    }

    /// The name in `KEYS` of a virtual-key code.
    #[cfg(windows)]
    pub fn name_of(code: u32) -> Option<&'static str> {
        KEYS.iter().find(|(_, known)| *known == code).map(|(name, _)| *name)
    }

    /// Reads the config-file form: modifiers and one key joined by `+`, in
    /// any letter case. An empty string means no hotkey.
    pub fn parse(text: &str) -> Result<Option<Self>, String> {
        if text.trim().is_empty() {
            return Ok(None);
        }
        let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let key = parts.pop().unwrap_or_default();
        let mut mods = Mods::default();
        for part in parts {
            match part.to_ascii_uppercase().as_str() {
                "CTRL" | "CONTROL" => mods.ctrl = true,
                "ALT" => mods.alt = true,
                "SHIFT" => mods.shift = true,
                "SUPER" | "WIN" | "META" => mods.logo = true,
                _ => return Err(format!("{part:?} is not a modifier (CTRL, ALT, SHIFT or SUPER)")),
            }
        }
        Self::new(mods, key).map(Some)
    }

    /// The key as shown to the user: single letters in upper case.
    pub fn key(&self) -> String {
        if self.key.len() == 1 { self.key.to_ascii_uppercase() } else { self.key.clone() }
    }

    /// True for a key that people type or edit with (letters, digits, Enter,
    /// Tab, the arrows) held with no CTRL, ALT or SUPER: as a global hotkey it
    /// would take that key away from every other program. Function keys,
    /// Print, Pause, Scroll Lock and the media keys are free to use alone.
    #[cfg(not(windows))]
    pub fn blocks_typing(&self) -> bool {
        const F1: u32 = 0xffbe;
        const F35: u32 = 0xffe0;
        const PRINT: u32 = 0xff61;
        const PAUSE: u32 = 0xff13;
        const SCROLL_LOCK: u32 = 0xff14;
        const MEDIA_KEYS: std::ops::RangeInclusive<u32> = 0x1008_0000..=0x1008_ffff;
        let symbol = xkb::keysym_from_name(&self.key, xkb::KEYSYM_NO_FLAGS).raw();
        let free_alone = (F1..=F35).contains(&symbol) || [PRINT, PAUSE, SCROLL_LOCK].contains(&symbol) || MEDIA_KEYS.contains(&symbol);
        !(self.mods.ctrl || self.mods.alt || self.mods.logo) && !free_alone
    }

    /// The same rule as on Linux, told by virtual-key code.
    #[cfg(windows)]
    pub fn blocks_typing(&self) -> bool {
        const F1_TO_F24: std::ops::RangeInclusive<u32> = 0x70..=0x87;
        const MEDIA_KEYS: std::ops::RangeInclusive<u32> = 0xad..=0xb3;
        const PRINT: u32 = 0x2c;
        const PAUSE: u32 = 0x13;
        const SCROLL_LOCK: u32 = 0x91;
        let code = self.virtual_key();
        let free_alone = F1_TO_F24.contains(&code) || [PRINT, PAUSE, SCROLL_LOCK].contains(&code) || MEDIA_KEYS.contains(&code);
        !(self.mods.ctrl || self.mods.alt || self.mods.logo) && !free_alone
    }

    /// `ALT + F10`: how the panel shows it, and the form of Hyprland's Lua
    /// `hl.bind`.
    pub fn spaced(&self) -> String {
        self.joined(" + ")
    }

    /// `ALT, F10`: the two leading fields of a `bind =` line in hyprland.conf.
    pub fn hyprland_fields(&self) -> String {
        format!("{}, {}", self.mods.names().collect::<Vec<_>>().join(" "), self.key())
    }

    /// `Mod1+F10`: the form of Sway's `bindsym`.
    pub fn sway(&self) -> String {
        let names = [(self.mods.ctrl, "Ctrl"), (self.mods.alt, "Mod1"), (self.mods.shift, "Shift"), (self.mods.logo, "Mod4")];
        let mut parts: Vec<&str> = names.iter().filter(|(held, _)| *held).map(|(_, name)| *name).collect();
        parts.push(&self.key);
        parts.join("+")
    }

    /// True when Hyprland reports a bind with this modifier mask and key name.
    pub fn matches_hyprland(&self, modmask: u32, key: &str) -> bool {
        // Lock and other modifiers outside the four are not part of a combination.
        const FOUR: u32 = 1 | 1 << 2 | 1 << 3 | 1 << 6;
        modmask & FOUR == self.mods.hyprland_mask() && key.eq_ignore_ascii_case(&self.key)
    }

    fn joined(&self, separator: &str) -> String {
        let key = self.key();
        let mut parts: Vec<&str> = self.mods.names().collect();
        parts.push(&key);
        parts.join(separator)
    }
}

/// The config-file form, `ALT+F10`.
impl fmt::Display for Combo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.joined("+"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combo(text: &str) -> Combo {
        Combo::parse(text).unwrap().unwrap()
    }

    #[test]
    fn parses_modifiers_and_a_key_in_any_case_and_spacing() {
        let parsed = combo("alt + f10");
        assert_eq!(parsed.mods, Mods { alt: true, ..Mods::default() });
        assert_eq!(parsed.key, "F10");
        assert_eq!(combo("Control+Shift+Super+Z"), combo("SUPER+SHIFT+CTRL+z"));
        assert_eq!(combo("Print").mods, Mods::default());
    }

    #[test]
    fn an_empty_string_means_no_hotkey() {
        assert_eq!(Combo::parse("").unwrap(), None);
        assert_eq!(Combo::parse("  ").unwrap(), None);
    }

    #[test]
    fn rejects_unknown_modifiers_and_keys_and_a_missing_key() {
        assert!(Combo::parse("HYPER+F10").is_err());
        assert!(Combo::parse("ALT+F100").is_err());
        assert!(Combo::parse("ALT+").is_err());
        assert!(Combo::parse("ALT+CTRL").is_err());
        assert!(Combo::parse("ALT+Shift_L").is_err());
        assert!(Combo::parse("+").is_err());
    }

    #[test]
    fn formats_in_one_fixed_order_and_parses_its_own_output() {
        for (text, shown) in [("shift+alt+f10", "ALT+SHIFT+F10"), ("super+ctrl+z", "CTRL+SUPER+Z"), ("alt+space", "ALT+space"), ("F9", "F9")] {
            let parsed = combo(text);
            assert_eq!(parsed.to_string(), shown);
            assert_eq!(combo(&parsed.to_string()), parsed);
        }
    }

    #[test]
    fn writes_the_forms_compositors_use() {
        let save = combo("ALT+F10");
        assert_eq!(save.spaced(), "ALT + F10");
        assert_eq!(save.hyprland_fields(), "ALT, F10");
        assert_eq!(save.sway(), "Mod1+F10");
        let overlay = combo("ctrl+shift+super+z");
        assert_eq!(overlay.spaced(), "CTRL + SHIFT + SUPER + Z");
        assert_eq!(overlay.hyprland_fields(), "CTRL SHIFT SUPER, Z");
        assert_eq!(overlay.sway(), "Ctrl+Shift+Mod4+z");
    }

    #[test]
    fn matches_hyprland_binds_whatever_their_letter_case() {
        let save = combo("ALT+F10");
        assert!(save.matches_hyprland(8, "f10"));
        assert!(save.matches_hyprland(8, "F10"));
        assert!(!save.matches_hyprland(8 | 64, "F10"));
        assert!(!save.matches_hyprland(8, "F11"));
        // Caps Lock (2) and Num Lock (16) are not part of a combination.
        assert!(save.matches_hyprland(8 | 2 | 16, "F10"));
        assert_eq!(combo("CTRL+ALT+SHIFT+SUPER+F19").mods.hyprland_mask(), 77);
    }

    #[test]
    fn a_bare_typing_or_editing_key_blocks_typing() {
        for bare in ["z", "SHIFT+1", "space", "Return", "SHIFT+Return", "Tab", "Left", "BackSpace", "Delete", "Escape", "Home"] {
            assert!(combo(bare).blocks_typing(), "{bare}");
        }
        for free in ["ALT+Z", "CTRL+Return", "SUPER+Left", "F9", "SHIFT+F9", "F24", "Print", "Pause", "Scroll_Lock", "XF86AudioPlay"] {
            assert!(!combo(free).blocks_typing(), "{free}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_knows_the_keys_a_hotkey_can_use() {
        for (text, code) in [("ALT+F10", 0x79), ("z", 0x5a), ("CTRL+1", 0x31), ("ALT+space", 0x20), ("Print", 0x2c), ("Pause", 0x13), ("Insert", 0x2d), ("F24", 0x87), ("XF86AudioPlay", 0xb3)] {
            assert_eq!(combo(text).virtual_key(), code, "{text}");
        }
    }
}
