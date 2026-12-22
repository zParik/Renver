//! User settings, read from `~/.config/nvr/config.toml`.

use std::path::PathBuf;

use serde::Deserialize;

/// One audio track of a clip.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Track {
    /// Sound of the running game only.
    Game,
    /// Sound of every other application: voice chat, music, browser.
    Background,
    /// The default microphone.
    Mic,
}

impl Track {
    /// Name of the track inside a clip.
    pub fn title(self) -> &'static str {
        match self {
            Track::Game => "Game",
            Track::Background => "Background",
            Track::Mic => "Microphone",
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Length of the replay buffer in seconds (5 to 300).
    pub duration_secs: u32,
    /// Recording frame rate. Capped at the refresh rate of the monitor.
    pub fps: u32,
    /// Target video bitrate in megabits per second.
    pub bitrate_mbps: u32,
    /// Video codec: `h264`, `hevc` or `av1`.
    pub codec: String,
    /// Folder that holds the clips, one subfolder per game. A leading `~/`
    /// means the home folder.
    pub output_dir: String,
    /// Monitor to record, for example `HDMI-A-1`. Largest active one when unset.
    pub monitor: Option<String>,
    /// Audio tracks of a clip, in this order. Any of `game`, `background`
    /// and `mic`. Empty for clips without sound.
    pub audio_tracks: Vec<Track>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            duration_secs: 300,
            fps: 60,
            bitrate_mbps: 20,
            codec: "h264".to_string(),
            output_dir: "~/Videos/clips".to_string(),
            monitor: None,
            // The microphone is recorded only when the user asks for it.
            audio_tracks: vec![Track::Game, Track::Background],
        }
    }
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

impl Config {
    pub fn path() -> PathBuf {
        match std::env::var_os("XDG_CONFIG_HOME") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => home().join(".config"),
        }
        .join("nvr/config.toml")
    }

    /// Loads the config file. A missing file means default settings.
    pub fn load() -> Result<Self, String> {
        let path = Self::path();
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        if !(5..=300).contains(&config.duration_secs) {
            return Err(format!("duration_secs must be between 5 and 300, not {}", config.duration_secs));
        }
        if !(1..=240).contains(&config.fps) {
            return Err(format!("fps must be between 1 and 240, not {}", config.fps));
        }
        if !(1..=300).contains(&config.bitrate_mbps) {
            return Err(format!("bitrate_mbps must be between 1 and 300, not {}", config.bitrate_mbps));
        }
        if !["h264", "hevc", "av1"].contains(&config.codec.as_str()) {
            return Err(format!("codec must be h264, hevc or av1, not {}", config.codec));
        }
        for (index, track) in config.audio_tracks.iter().enumerate() {
            if config.audio_tracks[..index].contains(track) {
                return Err(format!("audio_tracks lists {} twice", track.title().to_lowercase()));
            }
        }
        Ok(config)
    }

    pub fn output_dir(&self) -> PathBuf {
        match self.output_dir.strip_prefix("~/") {
            Some(rest) => home().join(rest),
            None => PathBuf::from(&self.output_dir),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_file_gives_defaults() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn duration_is_limited_to_five_seconds_through_five_minutes() {
        assert_eq!(Config::parse("duration_secs = 5").unwrap().duration_secs, 5);
        assert_eq!(Config::parse("duration_secs = 300").unwrap().duration_secs, 300);
        assert!(Config::parse("duration_secs = 4").is_err());
        assert!(Config::parse("duration_secs = 301").is_err());
    }

    #[test]
    fn audio_tracks_keep_their_order_and_may_be_empty() {
        let config = Config::parse(r#"audio_tracks = ["mic", "game"]"#).unwrap();
        assert_eq!(config.audio_tracks, [Track::Mic, Track::Game]);
        assert!(Config::parse("audio_tracks = []").unwrap().audio_tracks.is_empty());
        assert_eq!(Config::default().audio_tracks, [Track::Game, Track::Background]);
    }

    #[test]
    fn unknown_and_repeated_audio_tracks_are_rejected() {
        assert!(Config::parse(r#"audio_tracks = ["desktop"]"#).is_err());
        assert!(Config::parse(r#"audio_tracks = ["game", "mic", "game"]"#).is_err());
    }

    #[test]
    fn unknown_keys_and_codecs_are_rejected() {
        assert!(Config::parse("duraton_secs = 30").is_err());
        assert!(Config::parse("codec = \"vp9\"").is_err());
    }
}
