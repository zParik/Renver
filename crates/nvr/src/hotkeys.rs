//! Global hotkeys. Wayland gives applications none, so the daemon asks the
//! compositor to run `nvr save` and `nvr overlay` when the configured keys are
//! pressed.
//!
//! `Backend` is the seam between the daemon and a compositor: one
//! implementation per compositor that can take hotkeys from a program. On any
//! other compositor nothing is registered, and the user is shown the line to
//! add to their own config.

mod gsettings;
mod hyprland;
mod kde;

use crate::keys::Combo;
use nvr_core::log;
pub use nvr_core::hotkeys::Action;
use nvr_core::overlay::panel::KeyState;

/// What became of a hotkey that a backend was asked to register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The compositor runs the command when the keys are pressed.
    Registered,
    /// The user already bound these keys to something. Nothing was changed.
    Taken,
    /// The compositor refused, with its reason.
    Failed(String),
}

/// A compositor that takes hotkeys from a program.
pub trait Backend: Send {
    /// Name of the compositor, for messages.
    fn name(&self) -> &'static str;

    /// Makes `combo` run `command`, replacing what an earlier call registered
    /// for `action`. Must not touch a bind the user made on the same keys.
    fn register(&mut self, action: Action, combo: &Combo, command: &str) -> Outcome;

    /// Removes what `register` added for `action`.
    fn unregister(&mut self, action: Action);

    /// Calls `dropped` from now on whenever the compositor may have forgotten
    /// the registered hotkeys, for example after it reloaded its config.
    fn watch(&mut self, dropped: Box<dyn Fn() + Send>);
}

/// The desktop the daemon runs on, as far as hotkeys are concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Desktop {
    Sway,
    Other,
}

impl Desktop {
    fn detect() -> Self {
        if std::env::var_os("SWAYSOCK").is_some_and(|value| !value.is_empty()) { Desktop::Sway } else { Desktop::Other }
    }

    /// What the user has to do themselves to get the hotkey.
    fn manual(self, combo: &Combo, action: Action) -> String {
        let what = self.missing(combo, action);
        match self {
            Desktop::Sway => format!("add to your Sway config: {what}"),
            Desktop::Other => format!("bind {combo} to this command in your desktop's shortcut settings: {what}"),
        }
    }

    /// The line for the config of Sway, or the command to bind elsewhere.
    fn missing(self, combo: &Combo, action: Action) -> String {
        let command = format!("nvr {}", action.subcommand());
        match self {
            Desktop::Sway => format!("bindsym {} exec {command}", combo.sway()),
            Desktop::Other => command,
        }
    }
}

/// The hotkeys, in the order of `Action::ALL`, and what the compositor made of them.
pub struct Hotkeys {
    backend: Option<Box<dyn Backend>>,
    desktop: Desktop,
    /// This program, as a shell word.
    program: String,
    keys: [Option<Combo>; Action::COUNT],
    outcomes: [Option<Outcome>; Action::COUNT],
}

/// `text` as one word of a shell command.
fn shell_word(text: &str) -> String {
    if !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+".contains(c)) {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

impl Hotkeys {
    /// Finds the compositor. `dropped` is called, on another thread, whenever
    /// `refresh` should run.
    pub fn new(dropped: impl Fn() + Send + 'static) -> Self {
        let hyprland = hyprland::Hyprland::connect().map(|hyprland| Box::new(hyprland) as Box<dyn Backend>);
        let mut backend = hyprland.or_else(|| gsettings::GSettings::connect().map(|settings| Box::new(settings) as Box<dyn Backend>)).or_else(|| kde::Kde::connect().map(|kde| Box::new(kde) as Box<dyn Backend>));
        if let Some(backend) = &mut backend {
            backend.watch(Box::new(dropped));
        }
        let program = std::env::current_exe().ok().and_then(|path| path.to_str().map(shell_word)).unwrap_or_else(|| "nvr".to_string());
        Self::with(backend, Desktop::detect(), program)
    }

    fn with(backend: Option<Box<dyn Backend>>, desktop: Desktop, program: String) -> Self {
        Self { backend, desktop, program, keys: Default::default(), outcomes: Default::default() }
    }

    /// Registers the keys that changed and removes the ones that were unset.
    pub fn apply(&mut self, wanted: [Option<Combo>; Action::COUNT]) {
        // Every removal comes first, so that two hotkeys can trade keys.
        for (index, action) in Action::ALL.into_iter().enumerate() {
            if self.keys[index] != wanted[index] && self.outcomes[index].take().is_some() {
                self.backend.as_mut().unwrap().unregister(action);
            }
        }
        for (index, action) in Action::ALL.into_iter().enumerate() {
            if self.keys[index] != wanted[index] || (wanted[index].is_some() && self.outcomes[index].is_none()) {
                self.keys[index] = wanted[index].clone();
                self.register(index, action);
            }
        }
    }

    /// Registers every hotkey again, after the compositor may have dropped them.
    pub fn refresh(&mut self) {
        for (index, action) in Action::ALL.into_iter().enumerate() {
            self.register(index, action);
        }
    }

    /// Removes every registered hotkey from the compositor.
    pub fn clear(&mut self) {
        for (index, action) in Action::ALL.into_iter().enumerate() {
            if self.outcomes[index].take().is_some() {
                self.backend.as_mut().unwrap().unregister(action);
            }
        }
    }

    fn register(&mut self, index: usize, action: Action) {
        let command = format!("{} {}", self.program, action.subcommand());
        self.outcomes[index] = match (&mut self.backend, &self.keys[index]) {
            (Some(backend), Some(combo)) => {
                let outcome = backend.register(action, combo, &command);
                if outcome != Outcome::Registered {
                    log!("{}", Self::describe(Some(backend.name()), self.desktop, action, Some(combo), Some(&outcome)));
                }
                Some(outcome)
            }
            _ => None,
        };
    }

    /// One line on a hotkey: `save key ALT+F10: registered with Hyprland`.
    pub fn line(&self, action: Action) -> String {
        let index = action as usize;
        let backend = self.backend.as_ref().map(|backend| backend.name());
        Self::describe(backend, self.desktop, action, self.keys[index].as_ref(), self.outcomes[index].as_ref())
    }

    /// The same as a code, for a panel that has words of its own.
    pub fn state(&self, action: Action) -> KeyState {
        let index = action as usize;
        let Some(combo) = &self.keys[index] else { return KeyState::Unset };
        let backend = self.backend.as_ref().map(|backend| backend.name().to_string());
        match (backend, &self.outcomes[index]) {
            (Some(_), Some(Outcome::Registered)) => KeyState::Registered,
            (Some(name), Some(Outcome::Taken)) => KeyState::Taken(name),
            (Some(name), Some(Outcome::Failed(reason))) => KeyState::Refused(name, reason.clone()),
            _ => {
                let what = self.desktop.missing(combo, action);
                if self.desktop == Desktop::Sway { KeyState::Sway(what) } else { KeyState::Manual(what) }
            }
        }
    }

    fn describe(backend: Option<&str>, desktop: Desktop, action: Action, combo: Option<&Combo>, outcome: Option<&Outcome>) -> String {
        let label = action.label();
        let Some(combo) = combo else {
            return format!("{label}: not set");
        };
        let state = match (backend, outcome) {
            (Some(name), Some(Outcome::Registered)) => format!("registered with {name}"),
            (Some(name), Some(Outcome::Taken)) => format!("not registered, your {name} config already binds {combo}"),
            (Some(name), Some(Outcome::Failed(reason))) => format!("not registered, {name} answered: {reason}"),
            _ => format!("not registered, {}", desktop.manual(combo, action)),
        };
        format!("{label} {combo}: {state}")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    /// A compositor that records what it is asked, has one key taken and
    /// refuses ALT+Q.
    struct Fake {
        log: Arc<Mutex<Vec<String>>>,
        taken: &'static str,
    }

    impl Backend for Fake {
        fn name(&self) -> &'static str {
            "Fake"
        }

        fn register(&mut self, action: Action, combo: &Combo, command: &str) -> Outcome {
            self.log.lock().unwrap().push(format!("register {} {combo} {command}", action.subcommand()));
            match combo.to_string() {
                keys if keys == self.taken => Outcome::Taken,
                keys if keys == "ALT+Q" => Outcome::Failed("no such key".to_string()),
                _ => Outcome::Registered,
            }
        }

        fn unregister(&mut self, action: Action) {
            self.log.lock().unwrap().push(format!("unregister {}", action.subcommand()));
        }

        fn watch(&mut self, _dropped: Box<dyn Fn() + Send>) {}
    }

    fn combo(text: &str) -> Option<Combo> {
        Combo::parse(text).unwrap()
    }

    /// Keys for the first two hotkeys, and none for the others.
    fn keys([save, overlay]: [Option<Combo>; 2]) -> [Option<Combo>; Action::COUNT] {
        let mut keys: [Option<Combo>; Action::COUNT] = Default::default();
        (keys[0], keys[1]) = (save, overlay);
        keys
    }

    fn fake() -> (Hotkeys, Arc<Mutex<Vec<String>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let backend = Fake { log: log.clone(), taken: "ALT+Z" };
        (Hotkeys::with(Some(Box::new(backend)), Desktop::Other, "/bin/nvr".to_string()), log)
    }

    fn drain(log: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
        std::mem::take(&mut *log.lock().unwrap())
    }

    #[test]
    fn registers_only_what_changed() {
        let (mut hotkeys, log) = fake();
        hotkeys.apply(keys([combo("ALT+F10"), combo("ALT+X")]));
        assert_eq!(drain(&log), ["register save ALT+F10 /bin/nvr save", "register overlay ALT+X /bin/nvr overlay"]);
        hotkeys.apply(keys([combo("ALT+F10"), combo("ALT+X")]));
        assert!(drain(&log).is_empty());
        hotkeys.apply(keys([combo("ALT+F10"), combo("CTRL+F2")]));
        assert_eq!(drain(&log), ["unregister overlay", "register overlay CTRL+F2 /bin/nvr overlay"]);
        hotkeys.apply(keys([combo("ALT+F10"), None]));
        assert_eq!(drain(&log), ["unregister overlay"]);
        assert_eq!(hotkeys.line(Action::Overlay), "overlay key: not set");
        assert_eq!(hotkeys.line(Action::Save), "save key ALT+F10: registered with Fake");
        assert_eq!((hotkeys.state(Action::Overlay), hotkeys.state(Action::Save)), (KeyState::Unset, KeyState::Registered));
    }

    #[test]
    fn two_hotkeys_can_trade_keys() {
        let (mut hotkeys, log) = fake();
        hotkeys.apply(keys([combo("ALT+F10"), combo("ALT+X")]));
        drain(&log);
        hotkeys.apply(keys([combo("ALT+X"), combo("ALT+F10")]));
        assert_eq!(drain(&log), ["unregister save", "unregister overlay", "register save ALT+X /bin/nvr save", "register overlay ALT+F10 /bin/nvr overlay"]);
    }

    #[test]
    fn a_taken_key_is_reported_and_tried_again_on_refresh() {
        let (mut hotkeys, log) = fake();
        hotkeys.apply(keys([combo("ALT+F10"), combo("ALT+Z")]));
        assert_eq!(hotkeys.line(Action::Overlay), "overlay key ALT+Z: not registered, your Fake config already binds ALT+Z");
        assert_eq!(hotkeys.state(Action::Overlay), KeyState::Taken("Fake".to_string()));
        drain(&log);
        hotkeys.refresh();
        assert_eq!(drain(&log), ["register save ALT+F10 /bin/nvr save", "register overlay ALT+Z /bin/nvr overlay"]);
    }

    #[test]
    fn a_refused_key_is_reported_with_the_reason() {
        let (mut hotkeys, _) = fake();
        hotkeys.apply(keys([combo("ALT+Q"), None]));
        assert_eq!(hotkeys.line(Action::Save), "save key ALT+Q: not registered, Fake answered: no such key");
        assert_eq!(hotkeys.state(Action::Save), KeyState::Refused("Fake".to_string(), "no such key".to_string()));
    }

    #[test]
    fn clear_removes_what_was_asked_for() {
        let (mut hotkeys, log) = fake();
        hotkeys.apply(keys([combo("ALT+F10"), None]));
        drain(&log);
        hotkeys.clear();
        assert_eq!(drain(&log), ["unregister save"]);
        hotkeys.clear();
        assert!(drain(&log).is_empty());
    }

    #[test]
    fn without_a_backend_the_user_gets_the_line_to_add() {
        let line = |desktop| {
            let mut hotkeys = Hotkeys::with(None, desktop, "/bin/nvr".to_string());
            hotkeys.apply(keys([combo("ALT+F10"), combo("ALT+Z")]));
            assert_eq!(hotkeys.state(Action::Record), KeyState::Unset);
            (hotkeys.line(Action::Save), hotkeys.line(Action::Overlay), hotkeys.state(Action::Save))
        };
        assert_eq!(line(Desktop::Sway).0, "save key ALT+F10: not registered, add to your Sway config: bindsym Mod1+F10 exec nvr save");
        assert_eq!(line(Desktop::Sway).1, "overlay key ALT+Z: not registered, add to your Sway config: bindsym Mod1+z exec nvr overlay");
        assert_eq!(line(Desktop::Other).0, "save key ALT+F10: not registered, bind ALT+F10 to this command in your desktop's shortcut settings: nvr save");
        assert_eq!(line(Desktop::Sway).2, KeyState::Sway("bindsym Mod1+F10 exec nvr save".to_string()));
        assert_eq!(line(Desktop::Other).2, KeyState::Manual("nvr save".to_string()));
    }

    #[test]
    fn program_paths_become_one_shell_word() {
        assert_eq!(shell_word("/usr/local/bin/nvr"), "/usr/local/bin/nvr");
        assert_eq!(shell_word("/home/a user/it's/nvr"), r"'/home/a user/it'\''s/nvr'");
    }
}
