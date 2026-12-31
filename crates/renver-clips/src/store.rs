//! What the app remembers: favorites, choices, and what it knows about each
//! video.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use nvr_core::compress::copy::Source;
use nvr_core::compress::preview;
use nvr_core::config;
use serde::{Deserialize, Serialize};

use crate::library::Clip;

/// What the user chose. A file that cannot be read counts as none.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    pub favorites: BTreeSet<PathBuf>,
    pub watermark: bool,
}

/// What is inside a video.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Info {
    pub secs: f64,
    pub height: u32,
    pub fps: f64,
    pub tracks: Vec<String>,
    /// How loud each track is, `preview::PER_SEC` times a second.
    pub loudness: Vec<Vec<u8>>,
}

#[cfg(not(windows))]
fn data_file() -> PathBuf {
    config::xdg_dir("XDG_DATA_HOME", ".local/share").join("renver-clips/choices.json")
}

#[cfg(windows)]
fn data_file() -> PathBuf {
    config::Config::path().with_file_name("clips.json")
}

#[cfg(not(windows))]
fn cache_dir() -> PathBuf {
    config::xdg_dir("XDG_CACHE_HOME", ".cache").join("renver-clips")
}

#[cfg(windows)]
fn cache_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Renver").join("clip-previews")
}

impl Choices {
    pub fn load() -> Self {
        Self::read(&data_file())
    }

    fn read(path: &Path) -> Self {
        std::fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        self.write(&data_file())
    }

    fn write(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        config::write_whole(path, &text).map_err(|e| format!("cannot write {}: {e}", path.display()))
    }

    /// Whether it is one now.
    pub fn toggle_favorite(&mut self, clip: &Path) -> bool {
        let added = self.favorites.insert(clip.to_path_buf());
        if !added {
            self.favorites.remove(clip);
        }
        added
    }
}

/// The previews of the videos.
#[derive(Clone)]
pub struct Previews(PathBuf);

impl Previews {
    pub fn open() -> Self {
        Self(cache_dir())
    }

    pub fn sheet(&self, clip: &Clip) -> PathBuf {
        self.0.join(clip.key()).join("sheet.jpg")
    }

    /// The picture that stands for the clip: one near its end, where the
    /// moment is.
    pub fn cover(&self, clip: &Clip) -> PathBuf {
        self.0.join(clip.key()).join("cover.jpg")
    }

    /// The picture at this tenth of a second, for a closer look.
    fn picture(&self, clip: &Clip, tenths: u32) -> PathBuf {
        self.0.join(clip.key()).join(format!("{tenths}.jpg"))
    }

    /// Makes that picture if it is not there.
    pub fn make_picture(&self, clip: &Clip, tenths: u32, stop: &AtomicBool) -> Result<PathBuf, String> {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let path = self.picture(clip, tenths);
        if path.is_file() {
            return Ok(path);
        }
        // Under another name until it is whole: two threads may want the same.
        let partial = path.with_extension(format!("{}.partial", NUMBER.fetch_add(1, Ordering::Relaxed)));
        preview::picture(&clip.path, tenths as f64 / 10.0, &partial, stop)?;
        std::fs::rename(&partial, &path).map_err(|e| e.to_string())?;
        Ok(path)
    }

    pub fn info(&self, clip: &Clip) -> Option<Info> {
        serde_json::from_slice(&std::fs::read(self.0.join(clip.key()).join("info.json")).ok()?).ok()
    }

    /// Reads the video and stores what there is to show of it.
    pub fn make(&self, clip: &Clip, stop: &AtomicBool) -> Result<Info, String> {
        let folder = self.0.join(clip.key());
        std::fs::create_dir_all(&folder).map_err(|e| format!("cannot create {}: {e}", folder.display()))?;
        let source = Source::read(&clip.path)?;
        let sheet = folder.join("sheet.partial");
        preview::sheet(&clip.path, source.secs(), &sheet, stop)?;
        std::fs::rename(&sheet, folder.join("sheet.jpg")).map_err(|e| e.to_string())?;
        preview::picture(&clip.path, source.secs() * 0.925, &folder.join("cover.jpg"), stop)?;
        let name = |(i, name): (usize, &str)| if name.is_empty() { format!("Track {}", i + 1) } else { name.to_string() };
        let tracks: Vec<String> = source.tracks.iter().map(|track| track.name.as_str()).enumerate().map(name).collect();
        let loudness = preview::loudness(&clip.path, tracks.len(), &folder, stop)?;
        let info = Info { secs: source.secs(), height: source.height(), fps: source.fps(), tracks, loudness };
        // The last thing to be written: with it the preview is complete.
        config::write_whole(&folder.join("info.json"), &serde_json::to_string(&info).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        Ok(info)
    }

    /// Removes the previews of videos that are gone.
    pub fn tidy(&self, clips: &[Clip]) {
        let known: BTreeSet<String> = clips.iter().flat_map(|clip| std::iter::once(clip).chain(&clip.copies)).map(Clip::key).collect();
        // An empty list may be a drive that is not there.
        if known.is_empty() {
            return;
        }
        for entry in std::fs::read_dir(&self.0).into_iter().flatten().flatten() {
            if entry.file_name().to_str().is_some_and(|name| !known.contains(name)) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_read_back_and_a_broken_file_is_none() {
        let path = std::env::temp_dir().join(format!("renver-clips-choices-{}/choices.json", std::process::id()));
        let mut choices = Choices { watermark: true, ..Choices::default() };
        assert!(choices.toggle_favorite(Path::new("/a.mp4")));
        choices.write(&path).unwrap();
        assert_eq!(Choices::read(&path), choices);
        assert!(!choices.toggle_favorite(Path::new("/a.mp4")));
        assert!(choices.favorites.is_empty());
        std::fs::write(&path, "{").unwrap();
        assert_eq!(Choices::read(&path), Choices::default());
        std::fs::write(&path, r#"{"watermark":true,"later":1}"#).unwrap();
        assert!(Choices::read(&path).watermark);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
