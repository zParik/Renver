//! Renver Clips: look through game clips and trim them.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
#[cfg(feature = "drive")]
mod drive;
mod library;
mod loader;
mod mpv;
#[cfg(feature = "drive")]
mod pace;
mod player;
mod screen;
mod store;
mod strip;
mod system;

slint::include_modules!();

fn main() {
    if let Err(e) = app::run() {
        eprintln!("renver-clips: {e}");
        #[cfg(windows)]
        system::complain(&e);
        std::process::exit(1);
    }
}
