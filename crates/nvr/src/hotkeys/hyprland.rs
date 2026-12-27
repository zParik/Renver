//! Hotkeys on Hyprland, through its control socket.
//!
//! A bind made here carries a description that starts with "Renver". That is
//! how it is told from the user's binds, which are never changed. Hyprland
//! drops binds made at run time when it reloads its config, so they are made
//! again after each reload.

use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use serde::Deserialize;

use super::{Action, Backend, Outcome};
use crate::ipc;
use crate::keys::{Combo, Mods};

/// Sends one request to Hyprland and returns its reply.
type Request = Box<dyn FnMut(&str) -> Result<String, String> + Send>;

/// How long after a reload the binds are made again. Hyprland announces the
/// reload once the new config has run; the pause covers binds that the
/// user's config adds from a deferred callback.
const SETTLE: Duration = Duration::from_millis(300);

pub struct Hyprland {
    request: Request,
    /// The socket where Hyprland announces events.
    events: Option<PathBuf>,
    /// True when the config is written in Lua (`hl.bind`), false for
    /// hyprland.conf keywords. Hyprland takes only the form of its config.
    lua: bool,
}

/// One entry of Hyprland's bind list.
#[derive(Deserialize)]
struct Bind {
    modmask: u32,
    #[serde(default)]
    submap: String,
    key: String,
    #[serde(default)]
    description: String,
}

impl Bind {
    fn combo(&self) -> Option<Combo> {
        let held = |bit: u32| self.modmask & 1 << bit != 0;
        Combo::new(Mods { shift: held(0), ctrl: held(2), alt: held(3), logo: held(6) }, &self.key).ok()
    }
}

/// `text` as a Lua string literal.
fn lua_string(text: &str) -> String {
    let mut literal = String::from("\"");
    for character in text.chars() {
        match character {
            '\\' => literal.push_str("\\\\"),
            '"' => literal.push_str("\\\""),
            '\n' => literal.push_str("\\n"),
            other => literal.push(other),
        }
    }
    literal + "\""
}

impl Hyprland {
    /// The Hyprland this process runs under, if there is one and it answers.
    pub fn connect() -> Option<Self> {
        let folder = ipc::hyprland_dir()?;
        let socket = folder.join(".socket.sock");
        let mut request: Request = Box::new(move |text| ipc::exchange(&socket, text).map_err(|e| e.to_string()));
        // A Hyprland from before Lua configs does not know this request and
        // says so, which reads as "not Lua".
        let status = request("/status").ok()?;
        Some(Self { request, events: Some(folder.join(".socket2.sock")), lua: status.contains("configProvider: lua") })
    }

    fn binds(&mut self) -> Result<Vec<Bind>, String> {
        let reply = (self.request)("j/binds")?;
        serde_json::from_str(&reply).map_err(|e| format!("its bind list is unreadable: {e}"))
    }

    /// Sends a request that answers `ok`.
    fn send(&mut self, request: &str) -> Result<(), String> {
        let reply = (self.request)(request)?;
        if reply.trim() == "ok" { Ok(()) } else { Err(reply.trim().to_string()) }
    }

    /// Removes the binds that carry the description of `action`.
    fn remove(&mut self, action: Action) {
        if self.lua {
            let slot = slot(action);
            let _ = self.send(&format!("/eval if renver_binds and {slot} then pcall(function() {slot}:remove() end); {slot} = nil end"));
        }
        // What is left has no handle: a keyword bind, or one from a Lua state
        // that is gone. Such a bind is removed by its keys, which would take
        // a bind of the user's on the same keys with it, so that one stays.
        let Ok(binds) = self.binds() else { return };
        for ours in binds.iter().filter(|bind| bind.description == action.description()) {
            let Some(combo) = ours.combo() else { continue };
            let shared = binds.iter().any(|bind| bind.description != ours.description && bind.submap == ours.submap && combo.matches_hyprland(bind.modmask, &bind.key));
            if !shared {
                let _ = match self.lua {
                    true => self.send(&format!("/eval hl.unbind({})", lua_string(&combo.spaced()))),
                    false => self.send(&format!("/keyword unbind {}", combo.hyprland_fields())),
                };
            }
        }
    }
}

/// Where the handle of the bind for `action` is kept in the Lua config.
fn slot(action: Action) -> String {
    // A name in Lua holds no `-`.
    format!("renver_binds.{}", action.subcommand().replace('-', "_"))
}

impl Backend for Hyprland {
    fn name(&self) -> &'static str {
        "Hyprland"
    }

    fn register(&mut self, action: Action, combo: &Combo, command: &str) -> Outcome {
        self.remove(action);
        let binds = match self.binds() {
            Ok(binds) => binds,
            Err(error) => return Outcome::Failed(error),
        };
        // Binds inside a submap only work while the user is in it.
        if binds.iter().any(|bind| bind.submap.is_empty() && combo.matches_hyprland(bind.modmask, &bind.key)) {
            return Outcome::Taken;
        }
        let description = action.description();
        let added = if self.lua {
            let slot = slot(action);
            let (keys, command, description) = (lua_string(&combo.spaced()), lua_string(command), lua_string(description));
            self.send(&format!("/eval renver_binds = renver_binds or {{}}; {slot} = hl.bind({keys}, hl.dsp.exec_cmd({command}), {{ description = {description} }})"))
        } else {
            self.send(&format!("/keyword bindd {}, {description}, exec, {command}", combo.hyprland_fields()))
        };
        if let Err(error) = added {
            return Outcome::Failed(error);
        }
        match self.binds() {
            Ok(binds) if binds.iter().any(|bind| bind.description == description && combo.matches_hyprland(bind.modmask, &bind.key)) => Outcome::Registered,
            Ok(_) => Outcome::Failed("the bind is missing from its bind list".to_string()),
            Err(error) => Outcome::Failed(error),
        }
    }

    fn unregister(&mut self, action: Action) {
        self.remove(action);
    }

    fn watch(&mut self, dropped: Box<dyn Fn() + Send>) {
        let Some(path) = self.events.clone() else { return };
        std::thread::spawn(move || {
            let Ok(stream) = UnixStream::connect(&path) else { return };
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                if line.starts_with("configreloaded>>") {
                    std::thread::sleep(SETTLE);
                    dropped();
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    /// A bind inside the stand-in Hyprland.
    #[derive(Debug, Clone, PartialEq)]
    struct Held {
        keys: String,
        description: String,
        /// Name of the Lua variable that holds the bind, when one does.
        handle: Option<String>,
    }

    /// A stand-in for Hyprland: a bind list that answers the requests the
    /// backend sends, in the syntax the real one accepts.
    #[derive(Clone, Default)]
    struct Stand {
        binds: Arc<Mutex<Vec<Held>>>,
        sent: Arc<Mutex<Vec<String>>>,
        lua: bool,
    }

    fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
        let rest = &text[text.find(start)? + start.len()..];
        Some(&rest[..rest.find(end)?])
    }

    fn combo(keys: &str) -> Combo {
        Combo::parse(&keys.replace(", ", "+").replace(' ', "+").replace("+++", "+")).unwrap().unwrap()
    }

    impl Stand {
        fn new(lua: bool) -> Self {
            Self { lua, ..Self::default() }
        }

        fn user_bind(&self, keys: &str) {
            self.binds.lock().unwrap().push(Held { keys: combo(keys).to_string(), description: String::new(), handle: None });
        }

        fn backend(&self) -> Hyprland {
            let stand = self.clone();
            Hyprland { request: Box::new(move |request| stand.answer(request)), events: None, lua: self.lua }
        }

        fn held(&self) -> Vec<(String, String)> {
            self.binds.lock().unwrap().iter().map(|bind| (bind.keys.clone(), bind.description.clone())).collect()
        }

        fn sent(&self) -> Vec<String> {
            std::mem::take(&mut *self.sent.lock().unwrap())
        }

        fn answer(&self, request: &str) -> Result<String, String> {
            let mut binds = self.binds.lock().unwrap();
            if request == "j/binds" {
                let list: Vec<_> = binds
                    .iter()
                    .map(|bind| {
                        let parsed = combo(&bind.keys);
                        serde_json::json!({ "modmask": parsed.mods.hyprland_mask(), "submap": "", "key": parsed.key(), "keycode": 0, "description": bind.description, "arg": "7" })
                    })
                    .collect();
                return Ok(serde_json::Value::from(list).to_string());
            }
            self.sent.lock().unwrap().push(request.to_string());
            if let Some(code) = request.strip_prefix("/eval ").filter(|_| self.lua) {
                for name in ["save", "overlay", "record"] {
                    if code.contains(&format!("renver_binds.{name}:remove()")) {
                        binds.retain(|bind| bind.handle.as_deref() != Some(name));
                    }
                }
                if let Some(keys) = between(code, "hl.unbind(\"", "\"") {
                    binds.retain(|bind| bind.keys != combo(keys).to_string());
                }
                if let Some(keys) = between(code, "hl.bind(\"", "\"") {
                    let description = between(code, "description = \"", "\"").unwrap().to_string();
                    let handle = between(code, "; renver_binds.", " = hl.bind").map(str::to_string);
                    binds.push(Held { keys: combo(keys).to_string(), description, handle });
                }
                Ok("ok".to_string())
            } else if let Some(line) = request.strip_prefix("/keyword bindd ").filter(|_| !self.lua) {
                let fields: Vec<&str> = line.splitn(5, ", ").collect();
                binds.push(Held { keys: combo(&format!("{}+{}", fields[0], fields[1])).to_string(), description: fields[2].to_string(), handle: None });
                Ok("ok".to_string())
            } else if let Some(keys) = request.strip_prefix("/keyword unbind ").filter(|_| !self.lua) {
                binds.retain(|bind| bind.keys != combo(keys).to_string());
                Ok("ok".to_string())
            } else {
                Ok("unknown request".to_string())
            }
        }
    }

    fn key(text: &str) -> Combo {
        Combo::parse(text).unwrap().unwrap()
    }

    #[test]
    fn registers_a_free_key_in_lua_form() {
        let stand = Stand::new(true);
        let mut hyprland = stand.backend();
        assert_eq!(hyprland.register(Action::Save, &key("ALT+F10"), "/bin/nvr save"), Outcome::Registered);
        assert_eq!(stand.held(), [("ALT+F10".to_string(), "Renver: save clip".to_string())]);
        assert_eq!(
            stand.sent(),
            [
                "/eval if renver_binds and renver_binds.save then pcall(function() renver_binds.save:remove() end); renver_binds.save = nil end",
                r#"/eval renver_binds = renver_binds or {}; renver_binds.save = hl.bind("ALT + F10", hl.dsp.exec_cmd("/bin/nvr save"), { description = "Renver: save clip" })"#,
            ]
        );
    }

    #[test]
    fn registers_a_free_key_in_keyword_form() {
        let stand = Stand::new(false);
        let mut hyprland = stand.backend();
        assert_eq!(hyprland.register(Action::Overlay, &key("CTRL+SHIFT+Z"), "/bin/nvr overlay"), Outcome::Registered);
        assert_eq!(stand.sent(), ["/keyword bindd CTRL SHIFT, Z, Renver: open settings, exec, /bin/nvr overlay"]);
        hyprland.unregister(Action::Overlay);
        assert_eq!(stand.sent(), ["/keyword unbind CTRL SHIFT, Z"]);
        assert!(stand.held().is_empty());
    }

    #[test]
    fn leaves_a_key_the_user_bound_alone() {
        for lua in [true, false] {
            let stand = Stand::new(lua);
            stand.user_bind("ALT+Z");
            let mut hyprland = stand.backend();
            assert_eq!(hyprland.register(Action::Overlay, &key("ALT+Z"), "/bin/nvr overlay"), Outcome::Taken);
            hyprland.unregister(Action::Overlay);
            assert_eq!(stand.held(), [("ALT+Z".to_string(), String::new())]);
            assert!(!stand.sent().iter().any(|request| request.contains("bind(") || request.contains("keyword")));
        }
    }

    #[test]
    fn a_new_key_replaces_the_old_bind() {
        for lua in [true, false] {
            let stand = Stand::new(lua);
            let mut hyprland = stand.backend();
            hyprland.register(Action::Save, &key("ALT+F10"), "/bin/nvr save");
            hyprland.register(Action::Overlay, &key("ALT+Z"), "/bin/nvr overlay");
            assert_eq!(hyprland.register(Action::Save, &key("CTRL+F9"), "/bin/nvr save"), Outcome::Registered);
            assert_eq!(stand.held(), [("ALT+Z".to_string(), "Renver: open settings".to_string()), ("CTRL+F9".to_string(), "Renver: save clip".to_string())]);
        }
    }

    #[test]
    fn the_other_hotkey_counts_as_taken() {
        let stand = Stand::new(true);
        let mut hyprland = stand.backend();
        hyprland.register(Action::Save, &key("ALT+F10"), "/bin/nvr save");
        assert_eq!(hyprland.register(Action::Overlay, &key("ALT+F10"), "/bin/nvr overlay"), Outcome::Taken);
    }

    #[test]
    fn a_bind_left_by_an_earlier_daemon_is_replaced() {
        let stand = Stand::new(true);
        // Left behind without a handle, on other keys than the new ones.
        stand.binds.lock().unwrap().push(Held { keys: "ALT+F9".to_string(), description: "Renver: save clip".to_string(), handle: None });
        let mut hyprland = stand.backend();
        assert_eq!(hyprland.register(Action::Save, &key("ALT+F10"), "/bin/nvr save"), Outcome::Registered);
        assert_eq!(stand.held(), [("ALT+F10".to_string(), "Renver: save clip".to_string())]);
        assert!(stand.sent().contains(&r#"/eval hl.unbind("ALT + F9")"#.to_string()));
    }

    #[test]
    fn a_leftover_bind_stays_when_the_user_shares_its_keys() {
        let stand = Stand::new(false);
        stand.binds.lock().unwrap().push(Held { keys: "ALT+F10".to_string(), description: "Renver: save clip".to_string(), handle: None });
        stand.user_bind("ALT+F10");
        let mut hyprland = stand.backend();
        assert_eq!(hyprland.register(Action::Save, &key("ALT+F10"), "/bin/nvr save"), Outcome::Taken);
        assert!(stand.sent().is_empty());
        assert_eq!(stand.held().len(), 2);
    }

    #[test]
    fn a_refusal_is_passed_on() {
        // A Hyprland with a Lua config refuses keywords.
        let stand = Stand::new(true);
        let mut hyprland = Hyprland { lua: false, ..stand.backend() };
        assert_eq!(hyprland.register(Action::Save, &key("ALT+F10"), "/bin/nvr save"), Outcome::Failed("unknown request".to_string()));
    }

    #[test]
    fn lua_strings_are_escaped() {
        assert_eq!(lua_string(r#"/opt/my "games"\nvr save"#), r#""/opt/my \"games\"\\nvr save""#);
    }

    #[test]
    fn a_config_reload_is_reported_and_other_events_are_not() {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!("nvr-hyprland-events-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let mut hyprland = Hyprland { request: Box::new(|_| Ok(String::new())), events: Some(path.clone()), lua: true };
        let (reloaded, reloads) = std::sync::mpsc::channel();
        hyprland.watch(Box::new(move || {
            let _ = reloaded.send(());
        }));
        let (mut events, _) = listener.accept().unwrap();
        events.write_all(b"workspace>>3\nactivewindow>>kitty,configreloaded\n").unwrap();
        assert!(reloads.recv_timeout(SETTLE + Duration::from_millis(200)).is_err(), "nothing was reloaded yet");
        events.write_all(b"configreloaded>>\n").unwrap();
        assert!(reloads.recv_timeout(SETTLE + Duration::from_secs(5)).is_ok());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn every_action_has_a_slot_that_lua_can_name() {
        for action in Action::ALL {
            let slot = slot(action);
            assert!(slot.chars().all(|c| c.is_ascii_alphanumeric() || "._".contains(c)), "{slot}");
        }
        assert_eq!(slot(Action::SaveShort), "renver_binds.save_short");
    }
}
