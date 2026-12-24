//! Renver on Windows. The parts that do not depend on the system are the files
//! of the Linux program, compiled from where they are.

// The shared files also serve Linux, so not all of each is used here.
#[allow(dead_code)]
#[path = "../../nvr/src/compress.rs"]
pub mod compress;
#[allow(dead_code)]
#[path = "../../nvr/src/config.rs"]
pub mod config;
#[allow(dead_code)]
#[path = "../../nvr/src/ffi.rs"]
pub mod ffi;
#[allow(dead_code)]
#[path = "../../nvr/src/inputs.rs"]
pub mod inputs;
#[allow(dead_code)]
#[path = "../../nvr/src/keys.rs"]
pub mod keys;
#[allow(dead_code)]
#[path = "../../nvr/src/mux.rs"]
pub mod mux;
#[allow(dead_code)]
#[path = "../../nvr/src/ring.rs"]
pub mod ring;

pub mod aac;
pub mod audio;
pub mod capture;
pub mod child;
pub mod detectable;
pub mod encode;
pub mod explorer;
pub mod front;
pub mod games;
pub mod gpu;
pub mod hotkeys;
pub mod libraries;
pub mod log;
pub mod menu;
pub mod mixer;
pub mod overlay;
pub mod paths;
pub mod processes;
pub mod recorder;
pub mod report;
pub mod scale;
pub mod session;
pub mod settings;
pub mod shell;
pub mod sources;
pub mod tray;
pub mod video;
pub mod wasapi;
pub mod window;
