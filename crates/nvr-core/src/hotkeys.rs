//! What the hotkeys do. Each version registers them with its system.

/// What a hotkey does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Save,
    Overlay,
}

impl Action {
    pub const ALL: [Action; 2] = [Action::Save, Action::Overlay];

    /// The `nvr` subcommand that the hotkey runs.
    pub fn subcommand(self) -> &'static str {
        match self {
            Action::Save => "save",
            Action::Overlay => "overlay",
        }
    }

    /// Name of the hotkey in status lines and in the config file.
    pub fn label(self) -> &'static str {
        match self {
            Action::Save => "save key",
            Action::Overlay => "overlay key",
        }
    }

    /// Description stored with the bind. It also tells our binds from the
    /// user's.
    pub fn description(self) -> &'static str {
        match self {
            Action::Save => "Renver: save clip",
            Action::Overlay => "Renver: open settings",
        }
    }
}
