//! Where the panel is shown on Linux. The one backend so far is `layer_shell`,
//! for Wayland compositors with the wlr-layer-shell protocol.

use super::layer_shell;
use super::surface::App;

/// How to show the panel.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// Name of the output to show the panel on. The compositor picks one
    /// when unset, which is the one in use.
    pub output: Option<String>,
    /// Show the panel without taking the keyboard.
    pub no_keyboard: bool,
}

pub trait Backend {
    /// Shows the panel and runs it until it closes.
    fn run(self: Box<Self>, app: &mut dyn App) -> Result<(), String>;
}

/// Picks the backend for the running session.
pub fn open(options: &Options) -> Result<Box<dyn Backend>, String> {
    Ok(Box::new(layer_shell::LayerShell::open(options)?))
}
