//! Hotkeys on GNOME and Cinnamon, as custom shortcuts in the settings of the
//! desktop. They are the entries that the user sees under Settings > Keyboard.
//! The desktop runs the command itself, so no window has to be open for them.

use super::{Action, Backend, Outcome};
use crate::keys::{Combo, Mods};

/// Where a desktop keeps its shortcuts.
struct Desktop {
    name: &'static str,
    /// The schema and the key that list the custom shortcuts.
    list: [&'static str; 2],
    /// The schema of one custom shortcut, and the folder that holds them.
    item: &'static str,
    folder: &'static str,
    /// The list holds whole paths and not only names.
    paths: bool,
    /// A shortcut holds several key combinations and not one.
    several: bool,
    /// How the schemas start that bind keys for the desktop itself.
    own: &'static [&'static str],
}

const GNOME: Desktop = Desktop {
    name: "GNOME",
    list: ["org.gnome.settings-daemon.plugins.media-keys", "custom-keybindings"],
    item: "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding",
    folder: "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/",
    paths: true,
    several: false,
    own: &["org.gnome.desktop.wm.keybindings", "org.gnome.shell", "org.gnome.mutter", "org.gnome.settings-daemon.plugins.media-keys"],
};

const CINNAMON: Desktop = Desktop {
    name: "Cinnamon",
    list: ["org.cinnamon.desktop.keybindings", "custom-list"],
    item: "org.cinnamon.desktop.keybindings.custom-keybinding",
    folder: "/org/cinnamon/desktop/keybindings/custom-keybindings/",
    paths: false,
    several: true,
    own: &["org.cinnamon.desktop.keybindings", "org.cinnamon.muffin"],
};

/// Runs `gsettings` with these arguments and returns what it prints.
type Run = Box<dyn Fn(&[&str]) -> Result<String, String> + Send>;

pub struct GSettings {
    desktop: &'static Desktop,
    run: Run,
}

fn gsettings(args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("gsettings").args(args).output().map_err(|e| format!("cannot run gsettings: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

/// `text` as a string in the notation of `gsettings`.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\\', r"\\").replace('\'', r"\'"))
}

/// The strings in a value that `gsettings` printed, such as `['a', 'b']`.
fn strings(value: &str) -> Vec<String> {
    let (mut found, mut rest) = (Vec::new(), value.chars());
    while let Some(quote) = rest.find(|c| *c == '\'' || *c == '"') {
        let mut text = String::new();
        while let Some(c) = rest.next().filter(|c| *c != quote) {
            text.push(if c == '\\' { rest.next().unwrap_or(c) } else { c });
        }
        found.push(text);
    }
    found
}

/// `<Alt>F10`: the form of a key combination in these settings.
fn accelerator(combo: &Combo) -> String {
    let Mods { ctrl, alt, shift, logo } = combo.mods;
    let names = [(ctrl, "<Control>"), (alt, "<Alt>"), (shift, "<Shift>"), (logo, "<Super>")];
    let mods: String = names.iter().filter(|(held, _)| *held).map(|(_, name)| *name).collect();
    let key = combo.key();
    mods + &if key.len() == 1 { key.to_ascii_lowercase() } else { key }
}

/// True when `accelerator`, however it is spelled, is `combo`.
fn same_keys(accelerator: &str, combo: &Combo) -> bool {
    let (mut mods, mut rest) = (Mods::default(), accelerator);
    while let Some((name, after)) = rest.strip_prefix('<').and_then(|inside| inside.split_once('>')) {
        match name.to_ascii_lowercase().as_str() {
            "primary" | "control" | "ctrl" => mods.ctrl = true,
            "alt" | "mod1" => mods.alt = true,
            "shift" => mods.shift = true,
            "super" | "mod4" => mods.logo = true,
            _ => return false,
        }
        rest = after;
    }
    mods == combo.mods && rest.eq_ignore_ascii_case(&combo.key())
}

impl GSettings {
    /// `None` when the session is neither GNOME nor Cinnamon.
    pub fn connect() -> Option<Self> {
        let session = std::env::var("XDG_CURRENT_DESKTOP").ok()?;
        let desktop = session.split(':').find_map(|name| match name.to_ascii_uppercase().as_str() {
            "GNOME" => Some(&GNOME),
            "X-CINNAMON" | "CINNAMON" => Some(&CINNAMON),
            _ => None,
        })?;
        let backend = Self { desktop, run: Box::new(gsettings) };
        // A desktop that only borrows the name has no such list.
        backend.list().ok().map(|_| backend)
    }

    /// The custom shortcuts, as they are in the list.
    fn list(&self) -> Result<Vec<String>, String> {
        let [schema, key] = self.desktop.list;
        (self.run)(&["get", schema, key]).map(|value| strings(&value))
    }

    fn set_list(&self, list: &[String]) -> Result<(), String> {
        let [schema, key] = self.desktop.list;
        let list: Vec<String> = list.iter().map(|entry| quoted(entry)).collect();
        (self.run)(&["set", schema, key, &format!("[{}]", list.join(", "))]).map(drop)
    }

    /// The entry of `action` in the list.
    fn entry(&self, action: Action) -> String {
        let name = format!("renver-{}", action.subcommand());
        if self.desktop.paths { format!("{}{name}/", self.desktop.folder) } else { name }
    }

    /// The schema of an entry in the list, with its place.
    fn item(&self, entry: &str) -> String {
        match self.desktop.paths {
            true => format!("{}:{entry}", self.desktop.item),
            false => format!("{}:{}{entry}/", self.desktop.item, self.desktop.folder),
        }
    }

    /// True when the desktop or another custom shortcut has these keys.
    fn taken(&self, combo: &Combo, list: &[String]) -> Result<bool, String> {
        let settings = (self.run)(&["list-recursively"])?;
        // One setting per line: its schema, its key and its value.
        let own = settings.lines().filter(|line| self.desktop.own.iter().any(|schema| line.starts_with(schema)));
        if own.filter_map(|line| line.splitn(3, ' ').nth(2)).flat_map(strings).any(|keys| same_keys(&keys, combo)) {
            return Ok(true);
        }
        let ours = Action::ALL.map(|action| self.entry(action));
        let others = list.iter().filter(|entry| !ours.contains(entry));
        Ok(others.filter_map(|entry| (self.run)(&["get", &self.item(entry), "binding"]).ok()).flat_map(|value| strings(&value)).any(|keys| same_keys(&keys, combo)))
    }

    fn add(&self, action: Action, combo: &Combo, command: &str, mut list: Vec<String>) -> Result<(), String> {
        let entry = self.entry(action);
        let item = self.item(&entry);
        let keys = quoted(&accelerator(combo));
        let keys = if self.desktop.several { format!("[{keys}]") } else { keys };
        for (key, value) in [("name", quoted(action.description())), ("command", quoted(command)), ("binding", keys)] {
            (self.run)(&["set", &item, key, &value])?;
        }
        // Last, because Cinnamon reads the shortcuts when the list changes.
        list.retain(|other| *other != entry);
        list.push(entry);
        self.set_list(&list)
    }
}

impl Backend for GSettings {
    fn name(&self) -> &'static str {
        self.desktop.name
    }

    fn register(&mut self, action: Action, combo: &Combo, command: &str) -> Outcome {
        self.unregister(action);
        let added = self.list().and_then(|list| match self.taken(combo, &list)? {
            true => Ok(Outcome::Taken),
            false => self.add(action, combo, command, list).map(|()| Outcome::Registered),
        });
        added.unwrap_or_else(Outcome::Failed)
    }

    fn unregister(&mut self, action: Action) {
        let entry = self.entry(action);
        let Ok(mut list) = self.list() else { return };
        if list.contains(&entry) {
            list.retain(|other| *other != entry);
            let _ = self.set_list(&list);
            let _ = (self.run)(&["reset-recursively", &self.item(&entry)]);
        }
    }

    /// The settings stay until they are changed, so nothing is ever dropped.
    fn watch(&mut self, _: Box<dyn Fn() + Send>) {}
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use super::*;

    /// A stand-in for `gsettings`: values by schema and key.
    #[derive(Clone, Default)]
    struct Stand(Arc<Mutex<BTreeMap<(String, String), String>>>);

    impl Stand {
        fn new(desktop: &'static Desktop, list: &str) -> (Self, GSettings) {
            let stand = Self::default();
            stand.set(desktop.list[0], desktop.list[1], list);
            let answers = stand.clone();
            (stand, GSettings { desktop, run: Box::new(move |args| answers.answer(args)) })
        }

        fn set(&self, schema: &str, key: &str, value: &str) {
            self.0.lock().unwrap().insert((schema.to_string(), key.to_string()), value.to_string());
        }

        fn get(&self, schema: &str, key: &str) -> Option<String> {
            self.0.lock().unwrap().get(&(schema.to_string(), key.to_string())).cloned()
        }

        fn answer(&self, args: &[&str]) -> Result<String, String> {
            match args {
                ["get", schema, key] => self.get(schema, key).ok_or_else(|| "No such key".to_string()),
                ["set", schema, key, value] => {
                    self.set(schema, key, value);
                    Ok(String::new())
                }
                ["reset-recursively", schema] => {
                    self.0.lock().unwrap().retain(|(other, _), _| other != schema);
                    Ok(String::new())
                }
                // Like the real one, it leaves out what has a place of its own.
                ["list-recursively"] => Ok(self.0.lock().unwrap().iter().filter(|((schema, _), _)| !schema.contains(':')).map(|((schema, key), value)| format!("{schema} {key} {value}\n")).collect()),
                _ => panic!("gsettings {args:?}"),
            }
        }
    }

    fn combo(keys: &str) -> Combo {
        Combo::parse(keys).unwrap().unwrap()
    }

    const SAVE: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/renver-save/";

    #[test]
    fn a_gnome_shortcut_joins_those_of_the_user_and_leaves_them() {
        let (stand, mut gnome) = Stand::new(&GNOME, "['/mine/custom0/']");
        assert_eq!(gnome.register(Action::Save, &combo("CTRL+F10"), "/usr/bin/nvr save"), Outcome::Registered);
        let item = format!("{}:{SAVE}", GNOME.item);
        assert_eq!(stand.get(&item, "binding").unwrap(), "'<Control>F10'");
        assert_eq!(stand.get(&item, "command").unwrap(), "'/usr/bin/nvr save'");
        assert_eq!(stand.get(GNOME.list[0], GNOME.list[1]).unwrap(), format!("['/mine/custom0/', '{SAVE}']"));
        // A second start of the daemon does not add it twice.
        assert_eq!(gnome.register(Action::Save, &combo("ALT+Z"), "/usr/bin/nvr save"), Outcome::Registered);
        assert_eq!(stand.get(&item, "binding").unwrap(), "'<Alt>z'");
        gnome.unregister(Action::Save);
        assert_eq!(stand.get(GNOME.list[0], GNOME.list[1]).unwrap(), "['/mine/custom0/']");
        assert_eq!(stand.get(&item, "binding"), None);
    }

    #[test]
    fn a_cinnamon_shortcut_is_listed_by_name_with_a_list_of_keys() {
        let (stand, mut cinnamon) = Stand::new(&CINNAMON, "@as []");
        assert_eq!(cinnamon.register(Action::Overlay, &combo("ALT+Z"), "nvr overlay"), Outcome::Registered);
        assert_eq!(stand.get(CINNAMON.list[0], CINNAMON.list[1]).unwrap(), "['renver-overlay']");
        assert_eq!(stand.get(&format!("{}:{}renver-overlay/", CINNAMON.item, CINNAMON.folder), "binding").unwrap(), "['<Alt>z']");
        cinnamon.unregister(Action::Overlay);
        assert_eq!(stand.get(CINNAMON.list[0], CINNAMON.list[1]).unwrap(), "[]");
    }

    #[test]
    fn keys_of_the_desktop_or_the_user_are_left_alone() {
        let (stand, mut gnome) = Stand::new(&GNOME, "['/mine/custom0/']");
        stand.set("org.gnome.desktop.wm.keybindings", "toggle-maximized", "['<Super>x', '<Alt>F10']");
        stand.set("org.gnome.Some.Editor", "find", "'<Primary>f'");
        stand.set(&format!("{}:/mine/custom0/", GNOME.item), "binding", "'<Primary><Shift>s'");
        assert_eq!(gnome.register(Action::Save, &combo("ALT+F10"), "nvr save"), Outcome::Taken);
        assert_eq!(gnome.register(Action::Save, &combo("CTRL+SHIFT+S"), "nvr save"), Outcome::Taken);
        assert_eq!(stand.get(GNOME.list[0], GNOME.list[1]).unwrap(), "['/mine/custom0/']");
        // A program's own shortcut works only inside that program.
        assert_eq!(gnome.register(Action::Save, &combo("CTRL+F"), "nvr save"), Outcome::Registered);
    }

    #[test]
    fn a_refusal_names_its_reason() {
        let mut gnome = GSettings { desktop: &GNOME, run: Box::new(|_| Err("no".to_string())) };
        assert_eq!(gnome.register(Action::Save, &combo("CTRL+F10"), "nvr save"), Outcome::Failed("no".to_string()));
    }

    #[test]
    fn text_survives_the_notation() {
        for text in ["it's", r"C:\x", "plain", r#"say "hi""#] {
            assert_eq!(strings(&quoted(text)), [text]);
        }
        assert_eq!(strings("@as []"), [""; 0]);
    }
}
