//! What the panel and the window it is shown in say to each other.
//!
//! The window sits on top of the game, hands the panel a pixel buffer to draw
//! into and passes it pointer and keyboard input. The panel itself (`App`)
//! knows nothing about the windowing system. Each version of Renver has a
//! window of its own.

#[cfg(not(windows))]
use std::os::fd::RawFd;
use std::time::Instant;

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
