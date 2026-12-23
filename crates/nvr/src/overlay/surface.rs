//! Where the panel is shown.
//!
//! `Backend` is the seam between the panel and a windowing system. A backend
//! puts a surface on top of the game, hands the panel a pixel buffer to draw
//! into and passes it pointer and keyboard input. The panel itself (`App`)
//! knows nothing about the windowing system. The one backend so far is
//! `layer_shell`, for Wayland compositors with the wlr-layer-shell protocol.
//! The Windows version shares what is not under a `cfg` and has a window of its
//! own.

#[cfg(not(windows))]
use std::os::fd::RawFd;
use std::time::Instant;

#[cfg(not(windows))]
use super::layer_shell;
use crate::keys::Mods;

/// The keys the panel acts on by themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Escape,
    Enter,
    Space,
    Tab,
    /// Shift+Tab.
    BackTab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    Backspace,
    Delete,
    Other,
}

/// A key going down. Modifier keys alone are not reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyPress {
    pub key: Key,
    pub mods: Mods,
    /// XKB name of the key as it is without modifiers, for hotkeys: `z`, `F10`.
    pub name: String,
}

/// Input for the panel. Positions are in logical pixels of the surface.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    PointerMove { x: f32, y: f32 },
    PointerLeave,
    /// The main pointer button went down.
    Press { x: f32, y: f32 },
    Release { x: f32, y: f32 },
    /// The wheel turned by `steps` notches, positive away from the user.
    Scroll { x: f32, y: f32, steps: i32 },
    Key(KeyPress),
}

/// What the backend does after the panel handled something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Flow {
    Idle,
    Redraw,
    Close,
}

/// One frame to draw: the whole surface, top row first.
pub struct Frame<'a> {
    /// Pixels as 0xAARRGGBB with premultiplied alpha.
    pub pixels: &'a mut [u32],
    pub width: usize,
    pub height: usize,
    /// Buffer pixels per logical pixel.
    pub scale: f32,
}

/// The part of a frame that differs from the frame before, in buffer pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Damage {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// What a backend drives.
pub trait App {
    /// The surface now measures this many logical pixels.
    fn resize(&mut self, width: f32, height: f32);

    /// Draws the frame. Returns what changed since the last one, or `None`
    /// when that is everything.
    fn draw(&mut self, frame: &mut Frame) -> Option<Damage>;

    fn input(&mut self, input: Input) -> Flow;

    /// File descriptors to watch for the app. `wake` is called when one
    /// becomes readable.
    #[cfg(not(windows))]
    fn wake_fds(&self) -> Vec<RawFd>;

    /// When `wake` should be called next, whatever else happens.
    fn deadline(&self) -> Option<Instant>;

    fn wake(&mut self) -> Flow;

    /// True while the app wants every key combination for itself, also the
    /// ones the compositor would act on. Asked after each `input`.
    fn wants_all_keys(&self) -> bool;
}

/// How to show the panel.
#[cfg(not(windows))]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// Name of the output to show the panel on. The compositor picks one
    /// when unset, which is the one in use.
    pub output: Option<String>,
    /// Show the panel without taking the keyboard.
    pub no_keyboard: bool,
}

#[cfg(not(windows))]
pub trait Backend {
    /// Shows the panel and runs it until it closes.
    fn run(self: Box<Self>, app: &mut dyn App) -> Result<(), String>;
}

/// Picks the backend for the running session.
#[cfg(not(windows))]
pub fn open(options: &Options) -> Result<Box<dyn Backend>, String> {
    Ok(Box::new(layer_shell::LayerShell::open(options)?))
}
