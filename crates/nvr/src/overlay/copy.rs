//! `nvr copy`: the window that asks what a copy of a video is to hold.

use std::path::Path;

use nvr_core::compress::copy::{Source, Wish};
use nvr_core::lang;
use nvr_core::overlay::accent::Accent;
use nvr_core::overlay::copier::Copier;
use nvr_core::overlay::surface::{App, Flow};

use super::{backend, test_setting};
use crate::config::{Config, Scope};
use crate::log;

/// Shows the window for `video`. Nothing when the user closed it.
pub fn ask(video: &Path, config: &Config) -> Result<Option<(Source, Wish)>, String> {
    let source = Source::read(video)?;
    let system = lang::system_from_env(|name| std::env::var(name).ok());
    let mut copier = Copier::new(source, &config.language, system).with_accent(Accent::chosen(config, Accent::of_matugen()));
    copier.listen();
    let (options, _, script) = std::env::var("NVR_OVERLAY_TEST").ok().and_then(|value| test_setting(&value)).unwrap_or_default();
    for input in script {
        if copier.input(input) == Flow::Close {
            return Ok(finish(copier));
        }
    }
    backend::open(&options)?.run(&mut copier)?;
    Ok(finish(copier))
}

/// Writes the language that the user picked to the config, and gives the
/// answer. The panel reads the file each time it opens.
fn finish(mut copier: Copier) -> Option<(Source, Wish)> {
    if let Some(language) = copier.language() {
        // Read again, because the window can have been open for long.
        let saved = Config::load().and_then(|config| Config { language: language.to_string(), ..config }.save(Scope::InPlace));
        if let Err(error) = saved {
            log!("the language was not saved: {error}");
        }
    }
    copier.answer()
}
