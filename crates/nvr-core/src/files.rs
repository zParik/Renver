//! Names for new clips.

use std::path::{Path, PathBuf};

/// `stem.mp4` in `dir`, or with a number after `stem` when that is taken.
pub fn free_path(dir: &Path, stem: &str) -> PathBuf {
    let mut path = dir.join(format!("{stem}.mp4"));
    let mut copy = 2;
    while path.exists() {
        path = dir.join(format!("{stem}_{copy}.mp4"));
        copy += 1;
    }
    path
}
