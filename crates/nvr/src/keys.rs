//! Key combinations for the global hotkeys: the `ALT+F10` form of the config
//! file, and the forms that compositors want.

use std::fmt;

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
    pub fn new(mods: Mods, key: &str) -> Result<Self, String> {
        let named = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        let symbol = if named { xkb::keysym_from_name(key, xkb::KEYSYM_CASE_INSENSITIVE) } else { xkb::Keysym::NoSymbol };
        if symbol == xkb::Keysym::NoSymbol || symbol.is_modifier_key() {
            return Err(format!("{key:?} is not a key name"));
        }
        Ok(Self { mods, key: xkb::keysym_get_name(symbol) })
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
}
