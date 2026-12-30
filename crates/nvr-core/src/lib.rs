//! What the Linux and Windows versions of Renver share. Each version has the
//! parts that talk to its system in a crate of its own.

pub mod compress;
pub mod config;
pub mod ffi;
pub mod files;
pub mod film;
pub mod hotkeys;
pub mod inputs;
pub mod keys;
pub mod lang;
#[cfg(windows)]
pub mod log;
#[cfg(not(windows))]
#[path = "log/linux.rs"]
pub mod log;
pub mod mux;
pub mod overlay;
pub mod png;
pub mod ring;
pub mod said;
pub mod still;
pub mod size;
pub mod tools;
pub mod voice;
