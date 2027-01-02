//! User settings, read from `~/.config/nvr/config.toml`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use toml_edit::{DocumentMut, Item, Value};

use crate::hotkeys::{Action, Clip};
use crate::inputs::layout::Layout;
use crate::keys::Combo;
use crate::overlay::canvas::{BLACK, Color, GREY, LINE, PINK, WHITE};

/// One audio track of a clip.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Track {
    /// Sound of the running game only.
    Game,
    /// Sound of every other application, except Discord clients: music,
    /// browser, other voice chat.
    Background,
    /// The default microphone.
    Mic,
    /// Sound that a Discord client plays: the other people in a call and
    /// Discord's own sounds. While this track is off, that sound is in
    /// no track.
    Discord,
}

impl Track {
    pub const ALL: [Track; 4] = [Track::Game, Track::Background, Track::Mic, Track::Discord];

    /// Name of the track in the config file.
    pub fn key(self) -> &'static str {
        match self {
            Track::Game => "game",
            Track::Background => "background",
            Track::Mic => "mic",
            Track::Discord => "discord",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|track| track.key() == key)
    }

    /// Name of the track inside a clip.
    pub fn title(self) -> &'static str {
        match self {
            Track::Game => "Game",
            Track::Background => "Background",
            Track::Mic => "Microphone",
            Track::Discord => "Discord",
        }
    }
}

/// The colours of the input overlay.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    /// Black and white.
    Standard,
    /// The colours of the config file, pink like the settings panel at first.
    Custom,
}

impl Theme {
    pub const ALL: [Self; 2] = [Self::Standard, Self::Custom];

    /// The name in the config file.
    pub fn key(self) -> &'static str {
        match self {
            Theme::Standard => "standard",
            Theme::Custom => "custom",
        }
    }
}

/// The colours of Renver's own windows.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    /// Pink on black.
    Normal,
    /// The accent that Matugen takes from the wallpaper, on black.
    Matugen,
}

impl Scheme {
    pub const ALL: [Self; 2] = [Self::Normal, Self::Matugen];

    /// The name in the config file.
    pub fn key(self) -> &'static str {
        match self {
            Scheme::Normal => "normal",
            Scheme::Matugen => "matugen",
        }
    }
}

/// What the input overlay is painted with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colors {
    /// A key that is held, and its letter.
    pub held: Color,
    pub held_letter: Color,
    /// The outline of a key that is not held, and its letter.
    pub idle: Color,
    pub letter: Color,
    /// What is held on the mouse, and where the mouse goes.
    pub mouse: Color,
    /// The wheel at rest.
    pub wheel: Color,
}

impl Colors {
    pub const STANDARD: Self = Self { held: WHITE, held_letter: BLACK, idle: WHITE, letter: WHITE, mouse: WHITE, wheel: BLACK };
}

/// The input overlay as a recording needs it.
#[derive(Debug, Clone, PartialEq)]
pub struct InputOverlay {
    /// Across and down, as in the config file.
    pub position: [u8; 2],
    pub colors: Colors,
    /// It goes to a video file of its own and not into the picture.
    pub own_track: bool,
    /// The keys, or why the file with them cannot be used.
    pub layout: Result<Arc<Layout>, String>,
}

impl InputOverlay {
    /// The keys and colors for a clip that is saved while the setting is
    /// `now`. It can have been turned off since the clip was recorded.
    pub fn look(now: Option<&Self>) -> (Arc<Layout>, Colors) {
        let known = now.and_then(|overlay| Some((overlay.layout.as_ref().ok()?.clone(), overlay.colors)));
        known.unwrap_or_else(|| (Arc::new(Layout::built_in()), Colors::STANDARD))
    }
}

/// What makes the small copy of a clip.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Encoder {
    /// x264. Looks better at the same size.
    Cpu,
    /// NVENC. Faster, and leaves the processor to the game.
    Gpu,
}

impl Encoder {
    pub const ALL: [Self; 2] = [Self::Cpu, Self::Gpu];

    /// The name in the config file.
    pub fn key(self) -> &'static str {
        match self {
            Encoder::Cpu => "cpu",
            Encoder::Gpu => "gpu",
        }
    }
}

/// How near to the recorded phrase the sound of the microphone has to come.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Strictness {
    /// Fewer clips by mistake, and the phrase is missed more often.
    Strict,
    Normal,
    /// The phrase is missed less often, and more clips are saved by mistake.
    Loose,
}

impl Strictness {
    pub const ALL: [Self; 3] = [Self::Strict, Self::Normal, Self::Loose];

    /// The name in the config file.
    pub fn key(self) -> &'static str {
        match self {
            Strictness::Strict => "strict",
            Strictness::Normal => "normal",
            Strictness::Loose => "loose",
        }
    }

    /// As `voice::Listener::new` takes it.
    pub fn tolerance(self) -> f32 {
        match self {
            Strictness::Strict => 1.2,
            Strictness::Normal => crate::voice::TOLERANCE,
            Strictness::Loose => 1.8,
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// When to record: `games` for only while a game runs, `always` for all
    /// the time.
    pub record: String,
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
    /// Display to record when the whole screen is recorded, for example
    /// `HDMI-A-1`. Largest active one when unset or empty.
    pub monitor: Option<String>,
    /// Take the picture of a fullscreen game from the screen while Hyprland
    /// draws that window and nothing else, which costs the game less than a
    /// capture of the window. The window is captured whenever anything else
    /// is drawn, and all the time without this.
    #[cfg(not(windows))]
    pub fullscreen_from_screen: bool,
    /// Keep the picture of a fullscreen game on the screen also while a
    /// notification or a panel is shown over it. That is in the clip then,
    /// and the video does not stand still for a moment. Of use only with
    /// `fullscreen_from_screen`.
    pub notifications_in_clips: bool,
    /// The language of the settings panel: `system` for the one of the
    /// system, or a code such as `de`. A code that the program does not know
    /// gives English.
    pub language: String,
    /// Audio tracks of a clip, in this order. Any of `game`, `background`,
    /// `mic` and `discord`. Empty for clips without sound.
    pub audio_tracks: Vec<Track>,
    /// Key combination that saves a clip, for example `ALT+F10`. Empty for none.
    pub save_key: String,
    /// Key combination that opens the settings panel. Empty for none.
    pub overlay_key: String,
    /// Key combination that starts and stops a recording. Empty for none.
    pub record_key: String,
    /// Empty the buffer once a clip of all of it is saved, so that the next
    /// clip holds only what came after. The shorter clips never do that.
    pub clip_clears_buffer: bool,
    /// Key combination that saves the last `short_clip_secs` seconds. Empty
    /// for none.
    pub short_clip_key: String,
    pub short_clip_secs: u32,
    /// The same for a clip of another length.
    pub medium_clip_key: String,
    pub medium_clip_secs: u32,
    /// Key combination that saves the picture that is recorded at the moment.
    /// Empty for none.
    pub screenshot_key: String,
    /// Draw the keys and mouse buttons that are held into the video. The
    /// screen does not show them.
    pub input_overlay: bool,
    /// Where that drawing goes, across and down, from 0 for the left and top
    /// edge to 100 for the right and bottom edge.
    pub input_overlay_position: [u8; 2],
    /// Put it in a video file of its own beside the clip, on green, and leave
    /// the picture of the game as it is.
    pub input_overlay_own_track: bool,
    /// File with other keys than the usual ones: a layout of Renver, or a
    /// `keyboard.json` of NohBoard. In the folder of the config file unless it
    /// says otherwise. Empty for the usual keys. The panel does not show this:
    /// the file decides which keys are read.
    pub input_overlay_layout: String,
    /// Its colours: `standard` or `custom`.
    pub input_overlay_theme: Theme,
    /// The colours of `custom`, as [`Colors`] explains them.
    pub input_overlay_color_held: Color,
    pub input_overlay_color_held_letter: Color,
    pub input_overlay_color_idle: Color,
    pub input_overlay_color_letter: Color,
    pub input_overlay_color_mouse: Color,
    /// Make a small copy of every saved clip.
    pub compress: bool,
    /// Largest size of that copy in megabytes: one of `COMPRESS_SIZES`.
    pub compress_size_mb: u32,
    /// What encodes the copy: `cpu` or `gpu`.
    pub compress_encoder: Encoder,
    /// Keep the clip itself once its small copy is there. Without `compress`
    /// a clip is always kept.
    pub keep_original: bool,
    /// Save a clip when the microphone hears the phrase that was recorded in
    /// the settings panel. The microphone is used for this only while a
    /// recording runs.
    pub voice_clip: bool,
    /// How near to that phrase the sound has to come: `strict`, `normal` or
    /// `loose`.
    pub voice_clip_strictness: Strictness,
    /// The colours of the settings panel, the window for copies and Renver
    /// Clips: `normal` or `matugen`. Windows has only the normal ones.
    pub theme: Scheme,
    /// Programs that count as games although they are not recognised as one:
    /// file names such as `osu!.exe`, or full paths.
    #[cfg(windows)]
    pub games: Vec<String>,
    /// Programs that never count as games, named the same way.
    #[cfg(windows)]
    pub not_games: Vec<String>,
}

/// The sizes a small copy can be made for: the upload limits of Discord.
pub const COMPRESS_SIZES: [u32; 3] = [10, 50, 500];

/// Limits of `duration_secs`, which are those of the shorter clips too, and of
/// `bitrate_mbps`.
pub const MIN_SECS: u32 = 5;
pub const MAX_SECS: u32 = 300;
pub const MAX_BITRATE: u32 = 300;

pub const CODECS: [&str; 3] = ["h264", "hevc", "av1"];

/// The values of `record`: only while a game runs, or all the time.
pub const RECORD_MODES: [&str; 2] = ["games", "always"];

/// Which of the panel's settings a write to the config file covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// When to record, and nothing else.
    Mode,
    /// The settings a running recording takes as it goes: the buffer length,
    /// the two hotkeys, the input overlay, the small copies and the spoken
    /// phrase. Every other key of the file is left alone.
    InPlace,
    /// Every setting the panel edits.
    All,
}

#[cfg(not(windows))]
const SAVE_KEY: &str = "ALT+F10";
/// On desktops where ALT+F10 makes a window as large as the screen.
#[cfg(not(windows))]
const SAVE_KEY_BESIDE_MAXIMIZE: &str = "CTRL+F10";
#[cfg(not(windows))]
const OVERLAY_KEY: &str = "ALT+Z";
#[cfg(not(windows))]
const RECORD_KEY: &str = "ALT+F9";
/// On the same desktops, some of which take ALT+F9 to hide a window.
#[cfg(not(windows))]
const RECORD_KEY_BESIDE_MAXIMIZE: &str = "CTRL+F9";
#[cfg(not(windows))]
const SCREENSHOT_KEY: &str = "ALT+F8";
/// On the same desktops, which take ALT+F8 to resize a window.
#[cfg(not(windows))]
const SCREENSHOT_KEY_BESIDE_MAXIMIZE: &str = "CTRL+F8";
// NVIDIA's overlay takes ALT+F10 and ALT+Z on Windows.
#[cfg(windows)]
const SAVE_KEY: &str = "CTRL+F10";
#[cfg(windows)]
const OVERLAY_KEY: &str = "CTRL+F9";
#[cfg(windows)]
const RECORD_KEY: &str = "CTRL+F11";
#[cfg(windows)]
const SCREENSHOT_KEY: &str = "CTRL+F8";

/// The save key for the desktop that `XDG_CURRENT_DESKTOP` names.
#[cfg(not(windows))]
fn save_key_on(desktop: &str) -> &'static str {
    const MAXIMIZE: [&str; 6] = ["GNOME", "X-CINNAMON", "CINNAMON", "MATE", "XFCE", "UNITY"];
    let maximizes = desktop.split(':').any(|name| MAXIMIZE.contains(&name.to_ascii_uppercase().as_str()));
    if maximizes { SAVE_KEY_BESIDE_MAXIMIZE } else { SAVE_KEY }
}

#[cfg(not(windows))]
fn default_save_key() -> String {
    save_key_on(&std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()).to_string()
}

/// The record key for the desktop, beside the save key.
#[cfg(not(windows))]
fn default_record_key() -> String {
    if default_save_key() == SAVE_KEY { RECORD_KEY } else { RECORD_KEY_BESIDE_MAXIMIZE }.to_string()
}

#[cfg(windows)]
fn default_record_key() -> String {
    RECORD_KEY.to_string()
}

#[cfg(not(windows))]
fn default_screenshot_key() -> String {
    if default_save_key() == SAVE_KEY { SCREENSHOT_KEY } else { SCREENSHOT_KEY_BESIDE_MAXIMIZE }.to_string()
}

#[cfg(windows)]
fn default_screenshot_key() -> String {
    SCREENSHOT_KEY.to_string()
}

#[cfg(windows)]
fn default_save_key() -> String {
    SAVE_KEY.to_string()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            record: "games".to_string(),
            duration_secs: 300,
            fps: 60,
            bitrate_mbps: 20,
            codec: "h264".to_string(),
            output_dir: "~/Videos/clips".to_string(),
            monitor: None,
            #[cfg(not(windows))]
            fullscreen_from_screen: true,
            notifications_in_clips: false,
            language: "system".to_string(),
            // The microphone is recorded only when the user asks for it.
            audio_tracks: vec![Track::Game, Track::Background],
            save_key: default_save_key(),
            overlay_key: OVERLAY_KEY.to_string(),
            record_key: default_record_key(),
            clip_clears_buffer: true,
            short_clip_key: String::new(),
            short_clip_secs: 30,
            medium_clip_key: String::new(),
            medium_clip_secs: 60,
            screenshot_key: default_screenshot_key(),
            input_overlay: false,
            input_overlay_position: [2, 97],
            input_overlay_own_track: false,
            input_overlay_layout: String::new(),
            input_overlay_theme: Theme::Standard,
            input_overlay_color_held: PINK,
            input_overlay_color_held_letter: BLACK,
            input_overlay_color_idle: GREY,
            input_overlay_color_letter: WHITE,
            input_overlay_color_mouse: PINK,
            compress: false,
            compress_size_mb: 10,
            compress_encoder: Encoder::Cpu,
            keep_original: true,
            voice_clip: false,
            voice_clip_strictness: Strictness::Normal,
            theme: Scheme::Normal,
            #[cfg(windows)]
            games: Vec::new(),
            #[cfg(windows)]
            not_games: Vec::new(),
        }
    }
}

#[cfg(not(windows))]
pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

#[cfg(windows)]
pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default())
}

/// The folder that the XDG setting `variable` names, else `fallback` in the
/// home folder.
#[cfg(not(windows))]
pub fn xdg_dir(variable: &str, fallback: &str) -> PathBuf {
    std::env::var_os(variable).filter(|dir| !dir.is_empty()).map_or_else(|| home().join(fallback), PathBuf::from)
}

/// Writes `text` to `path` and creates its folder if there is none. The text is
/// written beside the file and renamed, so a reader never sees half of it.
pub fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut partial = path.as_os_str().to_owned();
    partial.push(".partial");
    std::fs::write(&partial, text)?;
    std::fs::rename(&partial, path)
}

impl Config {
    #[cfg(not(windows))]
    pub fn path() -> PathBuf {
        xdg_dir("XDG_CONFIG_HOME", ".config").join("nvr/config.toml")
    }

    /// `%APPDATA%\Renver\config.toml`.
    #[cfg(windows)]
    pub fn path() -> PathBuf {
        PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Renver").join("config.toml")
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
        let mut config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        config.monitor = config.monitor.filter(|name| !name.is_empty());
        if !RECORD_MODES.contains(&config.record.as_str()) {
            return Err(format!("record must be games or always, not {}", config.record));
        }
        for (name, secs) in [("duration_secs", config.duration_secs), ("short_clip_secs", config.short_clip_secs), ("medium_clip_secs", config.medium_clip_secs)] {
            if !(MIN_SECS..=MAX_SECS).contains(&secs) {
                return Err(format!("{name} must be between {MIN_SECS} and {MAX_SECS}, not {secs}"));
            }
        }
        if !(1..=240).contains(&config.fps) {
            return Err(format!("fps must be between 1 and 240, not {}", config.fps));
        }
        if !(1..=MAX_BITRATE).contains(&config.bitrate_mbps) {
            return Err(format!("bitrate_mbps must be between 1 and {MAX_BITRATE}, not {}", config.bitrate_mbps));
        }
        if !CODECS.contains(&config.codec.as_str()) {
            return Err(format!("codec must be h264, hevc or av1, not {}", config.codec));
        }
        for (index, track) in config.audio_tracks.iter().enumerate() {
            if config.audio_tracks[..index].contains(track) {
                return Err(format!("audio_tracks lists {} twice", track.key()));
            }
        }
        if let Some(position) = config.input_overlay_position.iter().find(|position| **position > 100) {
            return Err(format!("input_overlay_position must hold numbers between 0 and 100, not {position}"));
        }
        if !COMPRESS_SIZES.contains(&config.compress_size_mb) {
            return Err(format!("compress_size_mb must be 10, 50 or 500, not {}", config.compress_size_mb));
        }
        for action in Action::ALL {
            let (name, keys) = config.key_setting(action);
            Combo::parse(keys).map_err(|e| format!("{name}: {e}"))?;
        }
        if config.key(Action::Save).is_some() && Combo::parse(&config.save_key) == Combo::parse(&config.overlay_key) {
            return Err(format!("save_key and overlay_key are both {}", config.save_key));
        }
        Ok(config)
    }

    /// The setting that holds the combination of `action`: its name and its
    /// value.
    fn key_setting(&self, action: Action) -> (&'static str, &str) {
        match action {
            Action::Save => ("save_key", &self.save_key),
            Action::Overlay => ("overlay_key", &self.overlay_key),
            Action::Record => ("record_key", &self.record_key),
            Action::SaveShort => ("short_clip_key", &self.short_clip_key),
            Action::SaveMedium => ("medium_clip_key", &self.medium_clip_key),
            Action::Screenshot => ("screenshot_key", &self.screenshot_key),
        }
    }

    /// The combination of `action`, if one is set. One that an earlier action
    /// has gives way: a usual one must not take the keys that somebody set for
    /// something else before there was that action.
    pub fn key(&self, action: Action) -> Option<Combo> {
        let combo = |action| Combo::parse(self.key_setting(action).1).ok().flatten();
        let mut earlier = Action::ALL.into_iter().take_while(|other| *other != action);
        combo(action).filter(|keys| !earlier.any(|other| combo(other).as_ref() == Some(keys)))
    }

    /// The combinations in the order of `Action::ALL`.
    pub fn keys(&self) -> [Option<Combo>; Action::COUNT] {
        Action::ALL.map(|action| self.key(action))
    }

    /// Sets the combination of `action`, or none.
    pub fn set_key(&mut self, action: Action, combo: Option<&Combo>) {
        *self.key_mut(action) = combo.map(Combo::to_string).unwrap_or_default();
    }

    fn key_mut(&mut self, action: Action) -> &mut String {
        match action {
            Action::Save => &mut self.save_key,
            Action::Overlay => &mut self.overlay_key,
            Action::Record => &mut self.record_key,
            Action::SaveShort => &mut self.short_clip_key,
            Action::SaveMedium => &mut self.medium_clip_key,
            Action::Screenshot => &mut self.screenshot_key,
        }
    }

    /// The seconds that `clip` holds. `None` for all of the buffer.
    pub fn clip_secs(&self, clip: Clip) -> Option<u32> {
        match clip {
            Clip::Whole => None,
            Clip::Short => Some(self.short_clip_secs),
            Clip::Medium => Some(self.medium_clip_secs),
        }
    }

    /// Whether the buffer is emptied once `clip` is saved.
    pub fn clears_buffer(&self, clip: Clip) -> bool {
        clip == Clip::Whole && self.clip_clears_buffer
    }

    /// The input overlay, if it is on.
    pub fn input_overlay(&self) -> Option<InputOverlay> {
        self.input_overlay.then(|| {
            let layout = self.layout();
            let colors = self.colors(layout.as_ref().map_or(Colors::STANDARD, |layout| layout.colors));
            InputOverlay { position: self.input_overlay_position, colors, own_track: self.input_overlay_own_track, layout: layout.map(Arc::new) }
        })
    }

    /// The keys of the input overlay, read from their file if there is one.
    pub fn layout(&self) -> Result<Layout, String> {
        let file = self.input_overlay_layout.as_str();
        if file.is_empty() {
            return Ok(Layout::built_in());
        }
        // A path that starts at the root replaces the folder.
        Layout::read(&match file.strip_prefix("~/") {
            Some(rest) => home().join(rest),
            None => Self::path().with_file_name("").join(file),
        })
    }

    /// The colours of the chosen theme, where `standard` are those of the
    /// layout.
    pub fn colors(&self, standard: Colors) -> Colors {
        match self.input_overlay_theme {
            Theme::Standard => standard,
            Theme::Custom => Colors {
                held: self.input_overlay_color_held,
                held_letter: self.input_overlay_color_held_letter,
                idle: self.input_overlay_color_idle,
                letter: self.input_overlay_color_letter,
                mouse: self.input_overlay_color_mouse,
                wheel: LINE,
            },
        }
    }

    /// True when `record` asks for recording all the time.
    pub fn always(&self) -> bool {
        self.record == "always"
    }

    /// True when a recording that runs with `self` has to start again to run
    /// with `new`. The buffer length, the output folder, the
    /// input overlay and the small copies change in place.
    pub fn needs_restart(&self, new: &Config) -> bool {
        self.clone().with_recording_of(new) != *self
    }

    /// `self` with the settings that restart a recording taken from `other`:
    /// what `self` asks for that a recording running with `other`
    /// can take without starting again.
    pub fn with_recording_of(mut self, other: &Config) -> Config {
        (self.fps, self.bitrate_mbps) = (other.fps, other.bitrate_mbps);
        (self.codec, self.monitor, self.audio_tracks) = (other.codec.clone(), other.monitor.clone(), other.audio_tracks.clone());
        #[cfg(not(windows))]
        {
            self.fullscreen_from_screen = other.fullscreen_from_screen;
        }
        self
    }

    /// The settings the panel edits, as config-file keys with their values
    /// and the narrowest scope that covers them.
    fn panel_values(&self) -> [(&'static str, Value, Scope); 34] {
        [
            ("record", Value::from(self.record.as_str()), Scope::Mode),
            ("duration_secs", Value::from(self.duration_secs as i64), Scope::InPlace),
            ("fps", Value::from(self.fps as i64), Scope::All),
            ("bitrate_mbps", Value::from(self.bitrate_mbps as i64), Scope::All),
            ("codec", Value::from(self.codec.as_str()), Scope::All),
            ("monitor", Value::from(self.monitor.as_deref().unwrap_or_default()), Scope::All),
            ("audio_tracks", Value::Array(self.audio_tracks.iter().map(|track| track.key()).collect()), Scope::All),
            ("save_key", Value::from(self.save_key.as_str()), Scope::InPlace),
            ("overlay_key", Value::from(self.overlay_key.as_str()), Scope::InPlace),
            ("record_key", Value::from(self.record_key.as_str()), Scope::InPlace),
            ("clip_clears_buffer", Value::from(self.clip_clears_buffer), Scope::InPlace),
            ("short_clip_key", Value::from(self.short_clip_key.as_str()), Scope::InPlace),
            ("short_clip_secs", Value::from(self.short_clip_secs as i64), Scope::InPlace),
            ("medium_clip_key", Value::from(self.medium_clip_key.as_str()), Scope::InPlace),
            ("medium_clip_secs", Value::from(self.medium_clip_secs as i64), Scope::InPlace),
            ("screenshot_key", Value::from(self.screenshot_key.as_str()), Scope::InPlace),
            ("input_overlay", Value::from(self.input_overlay), Scope::InPlace),
            ("input_overlay_position", Value::Array(self.input_overlay_position.iter().map(|position| *position as i64).collect()), Scope::InPlace),
            ("input_overlay_own_track", Value::from(self.input_overlay_own_track), Scope::InPlace),
            ("input_overlay_theme", Value::from(self.input_overlay_theme.key()), Scope::InPlace),
            ("input_overlay_color_held", Value::from(self.input_overlay_color_held.to_string()), Scope::InPlace),
            ("input_overlay_color_held_letter", Value::from(self.input_overlay_color_held_letter.to_string()), Scope::InPlace),
            ("input_overlay_color_idle", Value::from(self.input_overlay_color_idle.to_string()), Scope::InPlace),
            ("input_overlay_color_letter", Value::from(self.input_overlay_color_letter.to_string()), Scope::InPlace),
            ("input_overlay_color_mouse", Value::from(self.input_overlay_color_mouse.to_string()), Scope::InPlace),
            ("compress", Value::from(self.compress), Scope::InPlace),
            ("compress_size_mb", Value::from(self.compress_size_mb as i64), Scope::InPlace),
            ("compress_encoder", Value::from(self.compress_encoder.key()), Scope::InPlace),
            ("keep_original", Value::from(self.keep_original), Scope::InPlace),
            ("voice_clip", Value::from(self.voice_clip), Scope::InPlace),
            ("voice_clip_strictness", Value::from(self.voice_clip_strictness.key()), Scope::InPlace),
            ("notifications_in_clips", Value::from(self.notifications_in_clips), Scope::InPlace),
            ("language", Value::from(self.language.as_str()), Scope::InPlace),
            ("theme", Value::from(self.theme.key()), Scope::InPlace),
        ]
    }

    /// Returns the config file `text` with the panel's settings in `scope`
    /// changed to those of `self`. Comments, order and every other key stay
    /// as they are, and a key the file leaves out is added only once it
    /// differs from the default.
    pub fn merged_into(&self, text: &str, scope: Scope) -> Result<String, String> {
        let old = Self::parse(text)?;
        let mut document: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| e.to_string())?;
        for ((key, new, covered_by), (_, was, _)) in self.panel_values().into_iter().zip(old.panel_values()) {
            if (scope != Scope::All && scope != covered_by) || new.to_string() == was.to_string() {
                continue;
            }
            match document.get_mut(key).and_then(Item::as_value_mut) {
                Some(value) => {
                    let decor = value.decor().clone();
                    *value = new;
                    *value.decor_mut() = decor;
                }
                None => document[key] = Item::Value(new),
            }
        }
        let merged = document.to_string();
        let mut expected = old;
        if scope != Scope::InPlace {
            expected.record = self.record.clone();
        }
        if scope != Scope::Mode {
            expected.duration_secs = self.duration_secs;
            (expected.input_overlay, expected.input_overlay_position, expected.input_overlay_theme) = (self.input_overlay, self.input_overlay_position, self.input_overlay_theme);
            (expected.input_overlay_color_held, expected.input_overlay_color_held_letter) = (self.input_overlay_color_held, self.input_overlay_color_held_letter);
            (expected.input_overlay_color_idle, expected.input_overlay_color_letter) = (self.input_overlay_color_idle, self.input_overlay_color_letter);
            for action in Action::ALL {
                *expected.key_mut(action) = self.key_setting(action).1.to_string();
            }
            expected.clip_clears_buffer = self.clip_clears_buffer;
            (expected.short_clip_secs, expected.medium_clip_secs) = (self.short_clip_secs, self.medium_clip_secs);
            expected.input_overlay_own_track = self.input_overlay_own_track;
            expected.input_overlay_color_mouse = self.input_overlay_color_mouse;
            (expected.compress, expected.compress_size_mb) = (self.compress, self.compress_size_mb);
            (expected.compress_encoder, expected.keep_original) = (self.compress_encoder, self.keep_original);
            (expected.voice_clip, expected.voice_clip_strictness) = (self.voice_clip, self.voice_clip_strictness);
            expected.notifications_in_clips = self.notifications_in_clips;
            expected.language = self.language.clone();
            expected.theme = self.theme;
        }
        if scope == Scope::All {
            (expected.fps, expected.bitrate_mbps) = (self.fps, self.bitrate_mbps);
            (expected.codec, expected.monitor, expected.audio_tracks) = (self.codec.clone(), self.monitor.clone(), self.audio_tracks.clone());
        }
        match Self::parse(&merged) {
            Ok(written) if written == expected => Ok(merged),
            Ok(_) => Err("the settings did not survive being written".to_string()),
            Err(error) => Err(error),
        }
    }

    /// Writes the panel's settings in `scope` into the config file, creating
    /// it when it is missing. A symlinked config file stays a symlink.
    pub fn save(&self, scope: Scope) -> Result<(), String> {
        let path = Self::path();
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        let failed = |e: std::io::Error| format!("{}: {e}", path.display());
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(failed(e)),
        };
        let merged = self.merged_into(&text, scope).map_err(|e| format!("{}: {e}", path.display()))?;
        if merged == text {
            return Ok(());
        }
        write_whole(&path, &merged).map_err(failed)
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
    fn the_usual_record_key_gives_way_to_keys_set_before_it() {
        let taken = default_record_key();
        assert_eq!(Config::default().key(Action::Record).unwrap().to_string(), taken);
        assert_eq!(Config::parse(&format!("save_key = \"{taken}\"")).unwrap().key(Action::Record), None);
        assert_eq!(Config::parse(&format!("overlay_key = \"{taken}\"")).unwrap().key(Action::Record), None);
        assert!(Config::parse("record_key = \"HYPER+Z\"").unwrap_err().starts_with("record_key: "));
        assert_eq!(Config::parse("record_key = \"\"").unwrap().key(Action::Record), None);
    }

    #[test]
    fn the_usual_screenshot_key_gives_way_to_a_shorter_clip() {
        let usual = Config::default().key(Action::Screenshot).unwrap().to_string();
        let config = Config::parse(&format!("short_clip_key = \"{usual}\"")).unwrap();
        assert_eq!((config.key(Action::SaveShort).unwrap().to_string(), config.key(Action::Screenshot)), (usual, None));
        for name in ["short_clip_key", "medium_clip_key", "screenshot_key"] {
            assert!(Config::parse(&format!("{name} = \"HYPER+Z\"")).unwrap_err().starts_with(&format!("{name}: ")));
        }
    }

    #[test]
    fn a_whole_clip_clears_the_buffer_and_a_shorter_one_never_does() {
        let config = Config::default();
        assert_eq!([Clip::Whole, Clip::Short, Clip::Medium].map(|clip| config.clears_buffer(clip)), [true, false, false]);
        assert_eq!([Clip::Whole, Clip::Short, Clip::Medium].map(|clip| config.clip_secs(clip)), [None, Some(30), Some(60)]);
        assert!(!Config::parse("clip_clears_buffer = false").unwrap().clears_buffer(Clip::Whole));
    }

    #[test]
    fn the_shorter_clips_have_no_key_until_asked_for_and_change_in_place() {
        let config = Config::default();
        assert_eq!((config.key(Action::SaveShort), config.key(Action::SaveMedium)), (None, None));
        assert!(Config::parse("short_clip_secs = 4").unwrap_err().starts_with("short_clip_secs must be between 5 and 300"));
        assert!(Config::parse("medium_clip_secs = 301").unwrap_err().starts_with("medium_clip_secs"));
        let on = Config { clip_clears_buffer: false, short_clip_key: "ALT+F7".to_string(), short_clip_secs: 15, medium_clip_key: "ALT+F6".to_string(), medium_clip_secs: 90, screenshot_key: String::new(), ..config.clone() };
        assert!(!config.needs_restart(&on));
        let written = on.merged_into("# mine\nfps = 30\n", Scope::InPlace).unwrap();
        assert_eq!(written, "# mine\nfps = 30\nclip_clears_buffer = false\nshort_clip_key = \"ALT+F7\"\nshort_clip_secs = 15\nmedium_clip_key = \"ALT+F6\"\nmedium_clip_secs = 90\nscreenshot_key = \"\"\n");
        // A file for a version from before them stays one.
        assert_eq!(config.merged_into("fps = 30\n", Scope::InPlace).unwrap(), "fps = 30\n");
    }

    #[test]
    fn the_language_is_written_once_it_is_chosen() {
        assert_eq!(Config::default().language, "system");
        assert_eq!(Config::default().merged_into("", Scope::InPlace).unwrap(), "");
        assert_eq!(Config { language: "de".to_string(), ..Config::default() }.merged_into("", Scope::InPlace).unwrap(), "language = \"de\"\n");
        assert!(Config::parse("language = \"xx\"").is_ok());
        assert!(Config::parse("language = 5").is_err());
    }

    #[test]
    fn keys_written_by_hand_in_another_form_survive_a_write() {
        let text = "save_key = \"ctrl + f7\"\n";
        let config = Config { duration_secs: 30, ..Config::parse(text).unwrap() };
        assert_eq!(config.merged_into(text, Scope::InPlace).unwrap(), "save_key = \"ctrl + f7\"\nduration_secs = 30\n");
    }

    #[cfg(not(windows))]
    #[test]
    fn the_save_key_keeps_off_the_one_that_maximizes_windows() {
        assert_eq!(["Hyprland", "KDE", "", "ubuntu:GNOME", "X-Cinnamon"].map(save_key_on), ["ALT+F10", "ALT+F10", "ALT+F10", "CTRL+F10", "CTRL+F10"]);
    }

    #[test]
    fn empty_file_gives_defaults() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[cfg(not(windows))]
    #[test]
    fn a_fullscreen_game_comes_from_the_screen_unless_the_file_says_no() {
        assert!(Config::parse("").unwrap().fullscreen_from_screen);
        assert!(!Config::parse("fullscreen_from_screen = false").unwrap().fullscreen_from_screen);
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
    fn the_discord_track_is_off_unless_the_file_names_it() {
        assert!(!Config::default().audio_tracks.contains(&Track::Discord));
        let config = Config::parse(r#"audio_tracks = ["discord", "game", "background"]"#).unwrap();
        assert_eq!(config.audio_tracks, [Track::Discord, Track::Game, Track::Background]);
        assert_eq!((Track::Discord.key(), Track::Discord.title()), ("discord", "Discord"));
        let written = config.merged_into("", Scope::All).unwrap();
        assert_eq!(written, "audio_tracks = [\"discord\", \"game\", \"background\"]\n");
        assert_eq!(Config::parse(&written).unwrap(), config);
    }

    #[test]
    fn unknown_and_repeated_audio_tracks_are_rejected() {
        assert!(Config::parse(r#"audio_tracks = ["desktop"]"#).is_err());
        assert!(Config::parse(r#"audio_tracks = ["game", "mic", "game"]"#).is_err());
        assert!(Config::parse(r#"audio_tracks = ["Discord"]"#).is_err());
        assert!(Config::parse(r#"audio_tracks = ["discord-canary"]"#).is_err());
        assert_eq!(Config::parse(r#"audio_tracks = ["discord", "mic", "discord"]"#).unwrap_err(), "audio_tracks lists discord twice");
    }

    #[test]
    fn unknown_keys_and_codecs_are_rejected() {
        assert!(Config::parse("duraton_secs = 30").is_err());
        assert!(Config::parse("codec = \"vp9\"").is_err());
    }

    #[test]
    fn record_is_games_unless_the_file_says_always() {
        assert_eq!(Config::default().record, "games");
        assert!(!Config::parse("").unwrap().always());
        assert!(!Config::parse("record = \"games\"").unwrap().always());
        assert!(Config::parse("record = \"always\"").unwrap().always());
        assert_eq!(Config::parse("record = \"desktop\"").unwrap_err(), "record must be games or always, not desktop");
        assert!(Config::parse("record = \"Always\"").is_err());
        assert!(Config::parse("record = true").is_err());
    }

    #[test]
    fn hotkeys_have_defaults_and_may_be_empty() {
        let config = Config::default();
        // On Linux the save key depends on the desktop that the test runs on.
        let save_key = default_save_key();
        let expected = if cfg!(windows) { ["CTRL+F10", "CTRL+F9"] } else { [save_key.as_ref(), "ALT+Z"] };
        assert_eq!([config.key(Action::Save).unwrap().to_string(), config.key(Action::Overlay).unwrap().to_string()], expected);
        let config = Config::parse("save_key = \"\"\noverlay_key = \"ctrl + shift + f9\"").unwrap();
        assert_eq!(config.key(Action::Save), None);
        assert_eq!(config.key(Action::Overlay).unwrap().to_string(), "CTRL+SHIFT+F9");
    }

    #[test]
    fn compressing_is_off_until_asked_for_and_changes_in_place() {
        let config = Config::default();
        assert_eq!((config.compress, config.compress_size_mb, config.compress_encoder, config.keep_original), (false, 10, Encoder::Cpu, true));
        assert_eq!(Config::parse("compress_encoder = \"gpu\"").unwrap().compress_encoder, Encoder::Gpu);
        assert!(Config::parse("compress_encoder = \"tpu\"").is_err());
        assert!(Config::parse("compress_size_mb = 25").unwrap_err().starts_with("compress_size_mb"));
        let on = Config { compress: true, compress_size_mb: 50, compress_encoder: Encoder::Gpu, keep_original: false, ..config.clone() };
        assert!(!config.needs_restart(&on));
        let written = on.merged_into("# mine\nfps = 30\n", Scope::InPlace).unwrap();
        assert_eq!(written, "# mine\nfps = 30\ncompress = true\ncompress_size_mb = 50\ncompress_encoder = \"gpu\"\nkeep_original = false\n");
        assert!(!config.merged_into("fps = 30\n", Scope::All).unwrap().contains("compress"));
    }

    #[test]
    fn the_spoken_phrase_is_off_until_asked_for_and_changes_in_place() {
        let config = Config::default();
        assert_eq!((config.voice_clip, config.voice_clip_strictness), (false, Strictness::Normal));
        assert_eq!(Config::parse("voice_clip_strictness = \"strict\"").unwrap().voice_clip_strictness, Strictness::Strict);
        assert!(Config::parse("voice_clip_strictness = \"deaf\"").is_err());
        assert!(Strictness::Strict.tolerance() < Strictness::Normal.tolerance() && Strictness::Normal.tolerance() < Strictness::Loose.tolerance());
        let on = Config { voice_clip: true, voice_clip_strictness: Strictness::Loose, ..config.clone() };
        assert!(!config.needs_restart(&on));
        let written = on.merged_into("# mine\nfps = 30\n", Scope::InPlace).unwrap();
        assert_eq!(written, "# mine\nfps = 30\nvoice_clip = true\nvoice_clip_strictness = \"loose\"\n");
        // A file for a version from before the phrase stays one.
        assert!(!config.merged_into("fps = 30\n", Scope::All).unwrap().contains("voice"));
    }

    #[test]
    fn the_theme_of_the_windows_is_normal_until_it_is_changed() {
        let config = Config::parse("fps = 30").unwrap();
        assert_eq!(config.theme, Scheme::Normal);
        let matugen = Config { theme: Scheme::Matugen, ..config.clone() };
        assert!(!config.needs_restart(&matugen));
        let written = matugen.merged_into("fps = 30 # mine\n", Scope::InPlace).unwrap();
        assert_eq!(written, "fps = 30 # mine\ntheme = \"matugen\"\n");
        assert_eq!(Config::parse(&written).unwrap(), matugen);
        assert!(Config::parse("theme = \"neon\"").is_err());
    }

    #[test]
    fn the_input_overlay_is_off_until_asked_for_and_changes_in_place() {
        let config = Config::default();
        assert_eq!(config.input_overlay(), None);
        assert_eq!(Config::parse("input_overlay = true").unwrap().input_overlay(), Some(InputOverlay { position: [2, 97], colors: Colors::STANDARD, own_track: false, layout: Ok(Arc::new(Layout::built_in())) }));
        assert!(Config::parse("input_overlay_theme = \"neon\"").is_err());
        assert!(Config::parse("input_overlay_position = [0, 101]").unwrap_err().starts_with("input_overlay_position"));
        let on = Config { input_overlay: true, input_overlay_position: [50, 0], input_overlay_theme: Theme::Custom, ..config.clone() };
        assert!(!config.needs_restart(&on));
        let written = on.merged_into("# mine\nfps = 30\n", Scope::InPlace).unwrap();
        assert_eq!(written, "# mine\nfps = 30\ninput_overlay = true\ninput_overlay_position = [50, 0]\ninput_overlay_theme = \"custom\"\n");
        // Nothing about it is written while it is off and was never named.
        assert!(!config.merged_into("fps = 30\n", Scope::All).unwrap().contains("input_overlay"));
    }

    #[test]
    fn the_colours_of_the_input_overlay_are_those_of_the_file() {
        let config = Config::parse("input_overlay_theme = \"custom\"\ninput_overlay_color_held = \"#00FF7f\" # green").unwrap();
        assert_eq!((config.colors(Colors::STANDARD).held, config.colors(Colors::STANDARD).mouse), (Color(0x00ff7f), PINK));
        assert_eq!(Config { input_overlay_theme: Theme::Standard, ..config.clone() }.colors(Colors::STANDARD), Colors::STANDARD);
        for wrong in ["green", "#0f0", "#00ff7g", "00ff7f", "#+0ff7f"] {
            let error = Config::parse(&format!("input_overlay_color_idle = \"{wrong}\"")).unwrap_err();
            assert!(error.contains("a color is written like"), "{error}");
        }
        let blue = Config { input_overlay_color_held: Color(0x0000ff), ..config };
        let written = blue.merged_into("input_overlay_theme = \"custom\"\ninput_overlay_color_held = \"#00FF7f\" # mine\n", Scope::InPlace).unwrap();
        assert_eq!(written, "input_overlay_theme = \"custom\"\ninput_overlay_color_held = \"#0000ff\" # mine\n");
    }

    #[test]
    fn bad_and_duplicate_hotkeys_are_rejected() {
        assert!(Config::parse("save_key = \"ALT+NoSuchKey\"").unwrap_err().starts_with("save_key: "));
        assert!(Config::parse("overlay_key = \"HYPER+Z\"").unwrap_err().starts_with("overlay_key: "));
        assert!(Config::parse(&format!("save_key = \"{OVERLAY_KEY}\"")).is_err());
        assert!(Config::parse("save_key = \"\"\noverlay_key = \"\"").is_ok());
    }

    #[test]
    fn only_encoder_and_capture_settings_need_a_restart() {
        let base = Config::default();
        let same = |change: fn(&mut Config)| {
            let mut new = Config::default();
            change(&mut new);
            !base.needs_restart(&new)
        };
        assert!(same(|_| {}));
        assert!(same(|c| c.duration_secs = 30));
        assert!(same(|c| c.record = "always".to_string()));
        assert!(same(|c| c.output_dir = "/tmp/clips".to_string()));
        assert!(same(|c| c.save_key = "CTRL+F9".to_string()));
        assert!(same(|c| c.overlay_key = String::new()));
        assert!(!same(|c| c.fps = 30));
        assert!(!same(|c| c.bitrate_mbps = 50));
        assert!(!same(|c| c.codec = "hevc".to_string()));
        assert!(!same(|c| c.monitor = Some("DP-1".to_string())));
        #[cfg(not(windows))]
        assert!(!same(|c| c.fullscreen_from_screen = false));
        assert!(!same(|c| c.audio_tracks.push(Track::Mic)));
    }

    #[test]
    fn written_settings_read_back_the_same() {
        let config = Config {
            record: "always".to_string(),
            duration_secs: 45,
            fps: 144,
            bitrate_mbps: 35,
            codec: "hevc".to_string(),
            audio_tracks: vec![Track::Mic, Track::Game],
            save_key: "CTRL+SHIFT+F9".to_string(),
            overlay_key: String::new(),
            ..Config::default()
        };
        let text = config.merged_into("", Scope::All).unwrap();
        assert_eq!(Config::parse(&text).unwrap(), config);
        // Nothing changes when the same settings are written again.
        assert_eq!(config.merged_into(&text, Scope::All).unwrap(), text);
    }

    #[test]
    fn writing_keeps_comments_order_and_keys_the_panel_does_not_edit() {
        let text = "# My settings\nduration_secs = 120 # two minutes\n\n# where clips go\noutput_dir = \"/mnt/clips\"\nmonitor = \"DP-1\"\naudio_tracks = [\"game\"]\n";
        let mut config = Config::parse(text).unwrap();
        config.duration_secs = 30;
        config.audio_tracks.push(Track::Mic);
        config.overlay_key = "SUPER+F2".to_string();
        let expected = "# My settings\nduration_secs = 30 # two minutes\n\n# where clips go\noutput_dir = \"/mnt/clips\"\nmonitor = \"DP-1\"\naudio_tracks = [\"game\", \"mic\"]\noverlay_key = \"SUPER+F2\"\n";
        assert_eq!(config.merged_into(text, Scope::All).unwrap(), expected);
    }

    #[test]
    fn writing_leaves_default_values_out_of_the_file() {
        let mut config = Config::default();
        assert_eq!(config.merged_into("", Scope::All).unwrap(), "");
        config.fps = 30;
        assert_eq!(config.merged_into("", Scope::All).unwrap(), "fps = 30\n");
    }

    #[test]
    fn an_in_place_write_leaves_the_recording_settings_of_the_file_alone() {
        let text = "fps = 120 # set by hand\nduration_secs = 120\ncodec = \"hevc\"\n";
        let config = Config { duration_secs: 30, fps: 60, bitrate_mbps: 50, audio_tracks: vec![Track::Mic], overlay_key: "SUPER+F2".to_string(), ..Config::default() };
        let written = config.merged_into(text, Scope::InPlace).unwrap();
        assert_eq!(written, "fps = 120 # set by hand\nduration_secs = 30\ncodec = \"hevc\"\noverlay_key = \"SUPER+F2\"\n");
        // The same settings written in full change the other keys too.
        let all = Config::parse(&config.merged_into(text, Scope::All).unwrap()).unwrap();
        assert_eq!((all.fps, all.bitrate_mbps, all.codec.as_str(), all.audio_tracks), (60, 50, "h264", vec![Track::Mic]));
    }

    #[test]
    fn a_write_of_the_mode_changes_record_and_no_other_key() {
        let text = "fps = 120 # set by hand\nduration_secs = 60\n";
        let asked = Config { record: "always".to_string(), duration_secs: 30, fps: 144, save_key: "CTRL+F8".to_string(), ..Config::default() };
        let written = asked.merged_into(text, Scope::Mode).unwrap();
        assert_eq!(written, "fps = 120 # set by hand\nduration_secs = 60\nrecord = \"always\"\n");
        // Back to the default: the key stays and says so.
        let games = Config { record: "games".to_string(), ..asked.clone() };
        assert_eq!(games.merged_into(&written, Scope::Mode).unwrap(), "fps = 120 # set by hand\nduration_secs = 60\nrecord = \"games\"\n");
        // A file that never named it does not get the default written.
        assert_eq!(games.merged_into(text, Scope::Mode).unwrap(), text);
        // An in-place write leaves the mode of the file alone, all of them do not.
        assert_eq!(Config::parse(&games.merged_into(&written, Scope::InPlace).unwrap()).unwrap().record, "always");
        assert_eq!(Config::parse(&games.merged_into(&written, Scope::All).unwrap()).unwrap().record, "games");
    }

    #[test]
    fn taking_the_recording_settings_of_a_running_config_needs_no_restart() {
        let running = Config::default();
        let asked = Config { duration_secs: 30, fps: 144, bitrate_mbps: 50, codec: "av1".to_string(), monitor: Some("DP-1".to_string()), audio_tracks: vec![Track::Mic], save_key: "CTRL+F9".to_string(), ..Config::default() };
        assert!(running.needs_restart(&asked));
        let held = asked.clone().with_recording_of(&running);
        assert!(!running.needs_restart(&held));
        // What changes in place is taken as asked.
        assert_eq!((held.duration_secs, held.save_key.as_str()), (30, "CTRL+F9"));
        assert_eq!(asked.with_recording_of(&running).with_recording_of(&held), held);
    }

    #[test]
    fn a_file_that_does_not_parse_is_not_overwritten() {
        assert!(Config::default().merged_into("duration_secs = ", Scope::All).is_err());
        assert!(Config::default().merged_into("duraton_secs = 30", Scope::InPlace).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_keeps_its_files_in_the_users_folders() {
        // SAFETY: no other test reads or writes these variables.
        unsafe {
            std::env::set_var("APPDATA", r"C:\Users\Zoë\AppData\Roaming");
            std::env::set_var("USERPROFILE", r"C:\Users\Zoë");
        }
        assert_eq!(Config::path(), PathBuf::from(r"C:\Users\Zoë\AppData\Roaming\Renver\config.toml"));
        assert_eq!(Config::default().output_dir(), PathBuf::from(r"C:\Users\Zoë\Videos\clips"));
    }

    #[cfg(windows)]
    #[test]
    fn games_can_be_added_and_excluded() {
        let config = Config::parse("games = [\"osu!.exe\"]\nnot_games = ['C:\\Tools\\x.exe']").unwrap();
        assert_eq!((config.games.len(), config.not_games.len()), (1, 1));
    }
}
