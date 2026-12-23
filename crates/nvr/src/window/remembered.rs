//! The programs whose windows are captured by themselves when they open. The
//! user picks them in the settings panel, for games that nothing else detects.

use std::path::PathBuf;

use super::{choose, Picked, Window, UNNAMED};
use crate::config;

/// Where the daemon keeps the names, one on each line.
pub fn path() -> PathBuf {
    config::xdg_dir("XDG_STATE_HOME", ".local/state").join("nvr/detected-windows")
}

pub struct Remembered {
    path: PathBuf,
    /// The `Window::name` of each program.
    names: Vec<String>,
    /// Windows that are not captured although their name is remembered: they
    /// were open when the user asked for the next time, or were let go.
    passed: Vec<Picked>,
}

impl Remembered {
    /// Reads the names. A missing file means there are none.
    pub fn load(path: PathBuf) -> Self {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let names = text.lines().map(str::trim).filter(|name| !name.is_empty()).map(str::to_string).collect();
        Self { path, names, passed: Vec::new() }
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub fn has(&self, name: &str) -> bool {
        self.names.iter().any(|known| known == name)
    }

    /// Captures windows called `name` from the next one on. Those among
    /// `windows`, which are open now, are passed over.
    pub fn add(&mut self, name: &str, windows: &[Window]) -> Result<(), String> {
        if name.is_empty() || name == UNNAMED {
            return Err("a window without a name cannot be detected".to_string());
        }
        if !self.has(name) {
            self.keep(self.names.iter().map(String::as_str).chain([name]).map(str::to_string).collect())?;
        }
        self.pass(name, windows);
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> Result<(), String> {
        self.keep(self.names.iter().filter(|known| *known != name).cloned().collect())
    }

    /// Takes `names` once they are on disk.
    fn keep(&mut self, names: Vec<String>) -> Result<(), String> {
        let text: String = names.iter().map(|name| format!("{name}\n")).collect();
        config::write_whole(&self.path, &text).map_err(|e| format!("cannot write {}: {e}", self.path.display()))?;
        self.names = names;
        Ok(())
    }

    /// Leaves the windows called `name` among `windows` alone until they close.
    pub fn pass(&mut self, name: &str, windows: &[Window]) {
        self.passed.extend(windows.iter().filter(|window| window.name == name).map(Picked::of));
    }

    /// The window among `windows` that is to be captured now.
    pub fn due(&mut self, windows: &[Window]) -> Option<Window> {
        self.passed.retain(|passed| passed.find(windows).is_some());
        let known: Vec<Window> = windows.iter().filter(|window| self.has(&window.name) && !self.passed.contains(&Picked::of(window))).cloned().collect();
        choose(&known, |_| true).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(name: &str, id: u64, pid: u32) -> Window {
        Window { name: name.to_string(), id, pid, monitor: 0, width: 800, height: 600, fullscreen: false, focused: false }
    }

    fn list(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("nvr-remembered-{}-{name}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn a_remembered_window_is_captured_the_next_time_it_opens() {
        let mut remembered = Remembered::load(list("next"));
        let (now, later, other) = (window("game", 1, 10), window("game", 2, 11), window("editor", 3, 12));
        remembered.add("game", &[now.clone(), other.clone()]).unwrap();
        assert_eq!(remembered.due(&[now.clone(), other.clone()]), None, "it was open already");
        assert_eq!(remembered.due(&[now, later.clone(), other.clone()]), Some(later.clone()));
        // Let go by the user, then opened again under the same number.
        remembered.pass("game", &[later.clone(), other.clone()]);
        assert_eq!(remembered.due(&[later.clone(), other.clone()]), None);
        assert_eq!(remembered.due(&[other]), None);
        assert_eq!(remembered.due(&[later.clone()]), Some(later));
        std::fs::remove_file(&remembered.path).unwrap();
    }

    #[test]
    fn names_survive_a_restart_until_they_are_forgotten() {
        let path = list("restart");
        let mut remembered = Remembered::load(path.clone());
        assert!(remembered.is_empty());
        remembered.add("Minecraft 1.12.2", &[]).unwrap();
        remembered.add("mpv", &[]).unwrap();
        remembered.add("mpv", &[]).unwrap();
        assert!(remembered.add(UNNAMED, &[]).is_err() && remembered.add("", &[]).is_err());

        let mut remembered = Remembered::load(path.clone());
        assert_eq!(remembered.names, ["Minecraft 1.12.2", "mpv"]);
        remembered.remove("mpv").unwrap();
        assert_eq!(remembered.due(&[window("mpv", 1, 10)]), None);
        assert_eq!(Remembered::load(path.clone()).names, ["Minecraft 1.12.2"]);
        std::fs::remove_file(path).unwrap();
    }
}
