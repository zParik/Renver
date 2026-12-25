//! What the hotkeys do. Each version registers them with its system.

/// What a hotkey does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Save,
    Overlay,
    /// Starts a recording to a file, or ends the one that runs.
    Record,
}

impl Action {
    pub const ALL: [Action; 3] = [Action::Save, Action::Overlay, Action::Record];

    /// The `nvr` subcommand that the hotkey runs.
    pub fn subcommand(self) -> &'static str {
        match self {
            Action::Save => "save",
            Action::Overlay => "overlay",
            Action::Record => "record",
        }
    }

    /// Name of the hotkey in status lines and in the config file.
    pub fn label(self) -> &'static str {
        match self {
            Action::Save => "save key",
            Action::Overlay => "overlay key",
            Action::Record => "record key",
        }
    }

    /// Description stored with the bind. It also tells our binds from the
    /// user's.
    pub fn description(self) -> &'static str {
        match self {
            Action::Save => "Renver: save clip",
            Action::Overlay => "Renver: open settings",
            Action::Record => "Renver: start or stop recording",
        }
    }
}
