//! `nvr copy`: the window that asks what a copy of a video is to hold.

use std::path::Path;

use nvr_core::compress::copy::{Source, Wish};
use nvr_core::lang;
use nvr_core::overlay::copier::Copier;
use nvr_core::overlay::surface::{App, Flow};

use super::{backend, test_setting};
use crate::config::Config;

/// Shows the window for `video`. Nothing when the user closed it.
pub fn ask(video: &Path, config: &Config) -> Result<Option<(Source, Wish)>, String> {
    let source = Source::read(video)?;
    let system = lang::system_from_env(|name| std::env::var(name).ok());
    let mut copier = Copier::new(source, lang::chosen(&config.language, system));
    copier.listen();
    let (options, _, script) = std::env::var("NVR_OVERLAY_TEST").ok().and_then(|value| test_setting(&value)).unwrap_or_default();
    for input in script {
        if copier.input(input) == Flow::Close {
            return Ok(copier.answer());
        }
    }
    backend::open(&options)?.run(&mut copier)?;
    Ok(copier.answer())
}
