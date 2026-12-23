//! What the two hotkeys do. The tray registers them.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Save,
    Overlay,
}

impl Action {
    pub const ALL: [Action; 2] = [Action::Save, Action::Overlay];

    /// Name of the hotkey in the panel.
    pub fn label(self) -> &'static str {
        match self {
            Action::Save => "save key",
            Action::Overlay => "overlay key",
        }
    }
}
