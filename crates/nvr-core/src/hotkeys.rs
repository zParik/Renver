//! What the hotkeys do. Each version registers them with its system.

/// What a hotkey does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Save,
    Overlay,
    /// Starts a recording to a file, or ends the one that runs.
    Record,
    SaveShort,
    SaveMedium,
    Screenshot,
}

/// Which clip is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clip {
    /// All of the buffer.
    Whole,
    /// The end of the buffer, with a length of its own.
    Short,
    Medium,
}

impl Action {
    pub const COUNT: usize = 6;
    /// In the order in which they get their keys: one that an earlier action
    /// has is not registered for a later one.
    pub const ALL: [Action; Self::COUNT] = [Action::Save, Action::Overlay, Action::Record, Action::SaveShort, Action::SaveMedium, Action::Screenshot];

    /// The clip that the hotkey saves, if it saves one.
    pub fn clip(self) -> Option<Clip> {
        match self {
            Action::Save => Some(Clip::Whole),
            Action::SaveShort => Some(Clip::Short),
            Action::SaveMedium => Some(Clip::Medium),
            Action::Overlay | Action::Record | Action::Screenshot => None,
        }
    }

    /// The `nvr` subcommand that the hotkey runs.
    pub fn subcommand(self) -> &'static str {
        match self {
            Action::Save => "save",
            Action::Overlay => "overlay",
            Action::Record => "record",
            Action::SaveShort => "save-short",
            Action::SaveMedium => "save-medium",
            Action::Screenshot => "screenshot",
        }
    }

    /// Name of the hotkey in status lines and in the config file.
    pub fn label(self) -> &'static str {
        match self {
            Action::Save => "save key",
            Action::Overlay => "overlay key",
            Action::Record => "record key",
            Action::SaveShort => "short clip key",
            Action::SaveMedium => "medium clip key",
            Action::Screenshot => "screenshot key",
        }
    }

    /// Description stored with the bind. It also tells our binds from the
    /// user's.
    pub fn description(self) -> &'static str {
        match self {
            Action::Save => "Renver: save clip",
            Action::Overlay => "Renver: open settings",
            Action::Record => "Renver: start or stop recording",
            Action::SaveShort => "Renver: save short clip",
            Action::SaveMedium => "Renver: save medium clip",
            Action::Screenshot => "Renver: take screenshot",
        }
    }
}
