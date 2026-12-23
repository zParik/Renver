//! What the recording threads share with the clip writer.

use std::path::{Path, PathBuf};

use crate::{ffi, log};

pub const AUDIO_SAMPLE_RATE: u32 = 48_000;

/// Longest folder name made from a game name, in characters.
const MAX_FOLDER_NAME: usize = 80;

/// Names Windows keeps for devices. Windows 10 looks only at the part before the
/// first dot, in any case and without the spaces that end it.
const RESERVED_NAMES: [&str; 28] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4",
    "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    "COM¹", "COM²", "COM³", "LPT¹", "LPT²", "LPT³",
];

/// Owned codec parameters of one encoded stream.
pub struct CodecParams(*mut ffi::AVCodecParameters);

// SAFETY: the parameters are immutable after creation and only ever read.
unsafe impl Send for CodecParams {}
unsafe impl Sync for CodecParams {}

impl CodecParams {
    pub fn from_context(context: *const ffi::AVCodecContext) -> Result<Self, String> {
        // SAFETY: `context` is an opened codec context.
        unsafe {
            let params = Self(ffi::avcodec_parameters_alloc());
            if params.0.is_null() {
                return Err("out of memory".to_string());
            }
            ffi::check(ffi::avcodec_parameters_from_context(params.0, context), "cannot read stream parameters")?;
            Ok(params)
        }
    }

    pub fn as_ptr(&self) -> *const ffi::AVCodecParameters {
        self.0
    }
}

impl Drop for CodecParams {
    fn drop(&mut self) {
        // SAFETY: allocated by `avcodec_parameters_alloc` and freed once.
        unsafe { ffi::avcodec_parameters_free(&mut self.0) }
    }
}

/// Turns a game name into a folder name that Windows accepts. The name can come
/// from another process, so it must never be able to point outside the clip
/// folder.
pub fn folder_name(game: &str) -> String {
    let kept: String = game.chars().filter(|c| !c.is_control() && !r#"/\:*?"<>|"#.contains(*c)).collect();
    let words: Vec<&str> = kept.split_whitespace().collect();
    let name: String = words.join(" ").trim_matches('.').trim().chars().take(MAX_FOLDER_NAME).collect();
    // Windows drops these from the end of a folder name.
    let name = name.trim_end_matches([' ', '.']);
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    if name.is_empty() {
        "Unknown".to_string()
    } else if RESERVED_NAMES.iter().any(|reserved| stem.eq_ignore_ascii_case(reserved)) {
        let (stem, rest) = name.split_at(stem.len());
        let changed: String = format!("{stem}_{rest}").chars().take(MAX_FOLDER_NAME).collect();
        // The cut can leave a dot or space at the end again.
        changed.trim_end_matches([' ', '.']).to_string()
    } else {
        name.to_string()
    }
}

/// `Replay_2026-01-31_18-04-59.mp4` in `dir`, by local time.
pub fn clip_path(dir: &Path) -> PathBuf {
    let now = log::local_time();
    let stem = format!(
        "Replay_{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
    );
    free_path(dir, &stem)
}

/// `stem.mp4` in `dir`, numbered if a clip of that name is already there.
fn free_path(dir: &Path, stem: &str) -> PathBuf {
    let mut path = dir.join(format!("{stem}.mp4"));
    let mut copy = 2;
    while path.exists() {
        path = dir.join(format!("{stem}_{copy}.mp4"));
        copy += 1;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::{clip_path, folder_name, free_path};

    #[test]
    fn game_names_become_plain_folder_names() {
        assert_eq!(folder_name("Hollow Knight: Silksong"), "Hollow Knight Silksong");
        assert_eq!(folder_name("Age of Empires II: Definitive Edition"), "Age of Empires II Definitive Edition");
        assert_eq!(folder_name("  War   Thunder  "), "War Thunder");
        assert_eq!(folder_name("Desktop"), "Desktop");
    }

    #[test]
    fn folder_names_cannot_leave_the_clip_folder() {
        assert_eq!(folder_name("../../etc"), "etc");
        assert_eq!(folder_name(".."), "Unknown");
        assert_eq!(folder_name("a/b\\c"), "abc");
        assert_eq!(folder_name(""), "Unknown");
        assert_eq!(folder_name("\u{0}\n"), "Unknown");
        assert!(!folder_name(".hidden.").starts_with('.'));
    }

    #[test]
    fn long_names_are_cut() {
        assert_eq!(folder_name(&"x".repeat(500)).chars().count(), 80);
    }

    #[test]
    fn names_windows_reserves_are_changed() {
        for (name, folder) in [("CON", "CON_"), ("nul", "nul_"), ("COM1", "COM1_"), ("Aux.Game", "Aux_.Game"), ("Control", "Control")] {
            assert_eq!(folder_name(name), folder);
        }
        for (name, folder) in [("PRN", "PRN_"), ("LPT9", "LPT9_"), ("lpt9.a.b", "lpt9_.a.b"), ("CON .x", "CON_ .x")] {
            assert_eq!(folder_name(name), folder);
        }
        for name in ["COM¹", "com²", "COM³", "LPT¹", "LPT²", "lpt³"] {
            assert_eq!(folder_name(name), format!("{name}_"));
        }
        for name in ["COM0", "LPT10", "My CON", "Game.CON"] {
            assert_eq!(folder_name(name), name);
        }
        let long = format!("con.{}", "x".repeat(500));
        assert_eq!(folder_name(&long), format!("con_.{}", "x".repeat(75)));
        // The underscore pushes the last letter out and leaves a dot at the end.
        let long = format!("con.{}.tail", "x".repeat(74));
        assert_eq!(folder_name(&long), format!("con_.{}", "x".repeat(74)));
    }

    #[test]
    fn folder_names_never_end_in_a_dot_or_space() {
        assert_eq!(folder_name("Game . . ."), "Game");
        for end in [".", " "] {
            let name = format!("{}{end}tail", "x".repeat(79));
            assert_eq!(folder_name(&name), "x".repeat(79));
        }
    }

    #[test]
    fn a_clip_never_replaces_an_earlier_one() {
        let dir = std::env::temp_dir().join(format!("renver-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["a.mp4", "a_2.mp4", "a_3.mp4"] {
            assert_eq!(free_path(&dir, "a"), dir.join(name));
            std::fs::write(dir.join(name), b"").unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clips_are_named_after_the_local_time() {
        let path = clip_path(&std::env::temp_dir().join("renver-no-such-folder"));
        let name = path.file_name().unwrap().to_str().unwrap();
        let name = name.strip_suffix(".mp4").unwrap();
        let shape: String = name.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
        assert_eq!(shape, "Replay_0000-00-00_00-00-00");
    }
}
