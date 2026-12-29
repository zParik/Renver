//! Renver on Windows. What it shares with the Linux version is in `nvr-core`.

pub use nvr_core::compress::system as child;
pub use nvr_core::{compress, config, ffi, hotkeys, keys, log, mux, ring, size};


pub mod aac;
pub mod audio;
pub mod capture;
mod convert;
pub mod detectable;
pub mod displays;
pub mod encode;
pub mod explorer;
pub mod front;
pub mod games;
pub mod inputs;
pub mod language;
pub mod gpu;
pub mod libraries;
pub mod menu;
pub mod mixer;
pub mod overlay;
pub mod paths;
pub mod processes;
pub mod recorder;
pub mod report;
pub mod scale;
pub mod screenshot;
pub mod session;
pub mod settings;
pub mod shell;
pub mod sources;
pub mod tray;
pub mod video;
pub mod voice;
pub mod wasapi;
pub mod window;
