//! Folders from the config file as Windows wants them.

use std::path::{Path, PathBuf};

use crate::config::{Config, home};

/// The folder of the clips.
pub fn clips(config: &Config) -> PathBuf {
    real(&config.output_dir, &home())
}

/// The full path that `text` stands for. Either slash can be in it, and `~` at
/// its start is the folder `home`.
fn real(text: &str, home: &Path) -> PathBuf {
    let text = text.replace('/', "\\");
    let path = match text.strip_prefix('~') {
        Some("") => home.to_path_buf(),
        Some(rest) if rest.starts_with('\\') => home.join(rest.trim_start_matches('\\')),
        _ => PathBuf::from(text),
    };
    // Fails only for an empty path.
    std::path::absolute(&path).unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::real;

    #[test]
    fn a_folder_is_a_full_windows_path() {
        let home = Path::new(r"C:\Users\Zoë");
        for (text, path) in [
            ("~/Videos/clips", r"C:\Users\Zoë\Videos\clips"),
            (r"~\Videos/clips\", r"C:\Users\Zoë\Videos\clips\"),
            ("~", r"C:\Users\Zoë"),
            ("D:/clips", r"D:\clips"),
            (r"D:\a/../clips//new", r"D:\clips\new"),
            // A name, and not the profile folder of someone else.
            (r"D:\~old", r"D:\~old"),
            (r"\\server\share/clips", r"\\server\share\clips"),
        ] {
            assert_eq!(real(text, home).to_str().unwrap(), path, "{text}");
        }
        // Not wherever the program was started, which Explorer does not know.
        assert!(real("clips", home).is_absolute());
        assert!(real("~old", home).ends_with("~old"));
    }
}
