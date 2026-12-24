//! Hotkeys on KDE Plasma, through KGlobalAccel: the service that keeps the
//! shortcuts which the user sees under System Settings > Shortcuts. A shortcut
//! that runs a command belongs to a desktop file, so each hotkey has its own.

use std::fs;
use std::path::PathBuf;
use std::thread::sleep;
use std::time::Duration;

use serde_json::Value;

use super::{Action, Backend, Outcome};
use crate::keys::{Combo, Mods};

/// Calls a method of KGlobalAccel with the signature and the values that
/// `busctl` takes, and returns what the method returned.
type Call = Box<dyn Fn(&str, &[&str]) -> Result<Value, String> + Send>;

pub struct Kde {
    /// Where the desktop files of the user are.
    applications: PathBuf,
    call: Call,
}

/// The flags of `setShortcutKeys`: the program is there, and the keys replace
/// those that the service remembers.
const SET: &str = "6";

/// How often and how far apart KDE is asked to take a key.
const TRIES: u32 = 25;
const PAUSE: Duration = Duration::from_millis(100);

fn busctl(method: &str, args: &[&str]) -> Result<Value, String> {
    let output = std::process::Command::new("busctl")
        .args(["--user", "--json=short", "call", "org.kde.kglobalaccel", "/kglobalaccel", "org.kde.KGlobalAccel", method])
        .args(args)
        .output()
        .map_err(|e| format!("cannot run busctl: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    // A method without a result prints nothing.
    let text = String::from_utf8_lossy(&output.stdout);
    if text.trim().is_empty() { Ok(Value::Null) } else { serde_json::from_str(&text).map_err(|e| e.to_string()) }
}

/// Qt's numbers of the keys that are not a character.
const KEYS: [(&str, u32); 26] = [
    ("Escape", 0x0100_0000),
    ("Tab", 0x0100_0001),
    ("BackSpace", 0x0100_0003),
    ("Return", 0x0100_0004),
    ("KP_Enter", 0x0100_0005),
    ("Insert", 0x0100_0006),
    ("Delete", 0x0100_0007),
    ("Pause", 0x0100_0008),
    ("Print", 0x0100_0009),
    ("Home", 0x0100_0010),
    ("End", 0x0100_0011),
    ("Left", 0x0100_0012),
    ("Up", 0x0100_0013),
    ("Right", 0x0100_0014),
    ("Down", 0x0100_0015),
    ("Prior", 0x0100_0016),
    ("Next", 0x0100_0017),
    ("Scroll_Lock", 0x0100_0026),
    ("Menu", 0x0100_0055),
    ("XF86AudioLowerVolume", 0x0100_0070),
    ("XF86AudioMute", 0x0100_0071),
    ("XF86AudioRaiseVolume", 0x0100_0072),
    ("XF86AudioPlay", 0x0100_0080),
    ("XF86AudioStop", 0x0100_0081),
    ("XF86AudioPrev", 0x0100_0082),
    ("XF86AudioNext", 0x0100_0083),
];

/// `combo` as Qt writes a key with its modifiers in one number.
fn qt_key(combo: &Combo) -> Option<u32> {
    let Mods { ctrl, alt, shift, logo } = combo.mods;
    let mods = [(shift, 0x0200_0000), (ctrl, 0x0400_0000), (alt, 0x0800_0000), (logo, 0x1000_0000)];
    let mods: u32 = mods.iter().filter(|(held, _)| *held).map(|(_, number)| number).sum();
    let name = combo.key();
    let function = || name.strip_prefix('F')?.parse::<u32>().ok().filter(|n| (1..=35).contains(n)).map(|n| 0x0100_002f + n);
    let special = || KEYS.iter().find(|(key, _)| *key == name).map(|(_, number)| *number);
    // A character has its own number, letters that of the upper case.
    let character = || {
        let symbol = xkbcommon::xkb::keysym_from_name(&name, xkbcommon::xkb::KEYSYM_NO_FLAGS);
        let character = char::from_u32(xkbcommon::xkb::keysym_to_utf32(symbol)).filter(|c| *c >= ' ' && *c != '\u{7f}')?;
        character.to_uppercase().next().map(u32::from)
    };
    function().or_else(special).or_else(character).map(|key| mods | key)
}

/// The desktop file that runs `command` for `action`.
fn desktop_file(action: Action, command: &str) -> String {
    // `%` starts a placeholder in a command, and `\` an escape in any value.
    let command = command.replace('\\', r"\\").replace('%', "%%");
    format!(
        "[Desktop Entry]\nType=Application\nName={}\nExec={command}\nNoDisplay=true\nStartupNotify=false\nX-KDE-GlobalAccel-CommandShortcut=true\n",
        action.description()
    )
}

impl Kde {
    pub fn connect() -> Option<Self> {
        let session = std::env::var("XDG_CURRENT_DESKTOP").ok()?;
        if !session.split(':').any(|name| name.eq_ignore_ascii_case("KDE")) {
            return None;
        }
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|path| path.is_absolute());
        let data = data.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))?;
        Some(Self { applications: data.join("applications"), call: Box::new(busctl) })
    }

    /// The name of the desktop file, by which the service knows the shortcut.
    fn file(action: Action) -> String {
        format!("renver-{}.desktop", action.subcommand())
    }

    fn add(&self, action: Action, combo: &Combo, command: &str) -> Result<Outcome, String> {
        // With SHIFT, KDE looks for the character that the two make on the
        // user's layout, such as `!`, and never sees the key itself.
        let character = combo.key().chars().next().filter(|_| qt_key(combo).is_some_and(|key| key & 0x0100_0000 == 0));
        if combo.mods.shift && character.is_some_and(|c| !c.is_ascii_uppercase()) {
            return Err(format!("no SHIFT together with {}", combo.key()));
        }
        let number = qt_key(combo).ok_or_else(|| format!("KDE has no key {}", combo.key()))?;
        let key = number.to_string();
        // A key is always written as four numbers, for keys pressed in a row.
        if (self.call)("globalShortcutAvailable", &["(ai)s", "4", &key, "0", "0", "0", ""])?.pointer("/data/0") == Some(&Value::Bool(false)) {
            return Ok(Outcome::Taken);
        }
        let file = Self::file(action);
        let written = fs::create_dir_all(&self.applications).and_then(|()| fs::write(self.applications.join(&file), desktop_file(action, command)));
        written.map_err(|e| format!("cannot write {file}: {e}"))?;
        let names = ["4", &file, "_launch", action.description(), action.description()];
        // KDE looks for new desktop files only every 1.5 seconds, and gives no
        // keys to one that it does not know yet.
        for _ in 0..TRIES {
            (self.call)("doRegister", &[&["as"], &names[..]].concat())?;
            let set = (self.call)("setShortcutKeys", &[&["asa(ai)u"], &names[..], &["1", "4", &key, "0", "0", "0", SET]].concat())?;
            if set.pointer("/data/0/0/0/0").and_then(Value::as_u64) == Some(number.into()) {
                return Ok(Outcome::Registered);
            }
            sleep(PAUSE);
        }
        Err("it did not take the key".to_string())
    }
}

impl Backend for Kde {
    fn name(&self) -> &'static str {
        "KDE"
    }

    fn register(&mut self, action: Action, combo: &Combo, command: &str) -> Outcome {
        self.unregister(action);
        let outcome = self.add(action, combo, command).unwrap_or_else(Outcome::Failed);
        if outcome != Outcome::Registered {
            self.unregister(action);
        }
        outcome
    }

    fn unregister(&mut self, action: Action) {
        let file = Self::file(action);
        let _ = (self.call)("unregister", &["ss", &file, "_launch"]);
        let _ = fs::remove_file(self.applications.join(file));
    }

    /// The service keeps the shortcuts in a file, so nothing is ever dropped.
    fn watch(&mut self, _: Box<dyn Fn() + Send>) {}
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use super::*;

    /// A stand-in for KGlobalAccel, which has one key taken and learns of a
    /// desktop file at the second try.
    fn kde(name: &str, taken: &'static str) -> (Kde, Arc<Mutex<Vec<String>>>) {
        let applications = std::env::temp_dir().join(format!("renver-kde-{name}-{}", std::process::id()));
        let log = Arc::new(Mutex::new(Vec::new()));
        let calls = log.clone();
        let call = move |method: &str, args: &[&str]| {
            let mut calls = calls.lock().unwrap();
            calls.push(format!("{method} {}", args.join(" ")));
            let tries = calls.iter().filter(|call| call.starts_with("setShortcutKeys")).count();
            Ok(match method {
                "globalShortcutAvailable" => json!({"type": "b", "data": [args[2] != taken]}),
                "setShortcutKeys" if tries < 2 => json!({"type": "a(ai)", "data": [[]]}),
                "setShortcutKeys" => json!({"type": "a(ai)", "data": [[[[args[8].parse::<u32>().unwrap(), 0, 0, 0]]]]}),
                _ => Value::Null,
            })
        };
        (Kde { applications, call: Box::new(call) }, log)
    }

    fn combo(keys: &str) -> Combo {
        Combo::parse(keys).unwrap().unwrap()
    }

    #[test]
    fn keys_have_the_numbers_of_qt() {
        for (keys, number) in [
            ("ALT+F10", 150_995_001),
            ("ALT+Z", 134_217_818),
            ("CTRL+SHIFT+F1", 0x0700_0030),
            ("SUPER+Print", 0x1100_0009),
            ("CTRL+minus", 0x0400_002d),
            ("CTRL+space", 0x0400_0020),
            ("Pause", 0x0100_0008),
        ] {
            assert_eq!(qt_key(&combo(keys)), Some(number), "{keys}");
        }
    }

    #[test]
    fn a_hotkey_is_a_desktop_file_that_goes_with_it() {
        let (mut kde, log) = kde("own", "");
        let file = kde.applications.join("renver-save.desktop");
        assert_eq!(kde.register(Action::Save, &combo("ALT+F10"), "'/a b/100%/nvr' save"), Outcome::Registered);
        assert!(fs::read_to_string(&file).unwrap().contains("\nExec='/a b/100%%/nvr' save\n"));
        assert_eq!(log.lock().unwrap().iter().filter(|call| call.starts_with("setShortcutKeys")).count(), 2);
        kde.unregister(Action::Save);
        assert!(!file.exists());
        assert_eq!(log.lock().unwrap().last().unwrap(), "unregister ss renver-save.desktop _launch");
        fs::remove_dir(&kde.applications).unwrap();
    }

    #[test]
    fn a_key_of_the_user_is_left_alone() {
        let (mut kde, log) = kde("taken", "134217818");
        assert_eq!(kde.register(Action::Overlay, &combo("ALT+Z"), "nvr overlay"), Outcome::Taken);
        assert!(!log.lock().unwrap().iter().any(|call| call.starts_with("doRegister")));
        assert!(!kde.applications.exists());
    }
}
