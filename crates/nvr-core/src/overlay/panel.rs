//! The settings panel itself: what it shows, where each control sits, and
//! what input does to the settings. Nothing here touches the display, the
//! config file or the daemon, so all of it runs in tests. Only a layout of the
//! input overlay is read, if the config names one.

use super::accent::Accent;
use super::canvas::{BLACK, Canvas, Color, Face, Fonts, GREY, LINE, Level, Line, Piece, PINK, Rect, Stencil, WHITE};
use super::surface::{Damage, Frame, Input, Key, KeyPress};
use crate::compress::good_secs;
use crate::config::{CODECS, COMPRESS_SIZES, Config, Encoder, MAX_BITRATE, MAX_SECS, MIN_SECS, RECORD_MODES, Scheme, Scope, Strictness, Theme, Track};
use crate::hotkeys::{Action, Clip};
use crate::inputs::layout::Layout;
use crate::inputs::picture;
use crate::keys::{Combo, Mods};
use crate::lang::{self, Lang, Text, Texts};
use crate::said::{self, Said};
use crate::voice::{Phrase, Refusal, Step, TAKES};
use std::borrow::Cow;

/// Width of the panel in its own units. One unit is one logical pixel unless
/// the screen is too small for the panel.
pub const WIDTH: f32 = 2.0 * PAD + 2.0 * SIDE + GUTTER;
/// Space between the panel's edge and its content.
const PAD: f32 = 36.0;
/// Width of each of the two sides the settings are split over. What a clip
/// is made of and the hotkeys are on the left. What is added to a clip, and
/// what happens to it afterwards, is on the right.
const SIDE: f32 = 468.0;
/// Space between the two sides.
const GUTTER: f32 = 52.0;
/// Left edge of the right side.
const RIGHT_SIDE: f32 = PAD + SIDE + GUTTER;
/// Height of a control.
const CONTROL: f32 = 32.0;
/// What the button of a list is wider than its text: the edges and the arrow.
const LIST_EDGES: f32 = 46.0;
/// Radius of the corners of an open list.
const LIST_CORNER: f32 = 18.0;
/// Distance from one row of controls to the next.
const ROW: f32 = 46.0;
/// Corner radius of the panel.
const CORNER: f32 = 28.0;
/// Least space between the panel and the edge of the screen.
const MARGIN: f32 = 16.0;
/// How dark the game behind the panel gets, from 0 to 1.
const DIM: f32 = 0.6;
/// Height of the horse beside the name.
const HORSE: f32 = 38.0;
/// Diameter of the slider's knob.
const KNOB: f32 = 20.0;
/// Where the middle of the knob sits at the shortest length, and how far it
/// travels from there. The knob stays between the margins at both ends.
const KNOB_START: f32 = PAD + KNOB / 2.0;
const KNOB_TRAVEL: f32 = SIDE - KNOB;

pub const STEP_SECS: u32 = 5;
/// Frame rates offered. The one in the config file is added when it is not
/// among them.
const FPS_CHOICES: [u32; 5] = [30, 60, 120, 144, 240];
/// Lengths of the shorter clips that the buttons beside them go through. The
/// config file takes any other too.
const CLIP_SECS: [u32; 13] = [MIN_SECS, 10, 15, 20, 30, 45, 60, 90, 120, 150, 180, 240, MAX_SECS];

/// Something the pointer can press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// Cancel every small copy.
    Cancel,
    Close,
    /// Index into `RECORD_MODES`.
    Record(usize),
    /// Index into `Info::displays`.
    Display(usize),
    /// Opens and closes the list of displays.
    Displays,
    /// The buffer length slider.
    Length,
    Fps(u32),
    /// Bitrate down (-1) or up (1).
    Bitrate(i32),
    /// Index into `CODECS`.
    Codec(usize),
    Track(Track),
    /// The input overlay off or on.
    Inputs(bool),
    /// The small screen that the input overlay is dragged on.
    Position,
    /// The colours of the input overlay.
    Theme(Theme),
    /// The colours of Renver's own windows.
    Scheme(Scheme),
    /// The input overlay in a video file of its own, or in the picture.
    OwnTrack(bool),
    /// One of the colours of the custom theme.
    Color(Shade, Color),
    /// Small copies of saved clips off or on.
    Compress(bool),
    /// Largest size of a small copy, in megabytes.
    Size(u32),
    /// What encodes the small copy.
    Encoder(Encoder),
    /// Keep the clip itself beside its small copy, or not.
    Original(bool),
    /// The phrase that saves a clip off or on.
    Voice(bool),
    Notifications(bool),
    /// Record that phrase, or stop recording it.
    Phrase,
    /// How near to the phrase the sound has to come.
    Strictness(Strictness),
    Key(Action),
    /// The length of a shorter clip down (-1) or up (1).
    ClipLength(Clip, i32),
    /// Empty the buffer after a clip of all of it, or keep it.
    Fresh(bool),
    /// Apply the staged settings: recording starts over.
    Apply,
    /// Drop the staged settings.
    Discard,
    /// Starts a recording to a file, or ends it.
    Film,
    Save,
    /// Capture the window below the panel until it closes, or stop that.
    Capture,
    /// Capture that window by itself the next time it opens, or stop that.
    Next,
    Report,
    /// Opens and closes the list of languages.
    Languages,
    /// A row of that list: the language of the system, then `Lang::ALL`.
    Language(usize),
    /// The page with more options, or back from it.
    More,
}

/// What a colour of the custom theme is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shade {
    Held,
    HeldLetter,
    Idle,
    Letter,
    Mouse,
}

impl Shade {
    pub const ALL: [Self; 5] = [Self::Held, Self::HeldLetter, Self::Idle, Self::Letter, Self::Mouse];

    fn label(self, texts: &Texts) -> &'static str {
        texts.get(match self {
            Self::Held => Text::HeldKey,
            Self::HeldLetter => Text::ItsLetter,
            Self::Idle => Text::OtherKeys,
            Self::Letter => Text::TheirLetters,
            Self::Mouse => Text::Mouse,
        })
    }

    fn of(self, config: &Config) -> Color {
        match self {
            Self::Held => config.input_overlay_color_held,
            Self::HeldLetter => config.input_overlay_color_held_letter,
            Self::Idle => config.input_overlay_color_idle,
            Self::Letter => config.input_overlay_color_letter,
            Self::Mouse => config.input_overlay_color_mouse,
        }
    }

    fn set(self, config: &mut Config, color: Color) {
        *match self {
            Self::Held => &mut config.input_overlay_color_held,
            Self::HeldLetter => &mut config.input_overlay_color_held_letter,
            Self::Idle => &mut config.input_overlay_color_idle,
            Self::Letter => &mut config.input_overlay_color_letter,
            Self::Mouse => &mut config.input_overlay_color_mouse,
        } = color;
    }
}

/// The colours that the panel offers. The config file takes any other too.
const PALETTE: [Color; 11] = [
    WHITE,
    GREY,
    BLACK,
    PINK,
    Color(0xe5484d),
    Color(0xf76b15),
    Color(0xffd60a),
    Color(0x30a46c),
    Color(0x00c2d7),
    Color(0x3e63dd),
    Color(0x8e4ec6),
];

/// A place the keyboard focus rests on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Cancel,
    Record,
    Display,
    Length,
    Fps,
    Bitrate,
    Codec,
    Track(Track),
    Inputs,
    Position,
    Theme,
    Scheme,
    OwnTrack,
    Color(Shade),
    Compress,
    Size,
    Encoder,
    Original,
    Voice,
    Notifications,
    Phrase,
    Strictness,
    Key(Action),
    ClipLength(Clip),
    Fresh,
    Apply,
    Discard,
    Film,
    Save,
    Capture,
    Next,
    Report,
    Language,
    More,
    Close,
}

/// The order Tab walks through. The two stops for staged settings are
/// skipped while nothing is staged, and `Record` while the mode is not the
/// panel's to change.
const STOPS: [Stop; 48] = [
    Stop::Cancel,
    Stop::Record,
    Stop::Display,
    Stop::Capture,
    Stop::Next,
    Stop::Length,
    Stop::Fps,
    Stop::Bitrate,
    Stop::Codec,
    Stop::Track(Track::Game),
    Stop::Track(Track::Background),
    Stop::Track(Track::Mic),
    Stop::Track(Track::Discord),
    Stop::Key(Action::Save),
    Stop::Key(Action::Overlay),
    Stop::Key(Action::Record),
    Stop::Key(Action::SaveShort),
    Stop::Key(Action::SaveMedium),
    Stop::Key(Action::Screenshot),
    Stop::ClipLength(Clip::Short),
    Stop::ClipLength(Clip::Medium),
    Stop::Fresh,
    Stop::Inputs,
    Stop::Scheme,
    Stop::Position,
    Stop::OwnTrack,
    Stop::Theme,
    Stop::Color(Shade::Held),
    Stop::Color(Shade::HeldLetter),
    Stop::Color(Shade::Idle),
    Stop::Color(Shade::Letter),
    Stop::Color(Shade::Mouse),
    Stop::Notifications,
    Stop::Voice,
    Stop::Phrase,
    Stop::Strictness,
    Stop::Compress,
    Stop::Size,
    Stop::Encoder,
    Stop::Original,
    Stop::Apply,
    Stop::Discard,
    Stop::Save,
    Stop::Film,
    Stop::Language,
    Stop::More,
    Stop::Report,
    Stop::Close,
];

const THEMES: [(Theme, Text); 2] = [(Theme::Standard, Text::ThemeStandard), (Theme::Custom, Text::ThemeCustom)];
const SCHEMES: [(Scheme, Text); 2] = [(Scheme::Normal, Text::ColorsNormal), (Scheme::System, Text::SystemTheme)];
/// Width of a colour to choose.
const SWATCH: f32 = 22.0;

/// The tracks of a daemon that does not list the ones it knows.
const OLD_TRACKS: [Track; 3] = [Track::Game, Track::Background, Track::Mic];

/// The keys as they stand in pairs next to each other.
const KEYS: [[(Action, Text); 2]; 3] = [
    [(Action::Save, Text::SaveClipKey), (Action::SaveShort, Text::ShortClip)],
    [(Action::Overlay, Text::PanelKey), (Action::SaveMedium, Text::MediumClip)],
    [(Action::Record, Text::RecordKey), (Action::Screenshot, Text::Screenshot)],
];
/// Width of a key with its label, two of which stand in a row.
const KEY_HALF: f32 = 224.0;
/// Width of the button of a key. It is the same in every language, so that a
/// long label never cuts the keys of the player.
const KEY_BUTTON: f32 = 122.0;
/// The space that a label is meant to keep from that button.
#[cfg(test)]
const KEY_GAP: f32 = 8.0;

/// A phrase shorter than this many seconds is told to be short.
const SHORT_PHRASE: f32 = 0.6;
/// The line the settings panel shows under its Record row for the `source`
/// value of an `info` reply, and whether that source is a fallback. Each fits
/// on one line of the panel.
pub fn hint(texts: &'static Texts, key: &str) -> Option<(&'static str, bool)> {
    let (text, fallback) = match key {
        "window" => (Text::RecordsWindow, false),
        "waiting" => (Text::RecordsBlackUntilWindow, false),
        "screen" => (Text::RecordsScreen, false),
        "no_window" => (Text::ScreenAsNoWindow, true),
        "unsupported" => (Text::ScreenAsUnsupported, true),
        _ => return None,
    };
    Some((texts.get(text), fallback))
}

/// The small screen fits into this many units.
const SCREEN: (f32, f32) = (160.0, 90.0);

/// What the panel asks of its owner after input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Write the settings in the scope and have the daemon apply them.
    /// `Scope::Mode` and `Scope::InPlace` never stop a recording. `Scope::All` is asked for
    /// only while there is no buffer to lose.
    Apply(Scope),
    /// The same, once the user stops changing the value.
    ApplySoon(Scope),
    /// The user confirmed the staged settings: write them all and have the
    /// daemon start recording over, or stop it when the mode says so.
    Restart,
    SaveClip,
    /// Start a recording to a file, or end the one that runs.
    Film,
    /// Drop every small copy that is being made or waits.
    CancelCopies,
    /// Record the window with this number until it closes.
    Capture(u64),
    /// Capture windows with this name by themselves, or no longer.
    Remember(String),
    Forget(String),
    /// Stop recording the picked window.
    Release,
    /// Open the page where bugs are reported.
    Report,
    /// Record the phrase that saves a clip with the microphone, and tell the
    /// panel of each step with `Panel::set_phrase`.
    RecordPhrase,
    /// Stop recording it, and tell the panel what there is of the phrase.
    StopPhrase,
    Close,
}

/// What there is of the phrase that saves a clip.
#[derive(Debug, Clone, PartialEq)]
pub enum Spoken {
    /// None is recorded yet.
    Missing,
    /// One is recorded and lasts this many seconds.
    Kept(f32),
    /// One is being recorded, and this is what the user is asked for.
    Recording(Step),
    /// It cannot be recorded or read, and why.
    Failed(String),
}

impl Spoken {
    /// What reading the file of the phrase came to.
    pub fn of(read: Result<Option<Phrase>, String>) -> Self {
        match read {
            Ok(Some(phrase)) => Self::Kept(phrase.secs()),
            Ok(None) => Self::Missing,
            Err(error) => Self::Failed(error),
        }
    }
}

/// A display that can be recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    /// The name in the config file.
    pub name: String,
    /// The name for people.
    pub label: String,
}

/// The names that a daemon makes up itself: for a window whose program gives
/// none, and for the display that is a part of the computer. It sends them in
/// English, and the panel shows the ones of its language.
pub const UNNAMED_WINDOW: &str = "Unnamed window";
pub const BUILT_IN_SCREEN: &str = "Built-in screen";

/// A name that the daemon sent, as the panel shows it. One of the two above can
/// have a place after it, from `tell_apart`.
pub(crate) fn shown_name<'a>(texts: &Texts, name: &'a str) -> Cow<'a, str> {
    for (english, text) in [(UNNAMED_WINDOW, Text::UnnamedWindow), (BUILT_IN_SCREEN, Text::BuiltInScreen)] {
        let Some(rest) = name.strip_prefix(english) else { continue };
        if rest.is_empty() {
            return texts.get(text).into();
        }
        if let Some(place) = rest.strip_prefix(" (").and_then(|rest| rest.strip_suffix(')')) {
            return texts.placed(text, place).into();
        }
    }
    name.into()
}

/// Adds to the names of displays of the same model where each of them is, from
/// `places`.
pub fn tell_apart(displays: &mut [Display], places: &[String]) {
    let labels: Vec<String> = displays.iter().map(|display| display.label.clone()).collect();
    for (display, place) in displays.iter_mut().zip(places) {
        if display.label != *place && labels.iter().filter(|label| **label == display.label).count() > 1 {
            display.label = format!("{} ({place})", display.label);
        }
    }
}

/// What the daemon does, as codes and values. The panel makes the sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Not recording, no game is running.
    Idle,
    /// Nobody knows yet whether a game is running.
    Starting,
    /// A recording is about to start.
    Begins,
    /// It cannot record, and why, as the daemon wrote it.
    Cannot(String),
    /// It records at a size and a frame rate into a buffer of `of` seconds. How
    /// many of them are filled is `Info::buffered`. Windows says nothing of the
    /// display, the codec and the memory.
    Recording { output: Option<String>, size: (u32, u32), fps: u32, codec: Option<String>, of: u32, mib: Option<u32> },
}

impl Status {
    /// Reads it from an `info` reply, of which `value` gives the line with a
    /// name.
    fn read<'a>(value: impl Fn(&str) -> Option<&'a str>) -> Option<Self> {
        let number = |name: &str| value(name)?.parse::<u32>().ok();
        let word = |name: &str| value(name).map(str::to_string);
        Some(match value("status_code")? {
            "idle" => Self::Idle,
            "starting" => Self::Starting,
            "begins" => Self::Begins,
            "cannot" => Self::Cannot(word("status_why")?),
            "recording" => {
                let (width, height) = value("status_size")?.split_once('x')?;
                Self::Recording {
                    output: word("status_output"),
                    size: (width.parse().ok()?, height.parse().ok()?),
                    fps: number("status_fps")?,
                    codec: word("status_codec"),
                    of: number("status_of")?,
                    mib: number("status_mib"),
                }
            }
            _ => return None,
        })
    }

    /// The sentence for it in the words of `texts`, with `buffered` seconds in
    /// the buffer. There is none for a recording when nobody says how many.
    fn sentence(&self, texts: &Texts, buffered: Option<u32>) -> Option<String> {
        Some(match self {
            Self::Idle => texts.get(Text::StatusIdle).to_string(),
            Self::Starting => texts.get(Text::StatusStarting).to_string(),
            Self::Begins => texts.get(Text::StatusBegins).to_string(),
            Self::Cannot(why) => texts.fill(Text::StatusCannot, &[("why", why)]),
            Self::Recording { output, size: (width, height), fps, codec, of, mib } => {
                // One value, so that its order is its own in a line from the right.
                let size = format!("{width}x{height}");
                let [fps, secs, of] = [*fps, buffered?, *of].map(|number| number.to_string());
                let mut values = vec![("size", size.as_str()), ("fps", fps.as_str()), ("secs", secs.as_str()), ("of", of.as_str())];
                match (output, codec, mib.map(|mib| mib.to_string())) {
                    (Some(output), Some(codec), Some(mib)) => {
                        values.extend([("output", output.as_str()), ("codec", codec.as_str()), ("mib", mib.as_str())]);
                        texts.fill(Text::StatusRecordingFull, &values)
                    }
                    _ => texts.fill(Text::StatusRecording, &values),
                }
            }
        })
    }
}

/// What became of a hotkey, as a code. The names and reasons are the daemon's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyState {
    Unset,
    Registered,
    /// The config of this desktop binds the keys to something else.
    Taken(String),
    /// This desktop refused them, for this reason.
    Refused(String, String),
    /// The line that the user has to add to the config of Sway.
    Sway(String),
    /// The command that the user has to bind the keys to.
    Manual(String),
    /// Another program has them.
    Used,
}

impl KeyState {
    /// Reads the value of a line such as `save_state=taken Hyprland`.
    fn read(value: &str) -> Option<Self> {
        let (code, rest) = value.split_once(' ').unwrap_or((value, ""));
        Some(match (code, rest) {
            ("unset", _) => Self::Unset,
            ("registered", _) => Self::Registered,
            ("used", _) => Self::Used,
            (_, "") => return None,
            ("taken", desktop) => Self::Taken(desktop.to_string()),
            // The name of a desktop can hold a space.
            ("refused", rest) => rest.split_once('\t').map(|(desktop, reason)| Self::Refused(desktop.to_string(), reason.to_string()))?,
            ("sway", line) => Self::Sway(line.to_string()),
            ("manual", command) => Self::Manual(command.to_string()),
            _ => return None,
        })
    }

    /// What is wrong with the keys `combo`, in the words of `texts`, if
    /// something is.
    fn problem(&self, texts: &Texts, combo: &str) -> Option<String> {
        Some(match self {
            Self::Unset | Self::Registered => return None,
            Self::Taken(desktop) => texts.fill(Text::KeyTaken, &[("combo", combo), ("desktop", desktop)]),
            Self::Refused(desktop, reason) => texts.fill(Text::KeyRefused, &[("combo", combo), ("desktop", desktop), ("reason", reason)]),
            Self::Sway(line) => texts.fill(Text::KeySway, &[("line", line)]),
            Self::Manual(command) => texts.fill(Text::KeyManual, &[("combo", combo), ("command", command)]),
            Self::Used => texts.fill(Text::KeyUsed, &[("combo", combo)]),
        })
    }
}

/// What the daemon said when asked for `info`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Info {
    pub recording: bool,
    pub game: String,
    /// The status line in English.
    pub status: String,
    /// The same as a code. A daemon from before the codes does not say.
    pub state: Option<Status>,
    /// The status line of each hotkey in English, in the order of `Action::ALL`.
    pub keys: [String; Action::COUNT],
    /// The same as codes, from a daemon that says them.
    pub key_states: [Option<KeyState>; Action::COUNT],
    /// The settings the daemon records with.
    pub fps: Option<u32>,
    pub bitrate_mbps: Option<u32>,
    pub codec: Option<String>,
    pub audio_tracks: Option<Vec<Track>>,
    /// The tracks the daemon can record. A daemon from before the Discord
    /// track does not say.
    pub known_tracks: Option<Vec<Track>>,
    /// When the daemon records, by its config: one of `RECORD_MODES`.
    pub record: Option<String>,
    /// The daemon was started with `--always`, which overrides `record`.
    pub always: bool,
    /// The display that the daemon's config names.
    pub monitor: Option<String>,
    /// The lit displays, first the one that is recorded while the config
    /// names none. A daemon from before the choice lists none.
    pub displays: Vec<Display>,
    /// Seconds in the replay buffer, while there is one.
    pub buffered: Option<u32>,
    /// Seconds in the file that is being recorded, if there is one. A daemon
    /// from before such recordings says nothing at all.
    pub film: Option<Option<u32>>,
    /// The daemon knows the shorter clips, screenshots and whether a clip
    /// empties the buffer.
    pub clips: bool,
    /// What a running recording holds: a name that `hint` knows.
    pub source: Option<String>,
    /// Whether the helper of the input overlay is installed. A daemon from
    /// before the overlay does not say.
    pub inputs: Option<bool>,
    /// Why a recording lacks the overlay although it is on.
    pub input_problem: Option<String>,
    /// The daemon can make small copies of clips.
    pub compress: bool,
    /// Whether the daemon knows the colours of the custom theme.
    pub colors: bool,
    /// How many clips wait for a small copy, with the one being made.
    pub copies: usize,
    /// Whether windows can be picked on this desktop. A daemon from before
    /// that does not say.
    pub capture: Option<bool>,
    /// The picked window that is recorded until it closes.
    pub picked: Option<String>,
    /// The window that can be picked: the desktop's number and its name.
    pub window: Option<(u64, String)>,
    /// Whether that window, or the picked one, is captured by itself the
    /// next time. Not said by an older daemon and for a window without a name.
    pub remembered: Option<bool>,
    /// The daemon can keep notifications out of a fullscreen game or let
    /// them in.
    pub notifications: bool,
    /// The daemon knows the setting for the language of the panel.
    pub language: bool,
    /// The daemon knows the setting for the colours of the windows.
    pub system_theme: bool,
    /// The daemon knows the phrase that saves a clip.
    pub voice: bool,
    /// Why it does not listen for the phrase although that is on.
    pub voice_problem: Option<String>,
}

impl Info {
    pub fn parse(reply: &str) -> Self {
        let mut info = Self::default();
        for line in reply.lines() {
            match line.split_once('=') {
                Some(("state", value)) => info.recording = value == "recording",
                Some(("game", value)) => info.game = value.to_string(),
                Some(("status", value)) => info.status = value.to_string(),
                Some(("save", value)) => info.keys[0] = value.to_string(),
                Some(("overlay", value)) => info.keys[1] = value.to_string(),
                Some(("record_key", value)) => info.keys[2] = value.to_string(),
                Some(("short_clip_key", value)) => info.keys[Action::SaveShort as usize] = value.to_string(),
                Some(("medium_clip_key", value)) => info.keys[Action::SaveMedium as usize] = value.to_string(),
                Some(("screenshot_key", value)) => info.keys[Action::Screenshot as usize] = value.to_string(),
                Some(("save_state", value)) => info.key_states[Action::Save as usize] = KeyState::read(value),
                Some(("overlay_state", value)) => info.key_states[Action::Overlay as usize] = KeyState::read(value),
                Some(("record_key_state", value)) => info.key_states[Action::Record as usize] = KeyState::read(value),
                Some(("short_clip_key_state", value)) => info.key_states[Action::SaveShort as usize] = KeyState::read(value),
                Some(("medium_clip_key_state", value)) => info.key_states[Action::SaveMedium as usize] = KeyState::read(value),
                Some(("screenshot_key_state", value)) => info.key_states[Action::Screenshot as usize] = KeyState::read(value),
                Some(("clips", _)) => info.clips = true,
                Some(("film", value)) => info.film = Some(value.parse().ok()),
                Some(("fps", value)) => info.fps = value.parse().ok(),
                Some(("bitrate_mbps", value)) => info.bitrate_mbps = value.parse().ok(),
                Some(("codec", value)) => info.codec = CODECS.contains(&value).then(|| value.to_string()),
                Some(("audio_tracks", value)) => info.audio_tracks = value.split(',').filter(|name| !name.is_empty()).map(Track::from_key).collect(),
                // A newer daemon may list tracks that this panel does not know.
                Some(("known_tracks", value)) => info.known_tracks = Some(value.split(',').filter_map(Track::from_key).collect()),
                Some(("record", value)) => info.record = RECORD_MODES.contains(&value).then(|| value.to_string()),
                Some(("always", value)) => info.always = value == "true",
                Some(("monitor", value)) => info.monitor = Some(value.to_string()).filter(|name| !name.is_empty()),
                Some(("display", value)) => info.displays.extend(value.split_once(' ').map(|(name, label)| Display { name: name.to_string(), label: label.to_string() })),
                Some(("buffered", value)) => info.buffered = value.parse().ok(),
                Some(("source", value)) => info.source = Some(value.to_string()),
                Some(("input_overlay", value)) => info.inputs = Some(value != "missing"),
                Some(("input_problem", value)) => info.input_problem = Some(value.to_string()),
                Some(("compress", _)) => info.compress = true,
                Some(("colors", _)) => info.colors = true,
                Some(("capture", value)) => info.capture = Some(value != "missing"),
                Some(("remembered", value)) => info.remembered = Some(value == "true"),
                Some(("picked", value)) => info.picked = Some(value.to_string()),
                Some(("window", value)) => info.window = value.split_once(' ').and_then(|(id, name)| Some((u64::from_str_radix(id, 16).ok()?, name.to_string()))),
                Some(("copies", value)) => info.copies = value.parse().unwrap_or(0),
                Some(("notifications", _)) => info.notifications = true,
                Some(("language", _)) => info.language = true,
                Some(("system_theme", _)) => info.system_theme = true,
                Some(("voice", _)) => info.voice = true,
                Some(("voice_problem", value)) => info.voice_problem = Some(value.to_string()),
                _ => {}
            }
        }
        info.state = Status::read(|name| reply.lines().filter_map(|line| line.split_once('=')).find(|(other, _)| *other == name).map(|(_, value)| value));
        info
    }
}

/// What is known about the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Daemon {
    /// Not asked yet.
    Unknown,
    NotRunning,
    Running(Info),
}

/// What a note says. The words are made when it is drawn, so that a note that
/// stands there follows a change of the language.
#[derive(Debug, Clone, PartialEq)]
enum Note {
    /// A line of the daemon that is known, as it came.
    Said(Said, String),
    /// Any other line, which stays as it is in every language.
    Line(String),
    /// Why a hotkey cannot be set, and its keys if the text names them.
    Key(Text, Option<Combo>),
}

impl Note {
    fn of(line: &str) -> Self {
        match Said::read(line) {
            Some(said) => Self::Said(said, line.to_string()),
            None => Self::Line(line.to_string()),
        }
    }

    fn words(&self, texts: &Texts) -> String {
        match self {
            Self::Said(said, line) => {
                let sentence = said.sentence(texts);
                // English says it as it came: some lines end in a full stop on
                // Windows and not on Linux, and one entry cannot do both.
                if said::same(&sentence, line) { capitalized(line) } else { sentence }
            }
            Self::Line(line) => capitalized(line),
            Self::Key(text, None) => texts.get(*text).to_string(),
            Self::Key(text, Some(combo)) => texts.fill(*text, &[("combo", &combo.to_string())]),
        }
    }
}

/// Why the last take of the phrase did not count, as a whole sentence.
fn refused_take(texts: &Texts, refusal: &Refusal) -> String {
    let plain = |text: Text| texts.get(text).to_string();
    let number = |secs: f32| texts.number(secs, 1);
    match refusal {
        Refusal::Short => plain(Text::RefusedShort),
        Refusal::Quiet => plain(Text::RefusedQuiet),
        Refusal::Length { secs, least, most } => texts.fill(Text::RefusedLength, &[("secs", &number(*secs)), ("least", &number(*least)), ("most", &texts.number(*most, 0))]),
        Refusal::Unlike { secs, first } => texts.fill(Text::RefusedUnlike, &[("secs", &number(*secs)), ("first", &number(*first))]),
        Refusal::UnlikeAgain { secs, first } => texts.fill(Text::RefusedUnlikeAgain, &[("secs", &number(*secs)), ("first", &number(*first))]),
        Refusal::Few => plain(Text::RefusedFew),
        Refusal::Uneven { shortest, longest } => texts.fill(Text::RefusedUneven, &[("shortest", &number(*shortest)), ("longest", &number(*longest))]),
        Refusal::Twice => plain(Text::RefusedTwice),
        Refusal::Other(why) => texts.fill(Text::TakeRefused, &[("why", why)]),
    }
}

/// The two lines at most of the note beside the buttons, where it has `room`. A
/// path in it grows with the folders of the player.
fn note_lines(fonts: &Fonts, note: &str, room: f32) -> Vec<Line> {
    fonts.wrap_with_paths(Face::Regular, 13.0, note, room, 2)
}

/// `text` with its first letter in upper case.
fn capitalized(text: &str) -> String {
    let mut characters = text.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}

/// `150` as `2 min 30 s`.
pub fn length_text(texts: &Texts, secs: u32) -> String {
    match (secs / 60, secs % 60) {
        (0, secs) => texts.fill(Text::LengthSecs, &[("secs", &secs.to_string())]),
        (minutes, 0) => texts.fill(Text::LengthMinutes, &[("minutes", &minutes.to_string())]),
        (minutes, secs) => texts.fill(Text::LengthMinutesSecs, &[("minutes", &minutes.to_string()), ("secs", &secs.to_string())]),
    }
}

/// Memory that a full buffer takes: bitrate times length.
fn memory_text(texts: &Texts, config: &Config) -> String {
    let megabytes = (config.bitrate_mbps * config.duration_secs).div_ceil(8);
    match megabytes {
        0..1000 => texts.fill(Text::MemoryMb, &[("n", &megabytes.to_string())]),
        _ => texts.fill(Text::MemoryGb, &[("n", &texts.number(megabytes as f32 / 1000.0, 1))]),
    }
}

fn fps_choices(current: u32) -> Vec<u32> {
    let mut choices = FPS_CHOICES.to_vec();
    if !choices.contains(&current) {
        choices.push(current);
        choices.sort_unstable();
    }
    choices
}

#[cfg_attr(windows, allow(dead_code))]
fn mode_label(texts: &Texts, mode: &str) -> &'static str {
    texts.get(match mode {
        "always" => Text::AllTheTime,
        _ => Text::DuringGames,
    })
}

fn codec_label(codec: &str) -> &'static str {
    match codec {
        "h264" => "H.264",
        "hevc" => "HEVC",
        _ => "AV1",
    }
}

pub(super) fn track_label(texts: &Texts, track: Track) -> &'static str {
    match track {
        Track::Game => texts.get(Text::TrackGame),
        Track::Background => texts.get(Text::TrackBackground),
        Track::Mic => texts.get(Text::TrackMic),
        Track::Discord => "Discord",
    }
}

/// The next bitrate up or down: 1, then every multiple of 5 up to 300.
fn stepped_bitrate(bitrate: u32, direction: i32) -> u32 {
    if direction > 0 { ((bitrate / 5 + 1) * 5).min(MAX_BITRATE) } else { (bitrate.saturating_sub(1) / 5 * 5).max(1) }
}

/// The next length of a shorter clip up or down.
fn stepped_secs(secs: u32, direction: i32) -> u32 {
    let next = if direction > 0 { CLIP_SECS.into_iter().find(|other| *other > secs) } else { CLIP_SECS.into_iter().rfind(|other| *other < secs) };
    next.unwrap_or(secs)
}

/// Turns `track` on or off. A list in the usual order stays in it; a list the
/// user ordered by hand gets a new track at its end.
fn toggle_track(tracks: &mut Vec<Track>, track: Track) {
    if let Some(at) = tracks.iter().position(|other| *other == track) {
        tracks.remove(at);
        return;
    }
    let rank = |track: &Track| Track::ALL.iter().position(|other| other == track);
    let usual = tracks.is_sorted_by_key(rank);
    tracks.push(track);
    if usual {
        tracks.sort_by_key(rank);
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Item {
    /// A filled, fully rounded bar.
    Pill { rect: Rect, color: Color },
    /// The outline of the small screen.
    Screen { rect: Rect, color: Color },
    /// The outline of a pill.
    Ring { rect: Rect, thickness: f32, color: Color },
    /// `text` can be a line of a longer one. `kana` and `levels` are those of a
    /// `Piece`, which come from the whole.
    Text { face: Face, size: f32, x: f32, baseline: f32, color: Color, text: String, kana: bool, levels: Option<Vec<Level>> },
    /// The horse beside the name.
    Horse { rect: Rect },
    /// The two letters on the button for the languages.
    Translate { rect: Rect },
    /// The ground of an open list, which covers what is below it.
    List { rect: Rect },
    /// The mark of a list that opens, around the point `x`, `y`.
    Arrow { x: f32, y: f32, up: bool },
}

impl Item {
    /// The left edge, which can be moved, and the width.
    fn across(&mut self, fonts: &Fonts) -> (&mut f32, f32) {
        match self {
            Self::Pill { rect, .. } | Self::Screen { rect, .. } | Self::Ring { rect, .. } | Self::Horse { rect } | Self::Translate { rect } | Self::List { rect } => (&mut rect.x, rect.w),
            Self::Text { face, size, x, text, kana, levels, .. } => (x, fonts.width(*face, *size, Piece { text, kana: *kana, levels: levels.as_deref() })),
            // `x` is its middle.
            Self::Arrow { x, .. } => (x, 0.0),
        }
    }
}

/// Everything the panel shows, in panel units from its top left corner.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Scene {
    pub height: f32,
    items: Vec<Item>,
    hits: Vec<(Control, Rect)>,
    stops: Vec<(Stop, Rect)>,
}

impl Scene {
    /// The control at a point of the panel.
    pub fn hit(&self, x: f32, y: f32) -> Option<Control> {
        self.hits.iter().find(|(_, rect)| rect.contains(x, y)).map(|(control, _)| *control)
    }

    #[cfg(test)]
    fn hit_of(&self, control: Control) -> Option<Rect> {
        self.hits.iter().find(|(other, _)| *other == control).map(|(_, rect)| *rect)
    }

    fn stop(&self, stop: Stop) -> Option<Rect> {
        self.stops.iter().find(|(other, _)| *other == stop).map(|(_, rect)| *rect)
    }

    /// Everything in it that has a place from left to right, as the left edge
    /// and the width.
    fn places(&mut self, fonts: &Fonts) -> impl Iterator<Item = (&mut f32, f32)> {
        let hits = self.hits.iter_mut().map(|(_, rect)| rect);
        let stops = self.stops.iter_mut().map(|(_, rect)| rect);
        self.items.iter_mut().map(|item| item.across(fonts)).chain(hits.chain(stops).map(|rect| (&mut rect.x, rect.w)))
    }

    /// Turns it round between two edges whose places add up to `edges`: what
    /// stood at one of them stands at the other. Nothing is turned inside.
    fn turn(&mut self, edges: f32, fonts: &Fonts) {
        for (x, width) in self.places(fonts) {
            *x = edges - *x - width;
        }
    }
}

/// `scene`, laid out from the left, as a language that runs from the right
/// needs it.
fn mirrored(mut scene: Scene, fonts: &Fonts) -> Scene {
    scene.turn(WIDTH, fonts);
    scene
}

/// Collects a scene while it is laid out.
struct Sketch<'a> {
    fonts: &'a Fonts,
    texts: &'static Texts,
    accent: Accent,
    scene: Scene,
    hover: Option<Control>,
    /// Left edge of the side that is laid out.
    side: f32,
}

impl Sketch<'_> {
    fn pill(&mut self, rect: Rect, color: Color) {
        self.scene.items.push(Item::Pill { rect, color });
    }

    fn ring(&mut self, rect: Rect, thickness: f32, color: Color) {
        self.scene.items.push(Item::Ring { rect, thickness, color });
    }

    /// What `draw` lays out stays as it is in a language that runs from the
    /// right too, and only moves to the other side as one block. The edges of
    /// the block are those of the things in it, so it has to hold one that is
    /// as wide in every state. `draw` finds no stop from outside of it.
    fn whole(&mut self, draw: impl FnOnce(&mut Self)) {
        if !self.texts.lang().rtl() {
            return draw(self);
        }
        let around = std::mem::take(&mut self.scene);
        draw(self);
        let mut block = std::mem::replace(&mut self.scene, around);
        let (left, right) = block.places(self.fonts).fold((f32::MAX, f32::MIN), |(left, right), (x, width)| (left.min(*x), right.max(*x + width)));
        // Turned round here, and once more with the rest of the panel.
        block.turn(left + right, self.fonts);
        self.scene.items.append(&mut block.items);
        self.scene.hits.append(&mut block.hits);
        self.scene.stops.append(&mut block.stops);
    }

    /// Text starting at `x`, centred on the height `middle`. Returns its width.
    fn text<'t>(&mut self, face: Face, size: f32, x: f32, middle: f32, color: Color, text: impl Into<Piece<'t>>) -> f32 {
        let piece @ Piece { text, kana, levels } = text.into();
        let baseline = middle + self.fonts.cap_height(face, size) / 2.0;
        self.scene.items.push(Item::Text { face, size, x, baseline, color, text: text.to_string(), kana, levels: levels.map(<[Level]>::to_vec) });
        self.fonts.width(face, size, piece)
    }

    /// Text ending at `right`. Returns its width.
    fn text_ending(&mut self, face: Face, size: f32, right: f32, middle: f32, color: Color, text: &str) -> f32 {
        let width = self.fonts.width(face, size, text);
        self.text(face, size, right - width, middle, color, text)
    }

    fn centered<'t>(&mut self, face: Face, size: f32, rect: Rect, color: Color, text: impl Into<Piece<'t>>) {
        let text = text.into();
        let width = self.fonts.width(face, size, text);
        self.text(face, size, rect.x + (rect.w - width) / 2.0, rect.middle(), color, text);
    }

    /// Left edge of the controls on the side that is laid out. The labels
    /// before them are as wide as the language needs them.
    fn column(&self) -> f32 {
        self.side + self.texts.labels()
    }

    fn label(&mut self, y: f32, text: &str) {
        self.text(Face::SemiBold, 15.0, self.side, y + CONTROL / 2.0, WHITE, text);
    }

    fn hovers(&self, control: Control) -> bool {
        self.hover == Some(control)
    }

    fn control(&mut self, control: Control, rect: Rect) {
        self.scene.hits.push((control, rect));
    }

    /// A row of choices of which one is taken: the taken one is a filled
    /// pill, the others are bare text. While the taken one is staged it is a
    /// pink outline, and the one that still runs keeps a deep pink fill.
    fn choices(&mut self, y: f32, stop: Stop, choices: Vec<(Control, String, Mark)>) {
        let column = self.column();
        let mut x = column;
        for (control, text, mark) in choices {
            let rect = Rect::new(x, y, self.fonts.width(Face::SemiBold, 14.0, &text) + 28.0, CONTROL);
            match mark {
                Mark::On => self.pill(rect, self.accent.main),
                Mark::Staged => self.ring(rect, 2.0, self.accent.main),
                Mark::Leaving => self.pill(rect, self.accent.deep),
                Mark::Off if self.hovers(control) => self.ring(rect, 1.0, WHITE),
                Mark::Off => {}
            }
            self.centered(Face::SemiBold, 14.0, rect, mark.ink(WHITE, self.accent), &text);
            self.control(control, rect);
            x = rect.right() + 4.0;
        }
        self.scene.stops.push((stop, Rect::new(column, y, x - 4.0 - column, CONTROL)));
    }

    /// `choices` for a setting that is never staged: `current` is the one
    /// that is taken.
    fn plain_choices<T: PartialEq + Copy, S: Into<String>>(&mut self, y: f32, stop: Stop, control: fn(T) -> Control, current: T, options: impl IntoIterator<Item = (T, S)>) {
        let choices = options.into_iter().map(|(option, text)| (control(option), text.into(), if option == current { Mark::On } else { Mark::Off }));
        self.choices(y, stop, choices.collect());
    }

    /// An outlined button.
    fn button(&mut self, stop: Stop, control: Control, rect: Rect, text: &str) {
        self.ring(rect, 1.0, if self.hovers(control) { WHITE } else { LINE });
        self.centered(Face::SemiBold, 14.0, rect, WHITE, text);
        self.control(control, rect);
        self.scene.stops.push((stop, rect));
    }

    /// An open list at `list` over everything else, with its rows. A press on
    /// its edge is one on `button`, which opened it.
    fn open_list(&mut self, list: Rect, button: Control, rows: Vec<(Control, Piece, Mark)>) {
        self.scene.items.push(Item::List { rect: list });
        let mut hits = Vec::new();
        for (index, (control, label, mark)) in rows.into_iter().enumerate() {
            let rect = Rect::new(list.x + 6.0, list.y + 6.0 + index as f32 * CONTROL, list.w - 12.0, CONTROL);
            match mark {
                Mark::On => self.pill(rect, self.accent.main),
                Mark::Staged => self.ring(rect, 2.0, self.accent.main),
                Mark::Leaving => self.pill(rect, self.accent.deep),
                Mark::Off if self.hovers(control) => self.ring(rect, 1.0, WHITE),
                Mark::Off => {}
            }
            self.text(Face::SemiBold, 14.0, rect.x + 14.0, rect.middle(), mark.ink(WHITE, self.accent), label);
            hits.push((control, rect));
        }
        // The edge of the list belongs to it, not to what it covers.
        hits.push((button, list));
        // The first control at a point is the one that is pressed.
        self.scene.hits.splice(0..0, hits);
    }

    /// Small text in up to two lines to the right of a control at `y`, from
    /// `x` on. Each of `texts` starts a line.
    fn beside(&mut self, x: f32, y: f32, texts: &[(&str, Color)]) {
        let width = WIDTH - PAD - x;
        let lines: Vec<(Line, Color)> = texts.iter().flat_map(|(text, color)| self.fonts.wrap(Face::Regular, 13.0, text, width, 3 - texts.len()).into_iter().map(|line| (line, *color))).collect();
        for (line, (text, color)) in lines.iter().enumerate() {
            let middle = y + CONTROL / 2.0 + 18.0 * (line as f32 - (lines.len() as f32 - 1.0) / 2.0);
            self.text(Face::Regular, 13.0, x, middle, *color, text);
        }
    }

    /// Small text in up to three lines below `y`. Returns where it ends.
    fn note(&mut self, x: f32, y: f32, width: f32, color: Color, text: &str) -> f32 {
        self.lines(x, y, width, color, text, 3)
    }

    /// The same in `most` lines.
    fn lines(&mut self, x: f32, mut y: f32, width: f32, color: Color, text: &str, most: usize) -> f32 {
        for line in self.fonts.wrap(Face::Regular, 13.0, text, width, most) {
            self.text(Face::Regular, 13.0, x, y + 9.0, color, &line);
            y += 18.0;
        }
        y
    }
}

/// Seconds as `4:09` or `1:04:09`.
pub(super) fn clock(secs: u32) -> String {
    match secs / 3600 {
        0 => format!("{}:{:02}", secs / 60, secs % 60),
        hours => format!("{hours}:{:02}:{:02}", secs / 60 % 60, secs % 60),
    }
}

/// Sets `value` and says whether that changed it.
fn change<T: PartialEq>(value: &mut T, new: T) -> bool {
    let changed = *value != new;
    *value = new;
    changed
}

/// Applies a changed setting that never restarts recording.
fn apply_if(changed: bool, effects: &mut Vec<Effect>) {
    if changed {
        effects.push(Effect::Apply(Scope::InPlace));
    }
}

/// `apply_if` for a setting that is still moving.
fn apply_soon_if(changed: bool, effects: &mut Vec<Effect>) {
    if changed {
        effects.push(Effect::ApplySoon(Scope::InPlace));
    }
}

/// How a choice or a toggle stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Off,
    /// Chosen, and what the daemon records with.
    On,
    /// Chosen in the panel, not applied yet.
    Staged,
    /// What the daemon records with until the staged choice is applied.
    Leaving,
}

impl Mark {
    /// The mark of a choice that is `chosen` in the panel and `running` in
    /// the daemon.
    fn of(chosen: bool, running: bool) -> Self {
        match (chosen, running) {
            (true, true) => Mark::On,
            (true, false) => Mark::Staged,
            (false, true) => Mark::Leaving,
            (false, false) => Mark::Off,
        }
    }

    /// The colour of its text; `off` is the colour for `Mark::Off`.
    fn ink(self, off: Color, accent: Accent) -> Color {
        match self {
            Mark::Off => off,
            Mark::On => BLACK,
            Mark::Staged => accent.pale,
            Mark::Leaving => WHITE,
        }
    }
}

pub struct Panel {
    /// The settings as the panel shows them. Staged ones are in here and
    /// nowhere else until the user applies them.
    pub config: Config,
    /// The words that the panel shows.
    texts: &'static Texts,
    /// The language of the system.
    system: Lang,
    /// The language that the settings asked for when the words were last
    /// taken for them.
    asked: Lang,
    /// The accent of the desktop, if a program wrote one down.
    system_accent: Option<Accent>,
    /// The keys of the input overlay, for its size and colors.
    layout: Layout,
    /// The settings that restart recording, and when to record, as they are
    /// in effect: what the daemon last reported, else what the config file
    /// held.
    applied: Config,
    /// Settings that restart recording, or a mode that the daemon does not
    /// run with, wait for the user to apply or discard them.
    staged: bool,
    fonts: Fonts,
    scene: Scene,
    /// Size of the surface in logical pixels.
    surface: (f32, f32),
    hover: Option<Control>,
    focus: Option<Stop>,
    /// The control that the pointer holds: the slider or the small screen.
    drag: Option<Control>,
    /// The page with more options is shown.
    more: bool,
    /// The list of displays is open.
    listing: bool,
    /// The list of languages is open. Only one of the two is at a time.
    languages: bool,
    /// The hotkey that waits for the user to press its new keys.
    capture: Option<Action>,
    /// What there is of the phrase that saves a clip.
    phrase: Spoken,
    daemon: Daemon,
    /// What the last action led to, and whether that is a problem.
    note: Option<(Note, bool)>,
    /// The scene changed since `take_stale` was last asked.
    stale: bool,
    /// Size of the last frame painted and where the panel sat in it.
    painted: Option<(usize, usize, Damage)>,
}

impl Panel {
    /// A panel on a system that speaks English.
    pub fn new(config: Config) -> Self {
        Self::with_system(config, Lang::En)
    }

    /// A panel on a system whose language is `system`, which it speaks unless
    /// the settings name another. Its fonts are read from here on, and `resize`
    /// is the first to wait for them.
    pub fn with_system(config: Config, system: Lang) -> Self {
        let asked = lang::chosen(&config.language, system);
        let texts = Texts::of(asked);
        Self {
            // A file that cannot be used is told of by the daemon.
            layout: config.layout().unwrap_or_else(|_| Layout::built_in()),
            applied: config.clone(),
            staged: false,
            config,
            texts,
            system,
            asked,
            system_accent: None,
            fonts: Fonts::for_lang(texts.lang()),
            scene: Scene::default(),
            surface: (0.0, 0.0),
            hover: None,
            focus: None,
            drag: None,
            more: false,
            listing: false,
            languages: false,
            capture: None,
            phrase: Spoken::Missing,
            daemon: Daemon::Unknown,
            note: None,
            stale: true,
            painted: None,
        }
    }

    /// True once since the picture last changed.
    pub fn take_stale(&mut self) -> bool {
        std::mem::take(&mut self.stale)
    }

    /// True while a hotkey waits for its new keys.
    pub fn captures_keys(&self) -> bool {
        self.capture.is_some()
    }

    /// Tells the panel its surface. The first time also builds the picture,
    /// which waits for the fonts.
    pub fn resize(&mut self, width: f32, height: f32) {
        self.surface = (width, height);
        self.stale = true;
        self.rebuild();
    }

    /// Says what there is of the phrase that saves a clip.
    pub fn set_phrase(&mut self, phrase: Spoken) {
        self.phrase = phrase;
        self.rebuild();
    }

    /// Tells the panel the accent of the desktop.
    pub fn set_system_accent(&mut self, accent: Option<Accent>) {
        self.system_accent = accent;
        self.rebuild();
    }

    pub fn set_daemon(&mut self, daemon: Daemon) {
        // A staged mode stays in the panel until the user applies or drops
        // it. Any other time the row shows what the daemon runs with.
        let waits = self.staged && self.mode_differs();
        if let Daemon::Running(info) = &daemon {
            let applied = &mut self.applied;
            (applied.fps, applied.bitrate_mbps) = (info.fps.unwrap_or(applied.fps), info.bitrate_mbps.unwrap_or(applied.bitrate_mbps));
            (applied.codec, applied.audio_tracks) = (info.codec.clone().unwrap_or(applied.codec.clone()), info.audio_tracks.clone().unwrap_or(applied.audio_tracks.clone()));
            applied.record = info.record.clone().unwrap_or(applied.record.clone());
            if !info.displays.is_empty() {
                applied.monitor = info.monitor.clone();
            }
        }
        self.daemon = daemon;
        if !waits || self.lock().is_some() {
            self.config.record = self.applied.record.clone();
        }
        // A track that the daemon does not know leaves the panel's settings,
        // so that no write names it.
        if self.lacks_discord() {
            self.config.audio_tracks.retain(|track| *track != Track::Discord);
        }
        self.settle();
        // The control that had the focus may be gone now.
        if let Some(stop) = self.focus.filter(|stop| !self.shown(*stop)) {
            self.focus = Some(match stop {
                Stop::Record | Stop::Display => Stop::Length,
                Stop::Cancel => Stop::Close,
                _ if self.more => Stop::More,
                _ => Stop::Key(Action::Save),
            });
        }
        self.listing &= self.shown(Stop::Display);
        self.languages &= self.lists_languages();
        self.rebuild();
    }

    /// The panel's settings, with those that can wait as they are in effect.
    fn in_effect(&self) -> Config {
        Config { record: self.applied.record.clone(), ..self.config.clone().with_recording_of(&self.applied) }
    }

    /// A setting that can wait differs from what is in effect.
    fn differs(&self) -> bool {
        self.mode_differs() || self.applied.needs_restart(&self.config)
    }

    /// The mode in the panel is not the one the daemon runs with.
    fn mode_differs(&self) -> bool {
        self.config.record != self.applied.record
    }

    /// The displays to choose from: none while there is no choice, or while
    /// only windows are recorded.
    fn displays(&self) -> &[Display] {
        match &self.daemon {
            Daemon::Running(info) if info.displays.len() > 1 && (info.always || self.config.always() || info.capture == Some(false)) => &info.displays,
            _ => &[],
        }
    }

    /// The place in `displays` of the one that `config` names, or of the one
    /// that is recorded when it names none.
    fn display_of(displays: &[Display], config: &Config) -> Option<usize> {
        config.monitor.as_ref().map_or((!displays.is_empty()).then_some(0), |name| displays.iter().position(|display| display.name == *name))
    }

    /// Why the mode is not the panel's to change, when it is not, and
    /// whether the daemon is known to record all the time.
    fn lock(&self) -> Option<(bool, &'static str)> {
        match &self.daemon {
            Daemon::Running(info) if info.always => Some((true, self.texts.get(Text::SetByAlways))),
            // A daemon from before this setting does not read a config file
            // that names it.
            Daemon::Running(info) if info.record.is_none() => Some((false, self.texts.get(Text::RestartDaemonToChange))),
            _ => None,
        }
    }

    /// True when the panel may turn `track` on. A daemon that does not know
    /// a track does not read a config file that names it, on any later
    /// reload, so the panel offers what the running daemon lists. A daemon
    /// from before the list knows `OLD_TRACKS`, and so does one that has not
    /// answered yet. While no daemon runs, the next one to read the file is
    /// the program this panel is part of.
    fn offers(&self, track: Track) -> bool {
        match &self.daemon {
            Daemon::Running(info) => info.known_tracks.as_deref().unwrap_or(&OLD_TRACKS).contains(&track),
            Daemon::Unknown => OLD_TRACKS.contains(&track),
            Daemon::NotRunning => true,
        }
    }

    /// The running daemon is from before the Discord track.
    fn lacks_discord(&self) -> bool {
        matches!(self.daemon, Daemon::Running(_)) && !self.offers(Track::Discord)
    }

    /// Why the colours of the input overlay cannot be chosen, if they cannot.
    /// A daemon from before them does not read a config file that names them.
    fn colors_hint(&self) -> Option<&'static str> {
        match &self.daemon {
            Daemon::Running(info) if !info.colors => Some(self.texts.get(Text::RestartDaemonToUse)),
            _ => self.inputs_hint(),
        }
    }

    /// Why the input overlay cannot be turned on, if it cannot. A daemon
    /// from before it does not read a config file that names it.
    fn inputs_hint(&self) -> Option<&'static str> {
        match &self.daemon {
            Daemon::Running(info) => match info.inputs {
                None => Some(self.texts.get(Text::RestartDaemonToUse)),
                // It can still be turned off.
                Some(false) if !self.config.input_overlay => Some(self.texts.get(Text::KeyReaderMissing)),
                Some(_) => None,
            },
            Daemon::Unknown => Some(""),
            Daemon::NotRunning => None,
        }
    }

    /// True while the small screen and the colours of the overlay are shown.
    fn places_inputs(&self) -> bool {
        self.config.input_overlay && self.inputs_hint().is_none()
    }

    /// Why small copies cannot be turned on, if they cannot. A daemon from
    /// before them does not read a config file that names them.
    fn compress_hint(&self) -> Option<&'static str> {
        match &self.daemon {
            #[cfg(not(windows))]
            Daemon::Running(info) => (!info.compress).then_some(self.texts.get(Text::RestartDaemonToUse)),
            #[cfg(windows)]
            Daemon::Running(info) => (!info.compress).then_some(self.texts.get(Text::FfmpegMissing)),
            Daemon::Unknown => Some(""),
            Daemon::NotRunning => None,
        }
    }

    /// Why the language cannot be chosen, if it cannot. A daemon from before
    /// the choice does not read a config file that names it.
    fn language_hint(&self) -> Option<&'static str> {
        match &self.daemon {
            Daemon::Running(info) => (!info.language).then_some(self.texts.get(Text::RestartDaemonToUse)),
            Daemon::Unknown => Some(""),
            Daemon::NotRunning => None,
        }
    }

    /// Whether the list of languages has something to show, if only why there
    /// is no choice.
    fn lists_languages(&self) -> bool {
        self.language_hint() != Some("")
    }

    /// The row of the list of languages that `config` names, if there is one.
    fn language_row(config: &Config) -> Option<usize> {
        if config.language == "system" {
            return Some(0);
        }
        Lang::ALL.iter().position(|lang| lang.code() == config.language).map(|at| at + 1)
    }

    /// Why the phrase that saves a clip cannot be turned on, if it cannot. A
    /// daemon from before it does not read a config file that names it.
    fn voice_hint(&self) -> Option<&'static str> {
        match &self.daemon {
            Daemon::Running(info) => (!info.voice).then_some(self.texts.get(Text::RestartDaemonToUse)),
            Daemon::Unknown => Some(""),
            Daemon::NotRunning => None,
        }
    }

    /// Whether notifications can be let into clips, which is so only where
    /// the daemon says it.
    fn lets_notifications(&self) -> bool {
        matches!(&self.daemon, Daemon::Running(info) if info.notifications)
    }

    /// Whether the colours of the windows can be chosen. A daemon from before
    /// the choice does not read a config file that names them.
    fn lets_scheme(&self) -> bool {
        cfg!(not(windows))
            && match &self.daemon {
                Daemon::Running(info) => info.system_theme,
                Daemon::Unknown => false,
                Daemon::NotRunning => true,
            }
    }

    /// The accent that the panel is painted with.
    fn accent(&self) -> Accent {
        Accent::chosen(&self.config, self.system_accent)
    }

    /// True while the settings of the phrase are shown.
    fn voices(&self) -> bool {
        self.config.voice_clip && self.voice_hint().is_none()
    }

    /// The button that records the phrase, and the lines beside it.
    fn phrase_texts(&self) -> (&'static str, Vec<(String, Color)>) {
        let texts = self.texts;
        let plain = |text: Text| texts.get(text).to_string();
        let kept = |text: Text, secs: f32| texts.fill(text, &[("secs", &texts.number(secs, 1))]);
        let take = |text: Text, take: usize| texts.fill(text, &[("take", &take.to_string()), ("takes", &TAKES.to_string())]);
        let (button, lines) = match &self.phrase {
            Spoken::Missing => (Text::RecordPhrase, vec![(plain(Text::RecordAPhraseToUse), self.accent().pale)]),
            Spoken::Kept(secs) if *secs < SHORT_PHRASE => (Text::RecordAgain, vec![(kept(Text::PhraseKeptShort, *secs), GREY)]),
            Spoken::Kept(secs) => (Text::RecordAgain, vec![(kept(Text::PhraseKept, *secs), GREY)]),
            Spoken::Recording(Step::Ready { take: number, refused: None }) => (Text::Cancel, vec![(take(Text::TakeReady, *number), WHITE)]),
            Spoken::Recording(Step::Ready { take: number, refused: Some(refusal) }) => (Text::Cancel, vec![(take(Text::TakeReady, *number), WHITE), (refused_take(texts, refusal), self.accent().pale)]),
            Spoken::Recording(Step::Speak { take: number }) => (Text::Cancel, vec![(take(Text::TakeSpeak, *number), WHITE)]),
            Spoken::Recording(Step::Done) => (Text::Cancel, vec![(plain(Text::PhraseRecorded), WHITE)]),
            Spoken::Failed(why) => (Text::RecordPhrase, vec![(format!("{}.", capitalized(why)), self.accent().pale)]),
        };
        (texts.get(button), lines)
    }

    /// What pressing the capture button does and the text beside it, or only
    /// a text while there is nothing to press.
    fn capture_offer(&self) -> (Option<Effect>, Cow<'_, str>) {
        let only = |text: Text| (None, self.texts.get(text).into());
        match &self.daemon {
            Daemon::Unknown => (None, "".into()),
            Daemon::NotRunning => only(Text::StartDaemonToUse),
            Daemon::Running(info) => match (info.capture, &info.picked, &info.window) {
                (None, ..) => only(Text::RestartDaemonToUse),
                (_, Some(name), _) => (Some(Effect::Release), shown_name(self.texts, name)),
                (Some(false), ..) => only(Text::HyprlandOnly),
                (_, _, Some((id, name))) => (Some(Effect::Capture(*id)), shown_name(self.texts, name)),
                _ => only(Text::NoWindowToCapture),
            },
        }
    }

    /// What pressing the button beside it does, if it is there.
    fn next_offer(&self) -> Option<Effect> {
        let Daemon::Running(info) = &self.daemon else { return None };
        let name = info.picked.as_ref().or(info.window.as_ref().map(|(_, name)| name))?.clone();
        info.remembered.map(|remembered| if remembered { Effect::Forget(name) } else { Effect::Remember(name) })
    }

    /// How many small copies there are to cancel.
    fn copies(&self) -> usize {
        if let Daemon::Running(info) = &self.daemon { info.copies } else { 0 }
    }

    /// True while the settings of the small copies are shown.
    fn compresses(&self) -> bool {
        self.config.compress && self.compress_hint().is_none()
    }

    /// Size of the small screen, which has the shape of the real one.
    fn small_screen(&self) -> (f32, f32) {
        let (width, height) = if self.surface.1 > 0.0 { self.surface } else { SCREEN };
        let fit = (SCREEN.0 / width).min(SCREEN.1 / height);
        (width * fit, height * fit)
    }

    /// Size of the input overlay on the small screen.
    fn small_inputs(&self) -> (f32, f32) {
        let scale = self.small_screen().1 / picture::FRAME_HEIGHT;
        (self.layout.width * scale, self.layout.height * scale)
    }

    fn set_position(&mut self, position: [u8; 2]) -> bool {
        change(&mut self.config.input_overlay_position, position)
    }

    /// Moves the overlay's middle to a point of the panel.
    fn set_position_at(&mut self, x: f32, y: f32) -> bool {
        let Some(screen) = self.scene.stop(Stop::Position) else { return false };
        let inputs = self.small_inputs();
        let share = |at: f32, length: f32, inputs: f32| ((at - inputs / 2.0) / (length - inputs).max(1.0) * 100.0).round().clamp(0.0, 100.0) as u8;
        self.set_position([share(x - screen.x, screen.w, inputs.0), share(y - screen.y, screen.h, inputs.1)])
    }

    /// The next corner of the screen, clockwise from the one the overlay is
    /// closest to.
    fn next_corner(&mut self) -> bool {
        let [x, y] = self.config.input_overlay_position.map(|position| position >= 50);
        self.set_position(match (x, y) {
            (false, false) => [98, 3],
            (true, false) => [98, 97],
            (true, true) => [2, 97],
            (false, true) => [2, 3],
        })
    }

    /// True when taking the panel's mode would stop a recording: it is
    /// "games", and a recording runs while no game does. A daemon that has
    /// not answered yet may be in that state.
    fn stops(&self) -> bool {
        !self.config.always()
            && match &self.daemon {
                Daemon::Unknown => true,
                Daemon::NotRunning => false,
                Daemon::Running(info) => info.recording && info.game.is_empty(),
            }
    }

    /// Nothing is staged once the panel shows what is in effect.
    fn settle(&mut self) {
        if self.staged && !self.differs() {
            self.staged = false;
            if matches!(self.focus, Some(Stop::Apply | Stop::Discard)) {
                self.focus = Some(Stop::Save);
            }
        }
    }

    /// True when a change to a setting that restarts recording has to wait
    /// for the user's word: a recording runs, or the daemon has not said yet
    /// whether one does.
    fn guards(&self) -> bool {
        match &self.daemon {
            Daemon::Unknown => true,
            Daemon::NotRunning => false,
            Daemon::Running(info) => info.recording,
        }
    }

    /// Called after a setting that restarts recording changed in the panel.
    /// It is staged when a buffer is at stake, and applied otherwise.
    fn changed_recording(&mut self, soon: bool, effects: &mut Vec<Effect>) {
        if self.staged || self.guards() {
            self.staged = true;
            self.note = None;
            self.settle();
        } else {
            effects.push(if soon { Effect::ApplySoon(Scope::All) } else { Effect::Apply(Scope::All) });
        }
    }

    /// Called after the mode changed in the panel. It is staged when taking
    /// it would stop a recording, and when the daemon has not answered yet.
    /// Any other change stops nothing, so it goes out at once.
    fn changed_mode(&mut self, effects: &mut Vec<Effect>) {
        if !self.mode_differs() {
            // Set back to what runs: nothing is left to apply.
        } else if self.stops() || self.daemon == Daemon::Unknown {
            self.staged = true;
            self.note = None;
        } else {
            self.applied.record = self.config.record.clone();
            effects.push(Effect::Apply(Scope::Mode));
        }
        self.settle();
    }

    /// Holds back settings that were on their way to the daemon without a
    /// warning, because a recording has started since. True when it did.
    pub fn hold(&mut self) -> bool {
        self.staged = self.staged || (self.guards() && self.differs());
        self.rebuild();
        self.staged
    }

    /// Records that `config` has been written and handed to the daemon.
    pub fn mark_applied(&mut self, config: &Config) {
        self.applied = Config { record: config.record.clone(), ..self.applied.clone().with_recording_of(config) };
        self.settle();
        if !self.staged {
            self.config.record = self.applied.record.clone();
        }
        self.rebuild();
    }

    /// Drops the staged settings: the controls show what is in effect.
    fn discard(&mut self) {
        self.config = self.in_effect();
        self.note = None;
        self.settle();
    }

    /// The settings a write of `scope` should hold. Only a write of them
    /// all carries the settings that restart recording and a mode that
    /// waits.
    pub fn to_write(&self, scope: Scope) -> Config {
        match scope {
            Scope::All => self.config.clone(),
            Scope::Mode | Scope::InPlace => self.in_effect(),
        }
    }

    /// The staged mode stops the recording once it is applied.
    fn ends(&self) -> bool {
        self.mode_differs() && self.stops()
    }

    /// The staged settings start the recording over once they are applied.
    fn restarts(&self) -> bool {
        self.guards() && self.applied.needs_restart(&self.config)
    }

    /// What applying the staged settings costs, in words.
    fn warning(&self) -> String {
        let texts = self.texts;
        let length = match &self.daemon {
            Daemon::Running(Info { recording: true, buffered: Some(secs), .. }) => Some(length_text(texts, *secs)),
            _ => None,
        };
        // The length of the buffer is named when it is known.
        let clears = |with_length: Text, without: Text| match &length {
            Some(length) => texts.fill(with_length, &[("length", length)]),
            None => texts.get(without).to_string(),
        };
        if self.ends() {
            clears(Text::WarnStopsLength, Text::WarnStops)
        } else if self.restarts() {
            clears(Text::WarnRestartsLength, Text::WarnRestarts)
        } else if self.guards() {
            // Only a mode waits, and taking it stops nothing.
            texts.get(Text::WarnModeWaits).to_string()
        } else {
            texts.get(Text::WarnIdle).to_string()
        }
    }

    /// Shows what came of an action. A line that `Said::read` knows is said in the
    /// language of the panel, and any other one stays as it is.
    pub fn set_note(&mut self, text: &str, problem: bool) {
        self.note = Some((Note::of(text), problem));
        self.rebuild();
    }

    /// The language of the words that the panel shows.
    pub fn lang(&self) -> Lang {
        self.texts.lang()
    }

    /// Takes the words from `texts`, and the fonts for their language. Gives
    /// back the fonts from before.
    fn speak(&mut self, texts: &'static Texts) -> Fonts {
        self.texts = texts;
        let fonts = self.fonts.followed_by(texts.lang());
        std::mem::replace(&mut self.fonts, fonts)
    }

    fn rebuild(&mut self) {
        // Only when the settings ask for another language: words that were
        // given to the panel otherwise stay.
        let asked = lang::chosen(&self.config.language, self.system);
        let before = (asked != self.asked).then(|| {
            self.asked = asked;
            self.speak(Texts::of(asked))
        });
        // Nothing is seen before the panel has a surface. Until then the fonts
        // are read, and whoever opens the panel goes on meanwhile.
        if self.surface == (0.0, 0.0) {
            return;
        }
        let scene = self.compose();
        // The new fonts have taken over what both need, so that only the rest is
        // freed.
        drop(before);
        self.stale |= scene != self.scene;
        self.scene = scene;
    }

    fn recording(&self) -> bool {
        matches!(&self.daemon, Daemon::Running(info) if info.recording)
    }

    /// Whether the panel may set the key: a daemon from before recordings, or
    /// before the shorter clips and screenshots, rejects a config file that
    /// names theirs.
    fn shown_key(&self, action: Action) -> bool {
        match action {
            Action::Save | Action::Overlay => true,
            Action::Record => !matches!(&self.daemon, Daemon::Running(info) if info.film.is_none()),
            Action::SaveShort | Action::SaveMedium | Action::Screenshot => self.knows_clips(),
        }
    }

    /// Whether the daemon that runs, or the next one, knows the shorter clips,
    /// screenshots and whether a clip empties the buffer.
    fn knows_clips(&self) -> bool {
        !matches!(&self.daemon, Daemon::Running(info) if !info.clips)
    }

    /// Seconds in the file that is being recorded.
    fn filmed(&self) -> Option<u32> {
        match &self.daemon {
            Daemon::Running(info) => info.film.flatten(),
            _ => None,
        }
    }

    /// Whether there is a daemon that records to a file when it is asked.
    fn films(&self) -> bool {
        matches!(&self.daemon, Daemon::Running(info) if info.film.is_some())
    }

    /// The headline, the game, and the detail below them.
    fn status(&self) -> (&'static str, String, String) {
        let texts = self.texts;
        match &self.daemon {
            Daemon::Unknown => (texts.get(Text::Idle), String::new(), String::new()),
            Daemon::NotRunning => (texts.get(Text::DaemonNotRunning), String::new(), texts.get(Text::HowToStartDaemon).to_string()),
            Daemon::Running(info) => {
                let said = info.state.as_ref().and_then(|state| state.sentence(texts, info.buffered));
                // The line of a daemon from before the codes, in its English.
                let detail = said.unwrap_or_else(|| capitalized(info.status.strip_prefix("recording ").unwrap_or(&info.status)));
                (texts.get(if info.recording { Text::Recording } else { Text::Idle }), shown_name(texts, &info.game).into_owned(), detail)
            }
        }
    }

    /// What the daemon says about a hotkey, and whether that is a problem.
    fn key_note(&self, action: Action) -> Option<(String, bool)> {
        self.key_note_in(self.texts, action)
    }

    /// The same in the words of `texts`.
    fn key_note_in(&self, texts: &Texts, action: Action) -> Option<(String, bool)> {
        let Daemon::Running(info) = &self.daemon else { return None };
        // `save key ALT+F10: registered with Hyprland`
        let (key, state) = info.keys[action as usize].split_once(": ")?;
        let what_to_do = state.strip_prefix("not registered, ").filter(|rest| rest.starts_with("add to ") || rest.starts_with("bind "));
        let keys = key.rsplit(' ').next().unwrap_or_default();
        if let Some(code) = &info.key_states[action as usize] {
            return code.problem(texts, keys).map(|problem| (problem, true));
        }
        // A daemon from before the codes: its line, in its English.
        match (state, what_to_do) {
            ("not set", _) => None,
            // Two keys share a row, so what is wrong names the one it is about.
            (_, Some(what_to_do)) => Some((capitalized(what_to_do), true)),
            _ if state.starts_with("registered") => Some((capitalized(state), false)),
            _ => Some((format!("{keys} is {state}"), true)),
        }
    }

    /// What a running recording holds, and whether that is less than the
    /// mode asks for: the whole screen in place of the game's window.
    fn source_note(&self) -> Option<(&'static str, bool)> {
        let Daemon::Running(info) = &self.daemon else { return None };
        let source = info.source.as_deref().filter(|_| info.recording)?;
        match (&info.picked, source) {
            (Some(_), "window") => Some((self.texts.get(Text::RecordsPickedWindow), false)),
            (Some(_), "waiting") => Some((self.texts.get(Text::RecordsBlackUntilPicture), false)),
            _ => hint(self.texts, source),
        }
    }

    fn compose(&self) -> Scene {
        let (fonts, texts) = (&self.fonts, self.texts);
        let mut sketch = Sketch { fonts, texts, accent: self.accent(), scene: Scene::default(), hover: self.hover, side: PAD };
        let right = WIDTH - PAD;
        let wide = WIDTH - 2.0 * PAD;
        let mut y = 30.0;

        let horse = Rect::new(PAD, y + 18.0 - HORSE / 2.0, HORSE * Stencil::horse().aspect(), HORSE);
        sketch.whole(|sketch| {
            sketch.scene.items.push(Item::Horse { rect: horse });
            sketch.text(Face::Wordmark, 34.0, horse.right() + 14.0, y + 18.0, WHITE, "Renver");
        });
        // The buttons end at the margin, and a longer word moves what is left
        // of it.
        let label = texts.get(Text::Close);
        let width = (fonts.width(Face::SemiBold, 14.0, label) + 28.0).max(72.0);
        let close = Rect::new(right - width, y + 2.0, width, CONTROL);
        sketch.button(Stop::Close, Control::Close, close, label);
        let label = texts.get(Text::ReportABug);
        let report = fonts.width(Face::SemiBold, 14.0, label) + 28.0;
        sketch.button(Stop::Report, Control::Report, Rect::new(close.x - 10.0 - report, close.y, report, CONTROL), label);
        let more = texts.get(if self.more { Text::Back } else { Text::MoreOptions });
        let width = fonts.width(Face::SemiBold, 14.0, more) + 28.0;
        let page = Rect::new(close.x - 20.0 - report - width, close.y, width, CONTROL);
        sketch.button(Stop::More, Control::More, page, more);
        // The languages are on both pages, behind an icon that needs no words.
        let icon = Rect::new(page.x - 10.0 - CONTROL, close.y, CONTROL, CONTROL);
        sketch.ring(icon, 1.0, if self.languages || sketch.hovers(Control::Languages) { WHITE } else { LINE });
        sketch.scene.items.push(Item::Translate { rect: icon.grown(-7.0) });
        sketch.control(Control::Languages, icon);
        sketch.scene.stops.push((Stop::Language, icon));
        y += 36.0 + 18.0;

        let (headline, game, detail) = self.status();
        let light = Rect::new(PAD, y + 5.0, 10.0, 10.0);
        if self.recording() {
            sketch.pill(light, self.accent().main);
        } else {
            sketch.ring(light, 2.0, WHITE);
        }
        let after = PAD + 20.0 + sketch.text(Face::SemiBold, 15.0, PAD + 20.0, y + 10.0, WHITE, headline) + 10.0;
        // The button that cancels the small copies lines up with the controls
        // below, or follows the name of the game.
        let copies = self.copies();
        let left = texts.count(if game.is_empty() { Text::CopiesLeft } else { Text::CopiesWait }, copies as u64, &[]);
        let cancel_text = texts.get(Text::CancelCompressing);
        let button = fonts.width(Face::SemiBold, 14.0, cancel_text) + 28.0;
        let taken = if copies > 0 { 20.0 + button + 12.0 + fonts.width(Face::Regular, 13.0, &left) } else { 0.0 };
        let mut end = after;
        if let Some(game) = fonts.wrap(Face::Regular, 15.0, &game, right - after - taken, 1).first() {
            end += sketch.text(Face::Regular, 15.0, after, y + 10.0, self.accent().pale, game);
        }
        if copies > 0 {
            let cancel = Rect::new((end + 20.0).max(sketch.column()), y - 4.0, button, 28.0);
            sketch.button(Stop::Cancel, Control::Cancel, cancel, cancel_text);
            sketch.text(Face::Regular, 13.0, cancel.right() + 12.0, y + 10.0, GREY, &left);
        }
        y += 20.0 + 8.0;
        // Two lines are kept free, so the controls below do not move when
        // the detail grows or shrinks.
        for (line, text) in fonts.wrap(Face::Regular, 13.0, &detail, wide, 2).iter().enumerate() {
            sketch.text(Face::Regular, 13.0, PAD, y + 9.0 + 19.0 * line as f32, GREY, text);
        }
        y += 38.0 + 14.0;
        sketch.pill(Rect::new(PAD, y, wide, 1.0), LINE);
        y += 1.0 + 24.0;

        // Both pages are as tall as the taller of them, so that the button
        // which changes the page stays below the pointer.
        let mut unseen = Sketch { fonts, texts, accent: self.accent(), scene: Scene::default(), hover: None, side: PAD };
        y = if self.more { self.compose_more(&mut sketch, y).max(self.compose_settings(&mut unseen, y)) } else { self.compose_settings(&mut sketch, y).max(self.compose_more(&mut unseen, y)) };

        y += 4.0;
        sketch.pill(Rect::new(PAD, y, wide, 1.0), LINE);
        y += 1.0 + 22.0;

        // Staged settings: what applying them costs, and the two ways out.
        if self.staged {
            let clears = self.ends() || self.restarts();
            for line in fonts.wrap(Face::Regular, 14.0, &self.warning(), wide, 3) {
                sketch.text(Face::Regular, 14.0, PAD, y + 8.0, if clears { self.accent().pale } else { WHITE }, &line);
                y += 20.0;
            }
            y += 10.0;
            let label = texts.get(if clears { Text::ApplyAndClearBuffer } else { Text::Apply });
            let apply = Rect::new(PAD, y, fonts.width(Face::SemiBold, 14.0, label) + 36.0, CONTROL + 4.0);
            sketch.pill(apply, self.accent().deep);
            if sketch.hovers(Control::Apply) {
                sketch.ring(apply, 2.0, self.accent().pale);
            }
            sketch.centered(Face::SemiBold, 14.0, apply, WHITE, label);
            sketch.control(Control::Apply, apply);
            sketch.scene.stops.push((Stop::Apply, apply));
            let label = texts.get(Text::DiscardChanges);
            let discard = Rect::new(apply.right() + 10.0, y, fonts.width(Face::SemiBold, 14.0, label) + 36.0, CONTROL + 4.0);
            sketch.button(Stop::Discard, Control::Discard, discard, label);
            y += apply.h + 22.0;
        }

        let label = texts.get(Text::SaveClip);
        let save = Rect::new(PAD, y, (fonts.width(Face::SemiBold, 15.0, label) + 58.0).max(128.0), 44.0);
        let (fill, ink) = match (self.recording(), sketch.hovers(Control::Save)) {
            (false, _) => (LINE, GREY),
            (true, true) => (self.accent().pale, BLACK),
            (true, false) => (self.accent().main, BLACK),
        };
        sketch.pill(save, fill);
        sketch.centered(Face::SemiBold, 15.0, save, ink, label);
        sketch.control(Control::Save, save);
        sketch.scene.stops.push((Stop::Save, save));
        let mut buttons = save.right();
        if self.films() {
            let filmed = self.filmed();
            let stop = |time: &str| texts.fill(Text::StopRecording, &[("time", time)]);
            let start = || texts.get(Text::StartRecording).to_string();
            let label = filmed.map_or_else(start, |secs| stop(&clock(secs)));
            // Wide enough for the time, so that it does not grow with each second.
            let widest = filmed.map_or_else(start, |_| stop("0:00:00"));
            let width = fonts.width(Face::SemiBold, 15.0, &widest) + 44.0;
            let film = Rect::new(buttons + 10.0, y, width, 44.0);
            match filmed {
                Some(_) => sketch.ring(film, 2.0, if sketch.hovers(Control::Film) { WHITE } else { self.accent().main }),
                None => sketch.ring(film, 1.0, if sketch.hovers(Control::Film) { WHITE } else { LINE }),
            }
            sketch.centered(Face::SemiBold, 15.0, film, WHITE, &label);
            sketch.control(Control::Film, film);
            sketch.scene.stops.push((Stop::Film, film));
            buttons = film.right();
        }
        let said = self.note.as_ref().map(|(note, problem)| (note.words(texts), if *problem { self.accent().pale } else { WHITE }));
        let (note, ink) = match &said {
            Some((note, ink)) => (note.as_str(), *ink),
            None if self.capture.is_some() => (texts.get(Text::EscCancelsKey), GREY),
            None if self.staged => (texts.get(Text::EscDropsChanges), GREY),
            None => (texts.get(Text::EscCloses), GREY),
        };
        let lines = note_lines(fonts, note, right - buttons - 18.0);
        for (line, text) in lines.iter().enumerate() {
            let middle = save.middle() + 18.0 * (line as f32 - (lines.len() as f32 - 1.0) / 2.0);
            sketch.text(Face::Regular, 13.0, buttons + 18.0, middle, ink, text);
        }
        y += save.h + 30.0;

        if let Some(rect) = self.focus.and_then(|stop| sketch.scene.stop(stop)) {
            sketch.ring(rect.grown(4.0), 2.0, self.accent().pale);
        }
        sketch.scene.height = y;
        if self.listing {
            self.compose_displays(&mut sketch);
        }
        if self.languages {
            self.compose_languages(&mut sketch);
        }
        if texts.lang().rtl() { mirrored(sketch.scene, fonts) } else { sketch.scene }
    }

    /// The open list of displays, over everything else.
    fn compose_displays(&self, sketch: &mut Sketch) {
        let Some(below) = sketch.scene.stop(Stop::Display) else { return };
        let displays = self.displays();
        let (chosen, runs) = (Self::display_of(displays, &self.config), Self::display_of(displays, &self.applied));
        let labels: Vec<Line> = displays.iter().map(|display| self.fonts.wrap(Face::SemiBold, 14.0, &shown_name(sketch.texts, &display.label), SIDE - sketch.texts.labels() - 40.0, 1).into_iter().next().unwrap_or_default()).collect();
        let width = labels.iter().map(|label| self.fonts.width(Face::SemiBold, 14.0, label) + 40.0).fold(below.w, f32::max);
        let list = Rect::new(below.x, below.bottom() + 6.0, width, labels.len() as f32 * CONTROL + 12.0);
        let rows = labels.iter().enumerate().map(|(index, label)| (Control::Display(index), label.into(), Mark::of(chosen == Some(index), runs == Some(index))));
        sketch.open_list(list, Control::Displays, rows.collect());
    }

    /// The open list of languages, over everything else. Where none can be
    /// chosen it says why, and nothing else.
    fn compose_languages(&self, sketch: &mut Sketch) {
        let Some(icon) = sketch.scene.stop(Stop::Language) else { return };
        // The icon stands where the words of the buttons leave it. The list
        // takes whole units, or its edges would be soft.
        let below = |width: f32, rows: usize| Rect::new(icon.right().round() - width.ceil(), icon.bottom() + 6.0, width.ceil(), rows as f32 * CONTROL + 12.0);
        if let Some(why) = self.language_hint() {
            let list = below(self.fonts.width(Face::Regular, 13.0, why) + 40.0, 1);
            sketch.open_list(list, Control::Languages, Vec::new());
            sketch.text(Face::Regular, 13.0, list.x + 20.0, list.middle(), GREY, why);
            return;
        }
        let labels: Vec<&str> = std::iter::once(sketch.texts.get(Text::SystemLanguage)).chain(Lang::ALL.iter().map(|lang| lang.own_name())).collect();
        self.fonts.begin(Face::SemiBold, &labels);
        let width = labels.iter().map(|label| self.fonts.width(Face::SemiBold, 14.0, *label) + 40.0).fold(0.0, f32::max);
        let chosen = Self::language_row(&self.config);
        let rows = labels.iter().enumerate().map(|(row, label)| (Control::Language(row), (*label).into(), if chosen == Some(row) { Mark::On } else { Mark::Off }));
        sketch.open_list(below(width, labels.len()), Control::Languages, rows.collect());
    }

    /// The settings in two columns below `top`. Returns where they end.
    fn compose_settings(&self, sketch: &mut Sketch, top: f32) -> f32 {
        let (fonts, texts) = (&self.fonts, sketch.texts);
        // The left side.
        let mut y = top;
        let (column, right) = (sketch.column(), PAD + SIDE);
        let running = &self.applied;
        {
            sketch.label(y, texts.get(Text::Record));
            match self.lock() {
                // Nothing to press: what runs, when that is known, and why.
                Some((always, why)) => {
                    let mut x = column;
                    if always {
                        let rect = Rect::new(x, y, fonts.width(Face::SemiBold, 14.0, mode_label(texts, "always")) + 28.0, CONTROL);
                        sketch.pill(rect, self.accent().main);
                        sketch.centered(Face::SemiBold, 14.0, rect, BLACK, mode_label(texts, "always"));
                        x = rect.right() + 12.0;
                    }
                    sketch.text(Face::Regular, 13.0, x, y + CONTROL / 2.0, GREY, why);
                }
                None => {
                    let modes = RECORD_MODES.iter().enumerate().map(|(index, mode)| (Control::Record(index), mode_label(texts, mode).to_string(), Mark::of(*mode == self.config.record, *mode == running.record)));
                    sketch.choices(y, Stop::Record, modes.collect());
                }
            }
            y += CONTROL + 6.0;
            // The line is kept free while nothing records, so the controls below
            // do not move when a recording starts.
            if let Some((note, problem)) = self.source_note() {
                sketch.text(Face::Regular, 13.0, column, y + 9.0, if problem { self.accent().pale } else { GREY }, note);
            }
            y += 18.0 + 16.0;
        }

        let displays = self.displays();
        if !displays.is_empty() {
            sketch.label(y, texts.get(Text::Display));
            let (chosen, runs) = (Self::display_of(displays, &self.config), Self::display_of(displays, running));
            let text = chosen.map_or(texts.get(Text::ChooseADisplay).into(), |index| shown_name(texts, &displays[index].label));
            let text = fonts.wrap(Face::SemiBold, 14.0, &text, SIDE - texts.labels() - LIST_EDGES, 1).into_iter().next().unwrap_or_default();
            let rect = Rect::new(column, y, fonts.width(Face::SemiBold, 14.0, &text) + LIST_EDGES, CONTROL);
            let mark = Mark::of(true, chosen == runs);
            match mark {
                Mark::Staged => sketch.ring(rect, 2.0, self.accent().main),
                _ => sketch.ring(rect, 1.0, if self.listing || sketch.hovers(Control::Displays) { WHITE } else { LINE }),
            }
            sketch.text(Face::SemiBold, 14.0, rect.x + 14.0, rect.middle(), WHITE, &text);
            sketch.scene.items.push(Item::Arrow { x: rect.right() - 19.0, y: rect.middle(), up: self.listing });
            sketch.control(Control::Displays, rect);
            sketch.scene.stops.push((Stop::Display, rect));
            y += ROW;
        }

        let (offer, text) = self.capture_offer();
        if let Some(offer) = offer {
            // The two buttons fill the row, so the name goes below the label.
            sketch.label(y - 9.0, texts.get(Text::ThisWindow));
            if let Some(name) = fonts.wrap(Face::Regular, 13.0, &text, texts.labels() - 12.0, 1).first() {
                sketch.text(Face::Regular, 13.0, PAD, y + CONTROL / 2.0 + 10.0, GREY, name);
            }
            let label = texts.get(if offer == Effect::Release { Text::StopCapturing } else { Text::CaptureUntilItCloses });
            let rect = Rect::new(column, y, fonts.width(Face::SemiBold, 14.0, label) + 28.0, CONTROL);
            sketch.button(Stop::Capture, Control::Capture, rect, label);
            if let Some(next) = self.next_offer() {
                let label = texts.get(if matches!(next, Effect::Forget(_)) { Text::StopDetecting } else { Text::DetectNextTime });
                sketch.button(Stop::Next, Control::Next, Rect::new(rect.right() + 8.0, y, fonts.width(Face::SemiBold, 14.0, label) + 28.0, CONTROL), label);
            }
        } else {
            sketch.label(y, texts.get(Text::ThisWindow));
            sketch.text(Face::Regular, 13.0, column, y + CONTROL / 2.0, GREY, &*text);
        }
        y += ROW;

        sketch.text(Face::SemiBold, 15.0, PAD, y + 11.0, WHITE, texts.get(Text::BufferLength));
        let length = sketch.text_ending(Face::SemiBold, 15.0, right, y + 11.0, WHITE, &length_text(texts, self.config.duration_secs));
        sketch.text_ending(Face::Regular, 13.0, right - length - 12.0, y + 11.0, GREY, &memory_text(texts, &self.config));
        y += 22.0 + 10.0;
        let slider = Rect::new(PAD, y, SIDE, 28.0);
        let track = Rect::new(PAD, y + 11.0, SIDE, 6.0);
        let share = (self.config.duration_secs - MIN_SECS) as f32 / (MAX_SECS - MIN_SECS) as f32;
        let centre = KNOB_START + share * KNOB_TRAVEL;
        let knob = Rect::new(centre - KNOB / 2.0, y + 4.0, KNOB, KNOB);
        sketch.pill(track, LINE);
        sketch.pill(Rect::new(track.x, track.y, centre - track.x, track.h), self.accent().deep);
        sketch.pill(knob, self.accent().main);
        if self.drag == Some(Control::Length) || sketch.hovers(Control::Length) {
            sketch.ring(knob.grown(3.0), 2.0, WHITE);
        }
        sketch.control(Control::Length, slider);
        sketch.scene.stops.push((Stop::Length, slider));
        y += 28.0 + 4.0;
        sketch.text(Face::Regular, 13.0, PAD, y + 8.0, GREY, &length_text(texts, MIN_SECS));
        sketch.text_ending(Face::Regular, 13.0, right, y + 8.0, GREY, &length_text(texts, MAX_SECS));
        y += 16.0 + 22.0;

        sketch.label(y, texts.get(Text::FrameRate));
        let fps = fps_choices(self.config.fps).into_iter().map(|fps| (Control::Fps(fps), fps.to_string(), Mark::of(fps == self.config.fps, fps == running.fps)));
        sketch.choices(y, Stop::Fps, fps.collect());
        y += ROW;

        sketch.label(y, texts.get(Text::BitrateLabel));
        let steps = Rect::new(column, y, 104.0 + 2.0 * CONTROL, CONTROL);
        let bitrate = self.config.bitrate_mbps;
        let staged = bitrate != running.bitrate_mbps;
        Self::compose_steps(sketch, Stop::Bitrate, Control::Bitrate, steps, [bitrate == 1, bitrate == MAX_BITRATE], &texts.fill(Text::Bitrate, &[("n", &bitrate.to_string())]), if staged { self.accent().pale } else { WHITE });
        if staged {
            sketch.text(Face::Regular, 13.0, steps.right() + 12.0, steps.middle(), GREY, &texts.fill(Text::BitrateNow, &[("n", &running.bitrate_mbps.to_string())]));
        }
        y += ROW;

        sketch.label(y, texts.get(Text::Codec));
        let codecs = CODECS.iter().enumerate().map(|(index, codec)| (Control::Codec(index), codec_label(codec).to_string(), Mark::of(*codec == self.config.codec, *codec == running.codec)));
        sketch.choices(y, Stop::Codec, codecs.collect());
        y += ROW;

        // Each track is on or off by itself, so each keeps its outline. The
        // four of them end at the right margin.
        sketch.label(y, texts.get(Text::AudioTracks));
        let mut x = column;
        for track in Track::ALL.into_iter().filter(|track| self.offers(*track)) {
            let (control, text) = (Control::Track(track), track_label(texts, track));
            let mark = Mark::of(self.config.audio_tracks.contains(&track), running.audio_tracks.contains(&track));
            let rect = Rect::new(x, y, fonts.width(Face::SemiBold, 14.0, text) + 26.0, CONTROL);
            match (mark, sketch.hovers(control)) {
                (Mark::On, hovered) => sketch.pill(rect, if hovered { self.accent().pale } else { self.accent().main }),
                (Mark::Staged, _) => sketch.ring(rect, 2.0, self.accent().main),
                (Mark::Leaving, _) => sketch.pill(rect, self.accent().deep),
                (Mark::Off, hovered) => sketch.ring(rect, 1.0, if hovered { WHITE } else { LINE }),
            }
            sketch.centered(Face::SemiBold, 14.0, rect, mark.ink(GREY, self.accent()), text);
            sketch.control(control, rect);
            sketch.scene.stops.push((Stop::Track(track), rect));
            x = rect.right() + 8.0;
        }
        y += CONTROL + 6.0;
        if self.lacks_discord() {
            sketch.text(Face::Regular, 13.0, column, y + 9.0, GREY, texts.get(Text::RestartDaemonForDiscord));
            y += 18.0;
        }
        y += ROW - CONTROL - 6.0;

        // The keys share their rows, so that more of them do not make the
        // panel taller.
        for pair in KEYS {
            for ((action, label), x) in pair.into_iter().zip([PAD, PAD + SIDE - KEY_HALF]).filter(|((action, _), _)| self.shown_key(*action)) {
                self.compose_key(sketch, action, texts.get(label), x, y);
            }
            // What is wrong with them has the whole width. That a key works
            // needs no words.
            let mut below = y + CONTROL + 6.0;
            for (action, _) in pair.into_iter().filter(|(action, _)| self.shown_key(*action) && self.capture != Some(*action)) {
                if let Some((note, true)) = self.key_note(action) {
                    // A language that needs fewer lines leaves the others
                    // free, so that the panel is as tall as the English one.
                    let english = self.key_note_in(Texts::of(Lang::En), action).map_or(0, |(note, _)| fonts.wrap(Face::Regular, 13.0, &note, SIDE, 3).len());
                    below = sketch.note(PAD, below, SIDE, self.accent().pale, &note).max(below + 18.0 * english as f32);
                }
            }
            y = below + ROW - CONTROL - 6.0;
        }
        let left_end = y;

        // The right side.
        y = top;
        sketch.side = RIGHT_SIDE;
        let (column, right) = (sketch.column(), RIGHT_SIDE + SIDE);
        if self.knows_clips() {
            y = self.compose_clips(sketch, y);
        }
        sketch.label(y, texts.get(Text::InputOverlay));
        match self.inputs_hint() {
            Some(why) => {
                sketch.text(Face::Regular, 13.0, column, y + CONTROL / 2.0, GREY, why);
            }
            None => {
                sketch.plain_choices(y, Stop::Inputs, Control::Inputs, self.config.input_overlay, [(false, texts.get(Text::Off)), (true, texts.get(Text::On))]);
            }
        }
        if self.places_inputs() {
            y += CONTROL + 6.0;
            let problem = match &self.daemon {
                Daemon::Running(info) => info.input_problem.as_deref(),
                _ => None,
            };
            let (width, height) = self.small_screen();
            let screen = Rect::new(column, y, width, height);
            let held = self.drag == Some(Control::Position) || sketch.hovers(Control::Position);
            let (w, h) = self.small_inputs();
            let [across, down] = self.config.input_overlay_position.map(|position| position as f32 / 100.0);
            sketch.whole(|sketch| {
                sketch.scene.items.push(Item::Screen { rect: screen, color: if held { WHITE } else { GREY } });
                sketch.pill(Rect::new(screen.x + (width - w) * across, screen.y + (height - h) * down, w, h), self.config.colors(self.layout.colors).held);
                sketch.control(Control::Position, screen);
                sketch.scene.stops.push((Stop::Position, screen));
            });
            let beside = screen.right() + 14.0;
            let (about, color) = match problem {
                Some(problem) => (capitalized(problem), self.accent().pale),
                None => (texts.get(Text::DragToMove).to_string(), GREY),
            };
            let end = sketch.lines(beside, y, right - beside, color, &about, 5);
            y = end.max(y + height) + ROW - CONTROL;
            sketch.label(y, texts.get(Text::OverlayTheme));
            sketch.plain_choices(y, Stop::Theme, Control::Theme, self.config.input_overlay_theme, THEMES.map(|(theme, text)| (theme, texts.get(text))));
        }
        y += ROW;

        sketch.label(y, texts.get(Text::AutoCompress));
        match self.compress_hint() {
            Some(why) => {
                sketch.text(Face::Regular, 13.0, column, y + CONTROL / 2.0, GREY, why);
            }
            None => {
                sketch.plain_choices(y, Stop::Compress, Control::Compress, self.config.compress, [(false, texts.get(Text::Off)), (true, texts.get(Text::On))]);
            }
        }
        if self.compresses() {
            let size = self.config.compress_size_mb;
            if let Some(secs) = good_secs(size) {
                sketch.text(Face::Regular, 13.0, column, y + CONTROL + 6.0 + 9.0, self.accent().pale, &texts.fill(Text::SizeWarning, &[("secs", &secs.to_string()), ("size", &size.to_string())]));
                y += 18.0;
            }
            sketch.text(Face::Regular, 13.0, column, y + CONTROL + 6.0 + 9.0, GREY, texts.get(Text::CopiesAfterGame));
            y += 18.0;
            y += ROW;
            sketch.label(y, texts.get(Text::FitInto));
            sketch.plain_choices(y, Stop::Size, Control::Size, size, COMPRESS_SIZES.map(|size| (size, texts.fill(Text::Megabytes, &[("n", &size.to_string())]))));
            y += ROW;
            sketch.label(y, texts.get(Text::EncodeOn));
            let encoders = Encoder::ALL.map(|encoder| (encoder, if encoder == Encoder::Cpu { "CPU" } else { "GPU" }));
            sketch.plain_choices(y, Stop::Encoder, Control::Encoder, self.config.compress_encoder, encoders);
            sketch.text(Face::Regular, 13.0, column, y + CONTROL + 6.0 + 9.0, GREY, texts.get(Text::GpuOrCpu));
            y += ROW + 18.0;
            sketch.label(y, texts.get(Text::Original));
            sketch.plain_choices(y, Stop::Original, Control::Original, self.config.keep_original, [(true, texts.get(Text::Keep)), (false, texts.get(Text::Discard))]);
        }
        y += ROW;

        y.max(left_end)
    }

    /// The key of `action` in the half of a row that starts at `x`.
    fn compose_key(&self, sketch: &mut Sketch, action: Action, label: &str, x: f32, y: f32) {
        let (control, waiting) = (Control::Key(action), self.capture == Some(action));
        let rect = Rect::new(x + KEY_HALF - KEY_BUTTON, y, KEY_BUTTON, CONTROL);
        sketch.text(Face::SemiBold, 15.0, x, rect.middle(), WHITE, label);
        let word = |text: Text| sketch.texts.get(text).to_string();
        let (text, short, ink) = match self.config.key(action) {
            _ if waiting => (word(Text::PressKeys), word(Text::PressKeys), self.accent().pale),
            Some(combo) => (combo.spaced(), combo.to_string(), WHITE),
            None => (word(Text::NoKey), word(Text::NoKey), GREY),
        };
        // Long combinations are written closer together, long words smaller,
        // and both are cut at last.
        let room = KEY_BUTTON - 16.0;
        let (size, text) = match self.fonts.width(Face::SemiBold, 14.0, &text) <= room {
            true => (14.0, Line::from(text)),
            false => (12.0, self.fonts.wrap(Face::SemiBold, 12.0, &short, room, 1).into_iter().next().unwrap_or_default()),
        };
        match waiting {
            true => sketch.ring(rect, 2.0, self.accent().pale),
            false => sketch.ring(rect, 1.0, if sketch.hovers(control) { WHITE } else { LINE }),
        }
        sketch.centered(Face::SemiBold, size, rect, ink, &text);
        sketch.control(control, rect);
        sketch.scene.stops.push((Stop::Key(action), rect));
    }

    /// A value between a button that lowers it and one that raises it. `ends`
    /// says which of the two do nothing any more.
    fn compose_steps(sketch: &mut Sketch, stop: Stop, control: fn(i32) -> Control, area: Rect, ends: [bool; 2], text: &str, ink: Color) {
        for (direction, x, end) in [(-1, area.x, ends[0]), (1, area.right() - CONTROL, ends[1])] {
            let (control, rect) = (control(direction), Rect::new(x, area.y, CONTROL, CONTROL));
            sketch.ring(rect, 1.0, if sketch.hovers(control) && !end { WHITE } else { LINE });
            let (centre, middle, color) = (rect.x + rect.w / 2.0, rect.middle(), if end { LINE } else { WHITE });
            sketch.pill(Rect::new(centre - 5.5, middle - 1.0, 11.0, 2.0), color);
            if direction > 0 {
                sketch.pill(Rect::new(centre - 1.0, middle - 5.5, 2.0, 11.0), color);
            }
            sketch.control(control, rect);
        }
        // A long value is set smaller, to keep 4 units from each button.
        let room = area.w - 2.0 * (CONTROL + 4.0);
        let size = [14.0, 13.0].into_iter().find(|size| sketch.fonts.width(Face::SemiBold, *size, text) <= room).unwrap_or(12.0);
        sketch.centered(Face::SemiBold, size, area, ink, text);
        sketch.scene.stops.push((stop, area));
    }

    /// The lengths of the shorter clips and what a clip leaves in the buffer,
    /// below `top`. Returns where they end.
    fn compose_clips(&self, sketch: &mut Sketch, top: f32) -> f32 {
        let texts = sketch.texts;
        let (mut y, mut x) = (top, sketch.column());
        sketch.label(y, texts.get(Text::ShortAndMedium));
        let controls: [(Clip, fn(i32) -> Control); 2] = [(Clip::Short, |by| Control::ClipLength(Clip::Short, by)), (Clip::Medium, |by| Control::ClipLength(Clip::Medium, by))];
        for (clip, control) in controls {
            let secs = self.config.clip_secs(clip).unwrap_or_default();
            let steps = Rect::new(x, y, 140.0, CONTROL);
            Self::compose_steps(sketch, Stop::ClipLength(clip), control, steps, [secs == MIN_SECS, secs == MAX_SECS], &length_text(texts, secs), WHITE);
            x = sketch.side + SIDE - steps.w;
        }
        y += ROW;
        sketch.label(y, texts.get(Text::AfterAClip));
        sketch.plain_choices(y, Stop::Fresh, Control::Fresh, self.config.clip_clears_buffer, [(true, texts.get(Text::StartFresh)), (false, texts.get(Text::KeepBuffer))]);
        let note = texts.get(if self.config.clip_clears_buffer { Text::NextClipStartsAfterThis } else { Text::ClipsCanOverlap });
        sketch.note(sketch.column(), y + CONTROL + 6.0, SIDE - texts.labels(), GREY, note) + ROW - CONTROL - 6.0
    }

    /// The page with more options below `top`: the colours of the input
    /// overlay, notifications, and the phrase that saves a clip. Returns where
    /// it ends.
    fn compose_more(&self, sketch: &mut Sketch, top: f32) -> f32 {
        let texts = sketch.texts;
        let below = self.compose_scheme(sketch, top);
        let mut y = self.compose_colors(sketch, top).max(below);
        if self.lets_notifications() {
            sketch.label(y, texts.get(Text::Notifications));
            let on = self.config.notifications_in_clips;
            sketch.plain_choices(y, Stop::Notifications, Control::Notifications, on, [(false, texts.get(Text::KeepOut)), (true, texts.get(Text::LetIn))]);
            let x = sketch.scene.stop(Stop::Notifications).map_or(sketch.column(), |rect| rect.right() + 16.0);
            sketch.beside(x, y, &[(texts.get(if on { Text::NotificationsLetIn } else { Text::NotificationsKeptOut }), GREY)]);
            y += ROW;
        }
        self.compose_voice(sketch, y)
    }

    /// The colours of the windows, beside the first row below `top`, and
    /// beside the second one what they lack. Returns where that ends.
    fn compose_scheme(&self, sketch: &mut Sketch, top: f32) -> f32 {
        if !self.lets_scheme() {
            return top;
        }
        let texts = sketch.texts;
        let side = std::mem::replace(&mut sketch.side, RIGHT_SIDE);
        sketch.label(top, texts.get(Text::WindowColors));
        sketch.plain_choices(top, Stop::Scheme, Control::Scheme, self.config.theme, SCHEMES.map(|(scheme, text)| (scheme, texts.get(text))));
        let lacking = self.config.theme == Scheme::System && self.system_accent.is_none();
        if lacking {
            sketch.beside(sketch.column(), top + ROW, &[(texts.get(Text::NoSystemColors), self.accent().pale)]);
        }
        sketch.side = side;
        top + if lacking { 2.0 * ROW } else { ROW }
    }

    /// The phrase that saves a clip, below `top`. Returns where it ends.
    fn compose_voice(&self, sketch: &mut Sketch, top: f32) -> f32 {
        let texts = sketch.texts;
        let (mut y, column) = (top, sketch.column());
        sketch.label(y, texts.get(Text::ClipByVoice));
        if let Some(why) = self.voice_hint() {
            sketch.text(Face::Regular, 13.0, column, y + CONTROL / 2.0, GREY, why);
            return y + ROW;
        }
        // Where the text beside a control starts.
        let after = |sketch: &Sketch, stop: Stop| sketch.scene.stop(stop).map_or(column, |rect| rect.right() + 16.0);
        sketch.plain_choices(y, Stop::Voice, Control::Voice, self.config.voice_clip, [(false, texts.get(Text::Off)), (true, texts.get(Text::On))]);
        // Why the daemon does not listen. The row of the phrase says it
        // already when the panel found the same.
        let problem = match &self.daemon {
            Daemon::Running(info) if self.config.voice_clip && !matches!(self.phrase, Spoken::Failed(_)) => {
                info.voice_problem.as_deref().map(|why| format!("{}.", capitalized(why)))
            }
            _ => None,
        };
        let x = after(sketch, Stop::Voice);
        let about = match &problem {
            Some(problem) => (problem.as_str(), self.accent().pale),
            None => (texts.get(Text::SayYourPhrase), GREY),
        };
        sketch.beside(x, y, &[(texts.get(Text::Experimental), WHITE), about]);
        y += ROW;
        if !self.voices() {
            return y;
        }

        sketch.label(y, texts.get(Text::Phrase));
        let (label, lines) = self.phrase_texts();
        let button = Rect::new(column, y, self.fonts.width(Face::SemiBold, 14.0, label) + 28.0, CONTROL);
        sketch.button(Stop::Phrase, Control::Phrase, button, label);
        let mut x = button.right() + 16.0;
        // Lit while the phrase is to be said, like the light of a recording.
        if let Spoken::Recording(step) = &self.phrase {
            let light = Rect::new(x, button.middle() - 5.0, 10.0, 10.0);
            match step {
                Step::Speak { .. } => sketch.pill(light, self.accent().main),
                _ => sketch.ring(light, 2.0, WHITE),
            }
            x += 20.0;
        }
        let lines: Vec<(&str, Color)> = lines.iter().map(|(text, color)| (text.as_str(), *color)).collect();
        sketch.beside(x, y, &lines);
        y += ROW;

        sketch.label(y, texts.get(Text::Strictness));
        let label = |strictness: Strictness| {
            let text = match strictness {
                Strictness::Strict => Text::Strict,
                Strictness::Normal => Text::Normal,
                Strictness::Loose => Text::Loose,
            };
            (strictness, texts.get(text))
        };
        sketch.plain_choices(y, Stop::Strictness, Control::Strictness, self.config.voice_clip_strictness, Strictness::ALL.map(label));
        let x = after(sketch, Stop::Strictness);
        sketch.beside(x, y, &[(texts.get(Text::StrictOrLoose), GREY)]);
        y + ROW
    }

    /// The colours of the input overlay below `top`. Returns where they end.
    fn compose_colors(&self, sketch: &mut Sketch, top: f32) -> f32 {
        let texts = sketch.texts;
        let (mut y, column) = (top, sketch.column());
        sketch.label(y, texts.get(Text::InputOverlay));
        if let Some(why) = self.colors_hint() {
            sketch.text(Face::Regular, 13.0, column, y + CONTROL / 2.0, GREY, why);
            return y + ROW;
        }
        sketch.plain_choices(y, Stop::Inputs, Control::Inputs, self.config.input_overlay, [(false, texts.get(Text::Off)), (true, texts.get(Text::On))]);
        y += ROW;
        sketch.label(y, texts.get(Text::GoesInto));
        sketch.plain_choices(y, Stop::OwnTrack, Control::OwnTrack, self.config.input_overlay_own_track, [(false, texts.get(Text::ThePicture)), (true, texts.get(Text::AFileOfItsOwn))]);
        y += ROW;
        sketch.label(y, texts.get(Text::OverlayTheme));
        sketch.plain_choices(y, Stop::Theme, Control::Theme, self.config.input_overlay_theme, THEMES.map(|(theme, text)| (theme, texts.get(text))));
        y += ROW;

        let first = y;
        for shade in Shade::ALL {
            sketch.label(y, shade.label(texts));
            let current = shade.of(&self.config);
            let mut x = column;
            sketch.whole(|sketch| {
                for color in Self::offered(current) {
                    let rect = Rect::new(x, y + (CONTROL - SWATCH) / 2.0, SWATCH, SWATCH);
                    sketch.pill(rect, color);
                    let control = Control::Color(shade, color);
                    if color == current {
                        sketch.ring(rect.grown(4.0), 2.0, WHITE);
                    } else {
                        // Black on black would not be seen.
                        sketch.ring(rect, 1.0, if sketch.hovers(control) { WHITE } else { LINE });
                    }
                    sketch.control(control, rect);
                    x = rect.right() + 12.0;
                }
                sketch.scene.stops.push((Stop::Color(shade), Rect::new(column - 4.0, y, x - 4.0 - column, CONTROL)));
            });
            sketch.text(Face::Regular, 13.0, x + 6.0, y + CONTROL / 2.0, GREY, &current.to_string());
            y += ROW;
        }
        sketch.whole(|sketch| self.compose_sample(sketch, WIDTH - PAD - 176.0, first + 20.0));
        sketch.note(column, y, WIDTH - PAD - column, GREY, texts.get(Text::ColorTurnsOnCustom)) + 8.0 + ROW - CONTROL
    }

    /// Two keys and a mouse button in the colours of the overlay.
    fn compose_sample(&self, sketch: &mut Sketch, x: f32, y: f32) {
        let colors = self.config.colors(self.layout.colors);
        let key = |column: f32, row: f32, width: f32| Rect::new(x + column * 60.0, y + row * 60.0, width * 60.0 - 8.0, 52.0);
        for (rect, letter, held) in [(key(0.0, 0.0, 1.0), "Q", false), (key(1.0, 0.0, 1.0), "W", true), (key(2.0, 0.0, 1.0), "E", false)] {
            match held {
                true => sketch.pill(rect, colors.held),
                false => sketch.ring(rect, 1.5, colors.idle),
            }
            sketch.centered(Face::SemiBold, 18.0, rect, if held { colors.held_letter } else { colors.letter }, letter);
        }
        let mouse = key(0.0, 1.0, 3.0);
        sketch.pill(mouse, colors.mouse);
        sketch.centered(Face::SemiBold, 14.0, mouse, colors.held_letter, sketch.texts.get(Text::Mouse));
    }

    /// The colours to choose from: the palette, and one of the config file
    /// that is not in it.
    fn offered(current: Color) -> Vec<Color> {
        PALETTE.into_iter().chain((!PALETTE.contains(&current)).then_some(current)).collect()
    }

    /// How much the panel is shrunk to fit the surface, and where its top
    /// left corner sits, in logical pixels.
    fn placement(&self) -> (f32, (f32, f32)) {
        let (width, height) = self.surface;
        let fit = ((width - 2.0 * MARGIN) / WIDTH).min((height - 2.0 * MARGIN) / self.scene.height).clamp(0.25, 1.0);
        (fit, (((width - WIDTH * fit) / 2.0).round(), ((height - self.scene.height * fit) / 2.0).round()))
    }

    /// A point of the surface in panel units.
    fn to_panel(&self, x: f32, y: f32) -> (f32, f32) {
        let (fit, origin) = self.placement();
        ((x - origin.0) / fit, (y - origin.1) / fit)
    }

    /// Draws the frame. Returns the part that can differ from the frame
    /// before, or `None` when that is all of it.
    pub fn paint(&mut self, frame: &mut Frame) -> Option<Damage> {
        let (fit, origin) = self.placement();
        let scale = frame.scale * fit;
        let corner = (origin.0 * frame.scale, origin.1 * frame.scale);
        let mut canvas = Canvas::new(frame.pixels, frame.width, frame.height);
        canvas.clear(BLACK, DIM);
        canvas.place(scale, corner);
        let body = Rect::new(0.0, 0.0, WIDTH, self.scene.height);
        canvas.pill(body, CORNER, BLACK);
        canvas.ring(body, CORNER, 1.0, LINE);
        for item in &self.scene.items {
            match item {
                Item::Pill { rect, color } => canvas.pill(*rect, rect.h / 2.0, *color),
                Item::Screen { rect, color } => canvas.ring(*rect, 6.0, 1.5, *color),
                Item::Ring { rect, thickness, color } => canvas.ring(*rect, rect.h / 2.0, *thickness, *color),
                Item::Text { face, size, x, baseline, color, text, kana, levels } => canvas.text(&mut self.fonts, *face, *size, *x, *baseline, *color, Piece { text, kana: *kana, levels: levels.as_deref() }),
                Item::Horse { rect } => canvas.stencil(&Stencil::horse(), *rect, self.accent().main),
                Item::Translate { rect } => canvas.stencil(&Stencil::translate(), *rect, WHITE),
                Item::List { rect } => {
                    canvas.pill(*rect, LIST_CORNER, BLACK);
                    canvas.ring(*rect, LIST_CORNER, 1.0, WHITE);
                }
                Item::Arrow { x, y, up } => {
                    let tip = if *up { -2.5 } else { 2.5 };
                    canvas.line((x - 5.0, y - tip), (*x, y + tip), 2.0, WHITE);
                    canvas.line((*x, y + tip), (x + 5.0, y - tip), 2.0, WHITE);
                }
            }
        }
        // The focus ring reaches a little past the body.
        let here = Damage {
            x: (corner.0 - 8.0 * scale).floor() as i32,
            y: (corner.1 - 8.0 * scale).floor() as i32,
            width: ((WIDTH + 16.0) * scale).ceil() as i32 + 1,
            height: ((self.scene.height + 16.0) * scale).ceil() as i32 + 1,
        };
        let before = self.painted.replace((frame.width, frame.height, here));
        match before {
            Some((width, height, there)) if (width, height) == (frame.width, frame.height) => {
                let (x, y) = (here.x.min(there.x), here.y.min(there.y));
                let (right, bottom) = ((here.x + here.width).max(there.x + there.width), (here.y + here.height).max(there.y + there.height));
                Some(Damage { x, y, width: right - x, height: bottom - y })
            }
            _ => None,
        }
    }

    fn set_length(&mut self, secs: i64) -> bool {
        let secs = secs.clamp(MIN_SECS as i64, MAX_SECS as i64) as u32;
        let changed = secs != self.config.duration_secs;
        self.config.duration_secs = secs;
        changed
    }

    /// Moves the slider to the panel position `x`.
    fn set_length_at(&mut self, x: f32) -> bool {
        let x = if self.lang().rtl() { WIDTH - x } else { x };
        let share = ((x - KNOB_START) / KNOB_TRAVEL).clamp(0.0, 1.0);
        let steps = (share * ((MAX_SECS - MIN_SECS) / STEP_SECS) as f32).round() as u32;
        self.set_length((MIN_SECS + steps * STEP_SECS) as i64)
    }

    fn step_length(&mut self, steps: i32) -> bool {
        self.set_length(self.config.duration_secs as i64 + steps as i64 * STEP_SECS as i64)
    }

    fn step_clip(&mut self, clip: Clip, direction: i32) -> bool {
        let secs = match clip {
            Clip::Whole => return false,
            Clip::Short => &mut self.config.short_clip_secs,
            Clip::Medium => &mut self.config.medium_clip_secs,
        };
        let next = stepped_secs(*secs, direction);
        change(secs, next)
    }

    fn step_bitrate(&mut self, direction: i32) -> bool {
        let bitrate = stepped_bitrate(self.config.bitrate_mbps, direction);
        let changed = bitrate != self.config.bitrate_mbps;
        self.config.bitrate_mbps = bitrate;
        changed
    }

    /// Moves along a row of choices by `by`, staying inside it.
    fn step_choice<T: PartialEq + Clone>(choices: &[T], current: &T, by: i32) -> Option<T> {
        let at = choices.iter().position(|choice| choice == current)? as i32;
        let next = (at + by).clamp(0, choices.len() as i32 - 1);
        (next != at).then(|| choices[next as usize].clone())
    }

    fn press(&mut self, control: Control, x: f32, y: f32, effects: &mut Vec<Effect>) {
        match control {
            Control::Close => effects.push(Effect::Close),
            Control::Cancel => effects.push(Effect::CancelCopies),
            Control::Record(index) => {
                if RECORD_MODES[index] != self.config.record {
                    self.config.record = RECORD_MODES[index].to_string();
                    self.changed_mode(effects);
                }
            }
            Control::Displays => {
                self.listing = true;
                // The arrows move in the list, whoever opened it.
                self.focus = Some(Stop::Display);
            }
            Control::Display(index) => {
                let displays = self.displays();
                if Self::display_of(displays, &self.config) != Some(index) {
                    self.config.monitor = displays.get(index).map(|display| display.name.clone());
                    self.changed_recording(false, effects);
                }
            }
            Control::Length => {
                self.drag = Some(control);
                apply_soon_if(self.set_length_at(x), effects);
            }
            Control::Fps(fps) => {
                if fps != self.config.fps {
                    self.config.fps = fps;
                    self.changed_recording(false, effects);
                }
            }
            Control::Bitrate(direction) => {
                if self.step_bitrate(direction) {
                    self.changed_recording(true, effects);
                }
            }
            Control::Codec(index) => {
                if CODECS[index] != self.config.codec {
                    self.config.codec = CODECS[index].to_string();
                    self.changed_recording(false, effects);
                }
            }
            Control::Track(track) => {
                toggle_track(&mut self.config.audio_tracks, track);
                self.changed_recording(false, effects);
            }
            Control::Inputs(on) => apply_if(change(&mut self.config.input_overlay, on), effects),
            Control::Theme(theme) => apply_if(change(&mut self.config.input_overlay_theme, theme), effects),
            Control::Scheme(scheme) => apply_if(change(&mut self.config.theme, scheme), effects),
            Control::OwnTrack(own) => apply_if(change(&mut self.config.input_overlay_own_track, own), effects),
            Control::Color(shade, color) => {
                let before = self.config.clone();
                shade.set(&mut self.config, color);
                self.config.input_overlay_theme = Theme::Custom;
                apply_if(self.config != before, effects);
            }
            Control::Languages if self.lists_languages() => {
                self.languages = true;
                // The arrows move in the list, whoever opened it.
                self.focus = Some(Stop::Language);
            }
            // The daemon has not said yet whether there is a choice.
            Control::Languages => {}
            Control::Language(row) => {
                let language = row.checked_sub(1).map_or("system", |at| Lang::ALL[at].code());
                apply_if(change(&mut self.config.language, language.to_string()), effects);
            }
            Control::More => {
                self.more = !self.more;
                (self.listing, self.languages) = (false, false);
                self.hover = None;
                // The button stays in its place, and the focus with it.
                self.focus = self.focus.filter(|stop| *stop == Stop::More);
                self.stop_phrase(effects);
            }
            Control::Voice(on) => {
                apply_if(change(&mut self.config.voice_clip, on), effects);
                if !on {
                    self.stop_phrase(effects);
                }
            }
            Control::Notifications(on) => apply_if(change(&mut self.config.notifications_in_clips, on), effects),
            Control::Phrase => match self.phrase {
                Spoken::Recording(_) => effects.push(Effect::StopPhrase),
                _ => effects.push(Effect::RecordPhrase),
            },
            Control::Strictness(strictness) => apply_if(change(&mut self.config.voice_clip_strictness, strictness), effects),
            Control::Compress(on) => apply_if(change(&mut self.config.compress, on), effects),
            Control::Size(size) => apply_if(change(&mut self.config.compress_size_mb, size), effects),
            Control::Encoder(encoder) => apply_if(change(&mut self.config.compress_encoder, encoder), effects),
            Control::Original(keep) => apply_if(change(&mut self.config.keep_original, keep), effects),
            Control::Position => {
                self.drag = Some(control);
                apply_soon_if(self.set_position_at(x, y), effects);
            }
            Control::Apply => effects.push(Effect::Restart),
            Control::Discard => self.discard(),
            Control::Key(action) => {
                self.capture = Some(action);
                self.note = None;
            }
            Control::ClipLength(clip, direction) => apply_soon_if(self.step_clip(clip, direction), effects),
            Control::Fresh(fresh) => apply_if(change(&mut self.config.clip_clears_buffer, fresh), effects),
            Control::Save => effects.push(Effect::SaveClip),
            Control::Film => effects.push(Effect::Film),
            Control::Capture => effects.extend(self.capture_offer().0),
            Control::Next => effects.extend(self.next_offer()),
            Control::Report => effects.push(Effect::Report),
        }
    }

    /// Stops recording the phrase when its row goes out of sight.
    fn stop_phrase(&mut self, effects: &mut Vec<Effect>) {
        if matches!(self.phrase, Spoken::Recording(_)) {
            effects.push(Effect::StopPhrase);
        }
    }

    /// The way that the left or the right arrow goes along the focused stop:
    /// back (-1) or on (1). In a language that runs from the right, what comes
    /// next is on the left. The small screen and a row of colours are not turned
    /// inside, and there both arrows go where they point. The rows of the two
    /// lists stand below each other and have no side to turn. A step in the list
    /// of languages can turn the panel, and the next one has to go on from there.
    fn way(&self, key: Key) -> i32 {
        let stays = matches!(self.focus, Some(Stop::Position | Stop::Color(_) | Stop::Display | Stop::Language));
        let turned = self.lang().rtl() && !stays;
        if (key == Key::Right) != turned { 1 } else { -1 }
    }

    /// Goes back (-1) or on (1) along the focused stop.
    fn adjust(&mut self, by: i32, effects: &mut Vec<Effect>) {
        let neighbour = match self.focus {
            Some(Stop::Length) => return apply_soon_if(self.step_length(by), effects),
            Some(Stop::Position) => {
                let [x, y] = self.config.input_overlay_position;
                return apply_soon_if(self.set_position([(x as i32 + by * 5).clamp(0, 100) as u8, y]), effects);
            }
            Some(Stop::Record) => {
                if let Some(mode) = Self::step_choice(&RECORD_MODES, &self.config.record.as_str(), by) {
                    self.config.record = mode.to_string();
                    self.changed_mode(effects);
                }
                return;
            }
            Some(Stop::Display) => {
                let displays = self.displays();
                let next = Self::display_of(displays, &self.config).map_or(0, |at| (at as i32 + by).clamp(0, displays.len() as i32 - 1) as usize);
                Some(Control::Display(next))
            }
            Some(Stop::Language) => {
                let next = Self::language_row(&self.config).map_or(0, |at| (at as i32 + by).clamp(0, Lang::ALL.len() as i32) as usize);
                self.language_hint().is_none().then_some(Control::Language(next))
            }
            // The arrows can pass several values on the way to the one that
            // is wanted, so unlike a click they do not apply each at once.
            Some(Stop::Bitrate) => {
                if self.step_bitrate(by) {
                    self.changed_recording(true, effects);
                }
                return;
            }
            Some(Stop::Fps) => {
                if let Some(fps) = Self::step_choice(&fps_choices(self.config.fps), &self.config.fps, by) {
                    self.config.fps = fps;
                    self.changed_recording(true, effects);
                }
                return;
            }
            Some(Stop::Codec) => {
                if let Some(codec) = Self::step_choice(&CODECS, &self.config.codec.as_str(), by) {
                    self.config.codec = codec.to_string();
                    self.changed_recording(true, effects);
                }
                return;
            }
            Some(Stop::Track(track)) => {
                let offered: Vec<Track> = Track::ALL.into_iter().filter(|track| self.offers(*track)).collect();
                if let Some(next) = Self::step_choice(&offered, &track, by) {
                    self.focus = Some(Stop::Track(next));
                }
                return;
            }
            Some(Stop::ClipLength(clip)) => Some(Control::ClipLength(clip, by)),
            // "Start fresh" comes first.
            Some(Stop::Fresh) => Some(Control::Fresh(by < 0)),
            Some(Stop::Inputs) => Some(Control::Inputs(by > 0)),
            Some(Stop::OwnTrack) => Self::step_choice(&[false, true], &self.config.input_overlay_own_track, by).map(Control::OwnTrack),
            Some(Stop::Color(shade)) => {
                let current = shade.of(&self.config);
                Self::step_choice(&Self::offered(current), &current, by).map(|color| Control::Color(shade, color))
            }
            Some(Stop::Theme) => Self::step_choice(&Theme::ALL, &self.config.input_overlay_theme, by).map(Control::Theme),
            Some(Stop::Scheme) => Self::step_choice(&Scheme::ALL, &self.config.theme, by).map(Control::Scheme),
            Some(Stop::Compress) => Some(Control::Compress(by > 0)),
            Some(Stop::Size) => Self::step_choice(&COMPRESS_SIZES, &self.config.compress_size_mb, by).map(Control::Size),
            Some(Stop::Encoder) => Self::step_choice(&Encoder::ALL, &self.config.compress_encoder, by).map(Control::Encoder),
            // "Keep" comes first.
            Some(Stop::Original) => Some(Control::Original(by < 0)),
            Some(Stop::Notifications) => Some(Control::Notifications(by > 0)),
            Some(Stop::Voice) => Some(Control::Voice(by > 0)),
            Some(Stop::Strictness) => Self::step_choice(&Strictness::ALL, &self.config.voice_clip_strictness, by).map(Control::Strictness),
            _ => None,
        };
        if let Some(control) = neighbour {
            self.press(control, 0.0, 0.0, effects);
        }
    }

    /// Whether `stop` is on the panel at the moment.
    fn shown(&self, stop: Stop) -> bool {
        let on_both = matches!(stop, Stop::Apply | Stop::Discard | Stop::Cancel | Stop::Save | Stop::Film | Stop::Language | Stop::More | Stop::Report | Stop::Close);
        match stop {
            Stop::Color(_) | Stop::OwnTrack => self.more && self.colors_hint().is_none(),
            Stop::Inputs | Stop::Theme if self.more => self.colors_hint().is_none(),
            Stop::Scheme => self.more && self.lets_scheme(),
            Stop::Notifications => self.more && self.lets_notifications(),
            Stop::Voice => self.more && self.voice_hint().is_none(),
            Stop::Phrase | Stop::Strictness => self.more && self.voices(),
            _ if self.more && !on_both => false,
            Stop::Apply | Stop::Discard => self.staged,
            Stop::Cancel => self.copies() > 0,
            Stop::Record => self.lock().is_none(),
            Stop::Display => !self.displays().is_empty(),
            Stop::Capture => self.capture_offer().0.is_some(),
            Stop::Film => self.films(),
            Stop::Key(action) => self.shown_key(action),
            Stop::ClipLength(_) | Stop::Fresh => self.knows_clips(),
            Stop::Next => self.next_offer().is_some(),
            Stop::Track(track) => self.offers(track),
            Stop::Inputs => self.inputs_hint().is_none(),
            Stop::Position | Stop::Theme => self.places_inputs(),
            Stop::Compress => self.compress_hint().is_none(),
            Stop::Size | Stop::Encoder | Stop::Original => self.compresses(),
            _ => true,
        }
    }

    fn move_focus(&mut self, by: i32) {
        let stops: Vec<Stop> = STOPS.into_iter().filter(|stop| self.shown(*stop)).collect();
        let count = stops.len() as i32;
        let next = match self.focus.and_then(|stop| stops.iter().position(|other| *other == stop)) {
            Some(at) => (at as i32 + by).rem_euclid(count),
            None if by > 0 => 0,
            None => count - 1,
        };
        self.focus = Some(stops[next as usize]);
    }

    /// A key press while a hotkey waits for its new keys.
    fn capture_key(&mut self, action: Action, press: KeyPress, effects: &mut Vec<Effect>) {
        let bare = press.mods == Mods::default();
        let combo = match press.key {
            Key::Escape if bare => {
                self.capture = None;
                return;
            }
            Key::Backspace | Key::Delete if bare => None,
            _ => match Combo::new(press.mods, &press.name) {
                Err(_) => return self.note = Some((Note::Key(Text::KeyCannotBeUsed, None), true)),
                Ok(combo) if combo.blocks_typing() => return self.note = Some((Note::Key(Text::KeyNeedsAModifier, None), true)),
                Ok(combo) => match Action::ALL.into_iter().find(|other| *other != action && self.shown_key(*other) && self.config.key(*other).as_ref() == Some(&combo)) {
                    Some(other) => {
                        let taken = match other {
                            Action::Save => Text::KeyIsSave,
                            Action::Overlay => Text::KeyIsOverlay,
                            Action::Record => Text::KeyIsRecord,
                            Action::SaveShort => Text::KeyIsShort,
                            Action::SaveMedium => Text::KeyIsMedium,
                            Action::Screenshot => Text::KeyIsScreenshot,
                        };
                        return self.note = Some((Note::Key(taken, Some(combo)), true));
                    }
                    None => Some(combo),
                },
            },
        };
        self.capture = None;
        self.note = None;
        if combo != self.config.key(action) {
            self.config.set_key(action, combo.as_ref());
            effects.push(Effect::Apply(Scope::InPlace));
        }
    }

    fn key_press(&mut self, press: KeyPress, effects: &mut Vec<Effect>) {
        if let Some(action) = self.capture {
            return self.capture_key(action, press, effects);
        }
        if self.listing || self.languages {
            match press.key {
                Key::Up => return self.adjust(-1, effects),
                Key::Down => return self.adjust(1, effects),
                Key::Left | Key::Right => {}
                _ => (self.listing, self.languages) = (false, false),
            }
            if matches!(press.key, Key::Escape | Key::Enter | Key::Space) {
                return;
            }
        }
        match press.key {
            Key::Escape => effects.push(Effect::Close),
            Key::Tab | Key::Down => self.move_focus(1),
            Key::BackTab | Key::Up => self.move_focus(-1),
            Key::Left | Key::Right => self.adjust(self.way(press.key), effects),
            Key::Home | Key::End if self.focus == Some(Stop::Length) => {
                apply_soon_if(self.set_length(if press.key == Key::Home { MIN_SECS } else { MAX_SECS } as i64), effects);
            }
            Key::Enter | Key::Space => {
                let control = match self.focus {
                    Some(Stop::Position) => return apply_soon_if(self.next_corner(), effects),
                    Some(Stop::Track(track)) => Control::Track(track),
                    Some(Stop::Key(action)) => Control::Key(action),
                    Some(Stop::Inputs) => Control::Inputs(!self.config.input_overlay),
                    Some(Stop::Fresh) => Control::Fresh(!self.config.clip_clears_buffer),
                    Some(Stop::Compress) => Control::Compress(!self.config.compress),
                    Some(Stop::Display) => Control::Displays,
                    Some(Stop::Notifications) => Control::Notifications(!self.config.notifications_in_clips),
                    Some(Stop::Voice) => Control::Voice(!self.config.voice_clip),
                    Some(Stop::Phrase) => Control::Phrase,
                    Some(Stop::Apply) => Control::Apply,
                    Some(Stop::Discard) => Control::Discard,
                    Some(Stop::Save) => Control::Save,
                    Some(Stop::Film) => Control::Film,
                    Some(Stop::Close) => Control::Close,
                    Some(Stop::Cancel) => Control::Cancel,
                    Some(Stop::Capture) => Control::Capture,
                    Some(Stop::Next) => Control::Next,
                    Some(Stop::Report) => Control::Report,
                    Some(Stop::Language) => Control::Languages,
                    Some(Stop::More) => Control::More,
                    _ => return,
                };
                self.press(control, 0.0, 0.0, effects);
            }
            _ => {}
        }
    }

    /// Takes one piece of input and says what follows from it.
    pub fn input(&mut self, input: Input) -> Vec<Effect> {
        let mut effects = Vec::new();
        match input {
            Input::PointerMove { x, y } => {
                let (x, y) = self.to_panel(x, y);
                let moved = match self.drag {
                    Some(Control::Position) => self.set_position_at(x, y),
                    Some(_) => self.set_length_at(x),
                    None => false,
                };
                apply_soon_if(moved, &mut effects);
                let before = self.hover;
                self.hover = self.drag.or_else(|| self.scene.hit(x, y));
                // The scene would be the one that is there. A mouse can move a
                // thousand times a second, and to build it takes more than a
                // millisecond in a language whose letters are joined.
                if !moved && self.hover == before {
                    return effects;
                }
            }
            Input::PointerLeave => self.hover = None,
            Input::Press { x, y } => {
                let (x, y) = self.to_panel(x, y);
                // The pointer takes over from the keyboard.
                self.focus = None;
                self.capture = None;
                self.hover = self.scene.hit(x, y);
                // A press beside the open list only closes it, but for one on
                // the button of the other list, which opens that one.
                let (displays, languages) = (std::mem::take(&mut self.listing), std::mem::take(&mut self.languages));
                let goes_on = match self.hover {
                    Some(Control::Display(_) | Control::Language(_)) => true,
                    Some(Control::Displays) => !displays,
                    Some(Control::Languages) => !languages,
                    _ => false,
                };
                if (displays || languages) && !goes_on {
                    self.rebuild();
                    return effects;
                }
                match self.hover {
                    Some(control) => self.press(control, x, y, &mut effects),
                    // A press on the dimmed game around the panel closes it.
                    None if !Rect::new(0.0, 0.0, WIDTH, self.scene.height).contains(x, y) => effects.push(Effect::Close),
                    None => {}
                }
            }
            Input::Release { x, y } => {
                if self.drag.take().is_some() {
                    effects.push(Effect::Apply(Scope::InPlace));
                }
                let (x, y) = self.to_panel(x, y);
                self.hover = self.scene.hit(x, y);
            }
            Input::Scroll { x, y, steps } => {
                let (x, y) = self.to_panel(x, y);
                match self.scene.hit(x, y) {
                    Some(Control::Length) if self.step_length(steps) => effects.push(Effect::ApplySoon(Scope::InPlace)),
                    Some(Control::ClipLength(clip, _)) if (0..steps.abs()).fold(false, |changed, _| self.step_clip(clip, steps.signum()) || changed) => effects.push(Effect::ApplySoon(Scope::InPlace)),
                    Some(Control::Bitrate(_)) if (0..steps.abs()).fold(false, |changed, _| self.step_bitrate(steps.signum()) || changed) => self.changed_recording(true, &mut effects),
                    _ => {}
                }
            }
            Input::Key(press) => self.key_press(press, &mut effects),
        }
        self.rebuild();
        effects
    }
}

/// What the tests of the Windows version need, which are in another crate.
#[cfg(windows)]
#[doc(hidden)]
impl Panel {
    pub fn config_mut(&mut self) -> &mut Config {
        &mut self.config
    }

    pub fn wait_for_save_key(&mut self) {
        self.capture = Some(Action::Save);
    }
}

#[cfg(test)]
mod test_support;

// The rows and texts differ, and with them the tests.
#[cfg(all(test, windows))]
#[path = "panel/windows_tests.rs"]
mod tests;

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;
    use super::super::canvas::{DEEP_PINK, PALE_PINK};
    use super::test_support::*;
    use crate::config::Colors;

    const DISCORD_HINT: &str = "Restart the daemon to record Discord on its own track";
    const DAEMON_OLD: &str = "Restart the daemon to use this";
    const INPUTS_MISSING: &str = "The key reader is not installed";
    const NOTIFICATIONS: [&str; 2] = ["Kept out of a fullscreen game. The video stands still for a moment.", "Those over a fullscreen game stay in the video, and it runs on."];
    const EXPERIMENTAL: &str = "Experimental";
    const VOICE: &str = "Say your phrase to save a clip. Renver uses the microphone for it while it records.";

    fn running(recording: bool) -> Daemon {
        Daemon::Running(Info::parse(&format!(
            "state={}\nfilm=\ngame=Hollow Knight Silksong\nstatus=recording HDMI-A-1 2560x1440 at 60 fps, h264, buffered 42 of 300 s, 96 MiB\nsave=save key ALT+F10: registered with Hyprland\noverlay=overlay key ALT+Z: registered with Hyprland\nrecord=games\nalways=false\nknown_tracks=game,background,mic,discord\ninput_overlay=known\ncompress=known\ncolors=known\nvoice=known\nclips=known\nlanguage=known\ncapture=known\nwindow=5f3a Minecraft 1.12.2\nremembered=false",
            if recording { "recording" } else { "idle" }
        )))
    }

    /// As `running`, with no word that the panel does not say itself.
    fn quiet(recording: bool) -> Daemon {
        let Daemon::Running(info) = running(recording) else { unreachable!() };
        without_words(info)
    }

    /// As `quiet`, with the English lines of `running` and the codes beside them.
    fn coded(recording: bool) -> Daemon {
        let (Daemon::Running(info), Daemon::Running(said)) = (quiet(recording), running(recording)) else { unreachable!() };
        let state = Status::Recording { output: Some("1-2".to_string()), size: (2560, 1440), fps: 60, codec: Some("264".to_string()), of: 300, mib: Some(96) };
        with_codes(info, &said.status, state)
    }

    fn panel() -> Panel {
        let mut panel = Panel::new(Config::default());
        panel.resize(1920.0, 1080.0);
        panel.set_daemon(running(true));
        panel
    }

    /// The same with its words from `texts`.
    fn panel_in(texts: &'static Texts) -> Panel {
        speaking(panel(), texts)
    }

    fn key(key: Key) -> Input {
        chord(key, Mods::default(), "")
    }

    /// A panel over a daemon that records all the time, on `monitor`.
    fn panel_with_displays(monitor: &str, displays: &[&str]) -> Panel {
        let mut panel = Panel::new(Config { record: "always".to_string(), monitor: Some(monitor.to_string()).filter(|name| !name.is_empty()), ..Config::default() });
        panel.resize(1920.0, 1080.0);
        let lines: String = displays.iter().map(|display| format!("\ndisplay={display}")).collect();
        panel.set_daemon(Daemon::Running(Info::parse(&format!("state=recording\nstatus=recording\nrecord=always\nbuffered=42\nfps=60\nbitrate_mbps=20\ncodec=h264\nmonitor={monitor}{lines}"))));
        panel
    }

    #[test]
    fn the_daemon_says_that_it_knows_the_language() {
        assert!(Info::parse("language=known").language);
        assert!(!Info::parse("state=idle").language);
    }

    #[test]
    fn the_panel_follows_the_system_until_a_language_is_chosen() {
        let mut panel = Panel::with_system(Config::default(), Lang::De);
        assert_eq!(panel.lang(), Lang::De);
        panel.config.language = "en".to_string();
        panel.rebuild();
        assert_eq!(panel.lang(), Lang::En);
        panel.config.language = "system".to_string();
        panel.rebuild();
        assert_eq!(panel.lang(), Lang::De);
        assert_eq!(Panel::with_system(Config { language: "en".to_string(), ..Config::default() }, Lang::De).lang(), Lang::En);
        assert_eq!(Panel::new(Config::default()).lang(), Lang::En);
    }

    #[test]
    fn a_code_nobody_knows_gives_english() {
        assert_eq!(Panel::with_system(Config { language: "xx".to_string(), ..Config::default() }, Lang::De).lang(), Lang::En);
    }

    #[test]
    fn the_language_waits_for_a_daemon_that_knows_it() {
        let mut panel = Panel::new(Config::default());
        assert_eq!(panel.language_hint(), Some(""));
        panel.set_daemon(Daemon::NotRunning);
        assert_eq!(panel.language_hint(), None);
        panel.set_daemon(Daemon::Running(Info::default()));
        assert_eq!(panel.language_hint(), Some(DAEMON_OLD));
        panel.set_daemon(running(true));
        assert_eq!(panel.language_hint(), None);
    }

    #[test]
    fn choosing_a_language_changes_the_words_and_writes_the_key() {
        check_choosing_a_language(running(true));
    }

    #[test]
    fn the_list_names_the_system_and_every_language() {
        check_the_entries_of_the_list(running(true));
    }

    #[test]
    fn an_older_daemon_gets_no_language_key() {
        check_an_older_daemon_and_the_language(running(true));
    }

    #[test]
    fn nothing_opens_before_the_daemon_answers() {
        check_no_list_before_the_daemon_answers(running(true));
    }

    #[test]
    fn changing_the_language_keeps_what_waits() {
        check_the_language_keeps_what_waits(running(true));
    }

    #[test]
    fn the_icon_is_on_both_pages() {
        check_the_icon_is_on_both_pages(running(true));
    }

    #[test]
    fn the_list_stays_inside_the_panel() {
        check_the_list_stays_inside_the_panel(running(true));
    }

    #[test]
    fn a_press_beside_the_list_closes_it() {
        check_a_press_beside_the_list(running(true));
    }

    #[test]
    fn with_no_daemon_a_language_can_be_chosen() {
        check_a_language_with_no_daemon();
    }

    #[test]
    fn opening_the_list_ends_the_wait_for_a_key() {
        check_the_list_ends_the_wait_for_a_key(running(true));
    }

    #[test]
    fn the_list_does_not_stop_a_phrase_that_is_recorded() {
        check_the_list_leaves_the_phrase(running(true));
    }

    #[test]
    fn enter_on_the_icon_opens_the_list_and_down_chooses_the_next() {
        check_the_keyboard_in_the_list_of_languages(running(true));
    }

    #[test]
    fn only_one_list_is_open_at_a_time() {
        check_only_one_list_is_open(running(true));
    }

    #[test]
    fn the_shorter_clips_get_a_length_and_a_key() {
        let mut panel = panel();
        assert!(["Short clip", "Medium clip", "Screenshot", "Short / medium", "After a clip", "30 s", "1 min"].iter().all(|text| texts(&panel).contains(&text.to_string())));
        assert_eq!(click(&mut panel, Control::ClipLength(Clip::Short, 1)), [Effect::ApplySoon(Scope::InPlace)]);
        click(&mut panel, Control::ClipLength(Clip::Medium, -1));
        assert_eq!((panel.config.short_clip_secs, panel.config.medium_clip_secs), (45, 45));
        click(&mut panel, Control::Key(Action::SaveShort));
        assert_eq!(panel.input(chord(Key::Other, Mods { alt: true, ..Mods::default() }, "F10")), []);
        assert_eq!(note_words(&panel).unwrap(), "ALT+F10 is already the save key.");
        assert_eq!(panel.input(chord(Key::Other, Mods { alt: true, ..Mods::default() }, "F7")), [Effect::Apply(Scope::InPlace)]);
        assert_eq!(panel.config.short_clip_key, "ALT+F7");
        shot("shorter-clips", &mut panel, 1.0);
    }

    #[test]
    fn the_length_of_a_shorter_clip_stays_within_its_limits() {
        assert_eq!([stepped_secs(30, 1), stepped_secs(30, -1), stepped_secs(33, 1), stepped_secs(33, -1)], [45, 20, 45, 30]);
        assert_eq!([stepped_secs(MIN_SECS, -1), stepped_secs(MAX_SECS, 1)], [MIN_SECS, MAX_SECS]);
        let mut panel = panel();
        panel.config.short_clip_secs = MAX_SECS;
        assert_eq!(click(&mut panel, Control::ClipLength(Clip::Short, 1)), []);
    }

    #[test]
    fn a_clip_can_leave_the_buffer_as_it_is() {
        let mut panel = panel();
        assert_eq!(click(&mut panel, Control::Fresh(true)), []);
        assert_eq!(click(&mut panel, Control::Fresh(false)), [Effect::Apply(Scope::InPlace)]);
        assert!(!panel.config.clip_clears_buffer);
        panel.focus = Some(Stop::Fresh);
        assert_eq!(panel.input(key(Key::Left)), [Effect::Apply(Scope::InPlace)]);
        assert!(panel.config.clip_clears_buffer);
    }

    #[test]
    fn a_daemon_from_before_the_shorter_clips_gets_none_of_their_settings() {
        let mut panel = panel();
        let Daemon::Running(mut info) = running(true) else { unreachable!() };
        info.clips = false;
        panel.set_daemon(Daemon::Running(info));
        assert!(!["Short clip", "Medium clip", "Screenshot", "Short / medium", "After a clip"].iter().any(|text| texts(&panel).contains(&text.to_string())));
        assert!(!panel.shown(Stop::Fresh) && !panel.shown(Stop::Key(Action::Screenshot)) && !panel.shown(Stop::ClipLength(Clip::Short)));
        // Nor does a key that is not shown stand in the way of another.
        let taken = panel.config.key(Action::Screenshot).unwrap();
        click(&mut panel, Control::Key(Action::Save));
        let press = KeyPress { key: Key::Other, name: "F8".to_string(), mods: taken.mods };
        assert_eq!(panel.input(Input::Key(press)), [Effect::Apply(Scope::InPlace)]);
        assert_eq!((panel.config.key(Action::Save), panel.config.key(Action::Screenshot)), (Some(taken), None));
    }

    #[test]
    fn notes_do_not_make_the_panel_taller_than_it_was_before_there_were_more_keys() {
        let height = |notes: [&str; Action::COUNT], problem: Option<&str>| {
            let mut panel = Panel::new(Config { input_overlay: true, compress: true, ..Config::default() });
            panel.resize(1920.0, 1080.0);
            let Daemon::Running(mut info) = running(true) else { unreachable!() };
            info.keys = notes.map(str::to_string);
            info.input_problem = problem.map(str::to_string);
            panel.set_daemon(Daemon::Running(info));
            for item in &panel.scene.items {
                if let Item::Text { face, size, x, text, .. } = item {
                    assert!(x + panel.fonts.width(*face, *size, text) <= WIDTH - PAD + 0.5, "{text}");
                }
            }
            (panel.scene.height, texts(&panel).join(" "), panel)
        };
        let (usual, ..) = height([""; Action::COUNT], None);
        assert!(usual <= 864.0 - 2.0 * MARGIN, "{usual}");
        let (sway, _, mut panel) = height([
            "save key ALT+F10: not registered, add to your Sway config: bindsym Mod1+F10 exec nvr save",
            "overlay key ALT+Z: not registered, add to your Sway config: bindsym Mod1+z exec nvr overlay",
            "record key ALT+F9: not registered, add to your Sway config: bindsym Mod1+F9 exec nvr record",
            "", "",
            "screenshot key ALT+F8: not registered, add to your Sway config: bindsym Mod1+F8 exec nvr screenshot",
        ], None);
        shot("sway", &mut panel, 1.0);
        let (other, ..) = height([
            "save key ALT+F10: not registered, bind ALT+F10 to this command in your desktop's shortcut settings: nvr save",
            "overlay key ALT+Z: not registered, bind ALT+Z to this command in your desktop's shortcut settings: nvr overlay",
            "record key ALT+F9: not registered, bind ALT+F9 to this command in your desktop's shortcut settings: nvr record",
            "", "",
            "screenshot key ALT+F8: not registered, bind ALT+F8 to this command in your desktop's shortcut settings: nvr screenshot",
        ], None);
        // Three notes of two lines each.
        assert!(sway <= 940.0 && other <= 940.0, "{sway} {other}");
        let why = "nvr-input-helper may not read the keyboard, the README has the command that allows it";
        let (broken, shown, mut panel) = height([""; Action::COUNT], Some(why));
        shot("no-overlay", &mut panel, 1.0);
        assert_eq!(broken, usual);
        assert!(shown.contains("allows it"), "{shown}");
    }

    #[test]
    fn the_new_rows_fit_with_everything_turned_on_and_long_keys() {
        let long = "CTRL+ALT+SHIFT+Scroll_Lock".to_string();
        let mut panel = Panel::new(Config { input_overlay: true, compress: true, short_clip_key: long, medium_clip_key: "CTRL+SHIFT+F10".to_string(), ..Config::default() });
        panel.resize(1920.0, 1080.0);
        let Daemon::Running(mut info) = running(true) else { unreachable!() };
        info.keys[Action::Screenshot as usize] = "screenshot key ALT+F8: not registered, your Hyprland config already binds ALT+F8".to_string();
        panel.set_daemon(Daemon::Running(info));
        for (control, rect) in &panel.scene.hits {
            assert!(rect.x >= PAD - 0.5 && rect.right() <= WIDTH - PAD + 0.5, "{control:?} at {rect:?}");
        }
        shot("everything-on", &mut panel, 1.0);
        panel.capture = Some(Action::SaveMedium);
        panel.rebuild();
        assert!(panel.scene.stop(Stop::Key(Action::SaveMedium)).unwrap().right() <= WIDTH - PAD + 0.5);
        shot("everything-on-waiting", &mut panel, 1.0);
    }

    const TWO: [&str; 2] = ["HDMI-A-3 LC27G5xT", "eDP-1 Built-in screen"];

    #[test]
    fn the_record_button_starts_a_film_and_shows_how_long_it_is() {
        let mut panel = panel();
        assert!(texts(&panel).contains(&"Record".to_string()));
        assert_eq!(click(&mut panel, Control::Film), [Effect::Film]);
        shot("record", &mut panel, 1.0);
        let Daemon::Running(mut info) = running(true) else { unreachable!() };
        let width = |panel: &Panel| panel.scene.stop(Stop::Film).unwrap().w;
        info.film = Some(Some(249));
        panel.set_daemon(Daemon::Running(info.clone()));
        assert!(texts(&panel).contains(&"Stop recording  4:09".to_string()));
        shot("record-runs", &mut panel, 1.0);
        let before = width(&panel);
        info.film = Some(Some(3849));
        panel.set_daemon(Daemon::Running(info.clone()));
        assert!(texts(&panel).contains(&"Stop recording  1:04:09".to_string()));
        assert_eq!(width(&panel), before);
        panel.focus = Some(Stop::Film);
        assert_eq!(panel.input(key(Key::Enter)), [Effect::Film]);
        // A daemon from before recordings rejects a config with their key.
        info.film = None;
        panel.set_daemon(Daemon::Running(info));
        assert!(!panel.shown(Stop::Film) && !panel.shown(Stop::Key(Action::Record)));
        assert!(panel.scene.hit_of(Control::Film).is_none() && panel.scene.hit_of(Control::Key(Action::Record)).is_none());
    }

    #[test]
    fn the_display_is_chosen_only_where_the_whole_screen_is_recorded() {
        assert!(panel_with_displays("", &TWO).shown(Stop::Display));
        assert!(!panel_with_displays("", &TWO[..1]).shown(Stop::Display), "one display is no choice");
        assert!(!panel_with_displays("", &[]).shown(Stop::Display), "a daemon from before the choice");
        let mut panel = panel();
        let games = |more: &str| Daemon::Running(Info::parse(&format!("state=idle\nrecord=games\ndisplay={}\ndisplay={}{more}", TWO[0], TWO[1])));
        panel.set_daemon(games("\ncapture=known"));
        assert!(!panel.shown(Stop::Display));
        panel.set_daemon(games("\ncapture=missing"));
        assert!(panel.shown(Stop::Display), "this desktop records the whole screen during games too");
    }

    /// Chooses the display `index` from the list.
    fn choose_display(panel: &mut Panel, index: usize) -> Vec<Effect> {
        assert!(click(panel, Control::Displays).is_empty());
        click(panel, Control::Display(index))
    }

    #[test]
    fn another_display_waits_for_apply_like_the_codec() {
        let mut panel = panel_with_displays("", &TWO);
        assert!(choose_display(&mut panel, 0).is_empty(), "the largest one is recorded already");
        assert_eq!(panel.config.monitor, None);
        choose_display(&mut panel, 1);
        assert_eq!(panel.config.monitor.as_deref(), Some("eDP-1"));
        assert!(panel.staged && !panel.listing);
        assert_eq!(click(&mut panel, Control::Apply), [Effect::Restart]);
        assert!(panel.to_write(Scope::All).merged_into("", Scope::All).unwrap().contains("monitor = \"eDP-1\""));
        click(&mut panel, Control::Discard);
        assert_eq!(panel.config.monitor, None);
    }

    #[test]
    fn a_press_beside_the_open_list_only_closes_it() {
        let mut panel = panel_with_displays("", &TWO);
        assert!(panel.scene.hit_of(Control::Display(0)).is_none(), "closed at first");
        let height = panel.scene.height;
        click(&mut panel, Control::Displays);
        assert!(panel.scene.hit_of(Control::Display(1)).is_some());
        assert_eq!(panel.scene.height, height, "nothing moves");
        let before = panel.config.clone();
        shot("displays", &mut panel, 1.0);
        assert!(click(&mut panel, Control::Save).is_empty());
        assert!(!panel.listing && panel.config == before);
        // Around the panel too, where a press closes the panel otherwise.
        click(&mut panel, Control::Displays);
        assert!(panel.input(Input::Press { x: 1.0, y: 1.0 }).is_empty());
        assert_eq!(panel.input(Input::Press { x: 1.0, y: 1.0 }), [Effect::Close]);
    }

    #[test]
    fn the_keyboard_opens_the_list_and_moves_in_it() {
        let mut panel = panel_with_displays("", &TWO);
        panel.focus = Some(Stop::Display);
        panel.input(key(Key::Enter));
        assert!(panel.listing);
        panel.input(key(Key::Down));
        assert_eq!(panel.config.monitor.as_deref(), Some("eDP-1"));
        panel.input(key(Key::Up));
        assert_eq!(panel.config.monitor.as_deref(), Some("HDMI-A-3"));
        assert!(panel.listing && panel.focus == Some(Stop::Display));
        assert!(panel.input(key(Key::Escape)).is_empty(), "closes the list, not the panel");
        assert!(!panel.listing);
        assert_eq!(panel.input(key(Key::Escape)), [Effect::Close]);
    }

    #[test]
    fn the_list_closes_when_there_is_no_choice_left() {
        let mut panel = panel_with_displays("", &TWO);
        click(&mut panel, Control::Displays);
        panel.set_daemon(Daemon::Running(Info::parse("state=recording\nrecord=always\ndisplay=eDP-1 Built-in screen")));
        assert!(!panel.listing && panel.scene.hit_of(Control::Display(0)).is_none());
    }

    #[test]
    fn the_arrows_reach_a_display_from_one_that_is_gone() {
        let mut panel = panel_with_displays("DP-9", &TWO);
        assert_eq!(Panel::display_of(panel.displays(), &panel.config), None);
        panel.focus = Some(Stop::Display);
        panel.input(key(Key::Right));
        assert_eq!(panel.config.monitor.as_deref(), Some("HDMI-A-3"));
        panel.input(key(Key::Right));
        assert_eq!(panel.config.monitor.as_deref(), Some("eDP-1"));
    }

    #[test]
    fn more_options_hold_the_colours_and_a_colour_turns_on_its_theme() {
        let mut panel = panel();
        assert!(!panel.shown(Stop::Color(Shade::Held)));
        let button = panel.scene.stop(Stop::More).unwrap();
        let height = panel.scene.height;
        assert!(click(&mut panel, Control::More).is_empty());
        assert_eq!((panel.scene.stop(Stop::More).unwrap().y, panel.scene.height), (button.y, height));
        for stop in STOPS {
            assert_eq!(panel.shown(stop), panel.scene.stop(stop).is_some(), "{stop:?}");
        }
        assert!(panel.shown(Stop::Color(Shade::Held)) && !panel.shown(Stop::Fps) && panel.shown(Stop::Save));
        assert_eq!(click(&mut panel, Control::OwnTrack(true)), [Effect::Apply(Scope::InPlace)]);
        assert!(panel.config.input_overlay_own_track);
        let blue = Color(0x3e63dd);
        assert_eq!(click(&mut panel, Control::Color(Shade::Held, blue)), [Effect::Apply(Scope::InPlace)]);
        assert_eq!((panel.config.input_overlay_theme, panel.config.colors(Colors::STANDARD).held), (Theme::Custom, blue));
        assert!(click(&mut panel, Control::Color(Shade::Held, blue)).is_empty(), "nothing changed");
        panel.focus = Some(Stop::Color(Shade::Held));
        panel.input(key(Key::Right));
        assert_eq!(panel.config.colors(Colors::STANDARD).held, PALETTE[10]);
        click(&mut panel, Control::More);
        assert!(panel.shown(Stop::Fps) && panel.scene.stop(Stop::Color(Shade::Held)).is_none());
    }

    #[test]
    fn a_colour_of_the_config_file_is_offered_beside_the_others() {
        let own = Color(0x123456);
        let mut panel = panel();
        panel.config.input_overlay_color_idle = own;
        click(&mut panel, Control::More);
        assert!(texts(&panel).contains(&"#123456".to_string()));
        for (control, rect) in &panel.scene.hits {
            assert!(rect.right() <= WIDTH - PAD, "{control:?}: {rect:?}");
        }
        assert!(panel.scene.hits.iter().any(|(control, _)| *control == Control::Color(Shade::Idle, own)));
    }

    #[test]
    fn a_daemon_from_before_the_colours_is_not_given_any() {
        let mut panel = panel();
        let Daemon::Running(info) = running(true) else { unreachable!() };
        panel.set_daemon(Daemon::Running(Info { colors: false, ..info }));
        click(&mut panel, Control::More);
        assert!(!panel.shown(Stop::Color(Shade::Held)) && texts(&panel).contains(&DAEMON_OLD.to_string()));
    }

    /// A panel on the page with more options.
    fn more() -> Panel {
        let mut panel = panel();
        click(&mut panel, Control::More);
        panel
    }

    /// No control and no text of the panel reaches past its right margin.
    fn fits(panel: &Panel) {
        for (control, rect) in &panel.scene.hits {
            assert!(rect.right() <= WIDTH - PAD, "{control:?}: {rect:?}");
        }
        for item in &panel.scene.items {
            if let Item::Text { face, size, x, text, .. } = item {
                assert!(x + panel.fonts.width(*face, *size, text) <= WIDTH - PAD + 0.5, "{text}");
            }
        }
    }

    #[test]
    fn the_phrase_is_off_at_first_and_its_settings_show_once_it_is_on() {
        let mut panel = more();
        assert!(panel.shown(Stop::Voice) && !panel.shown(Stop::Phrase) && !panel.shown(Stop::Strictness));
        assert!(texts(&panel).contains(&VOICE.to_string()) && texts(&panel).contains(&EXPERIMENTAL.to_string()));
        assert_eq!(click(&mut panel, Control::Voice(true)), [Effect::Apply(Scope::InPlace)]);
        assert!(panel.config.voice_clip && panel.shown(Stop::Phrase) && panel.shown(Stop::Strictness));
        assert!(click(&mut panel, Control::Voice(true)).is_empty(), "nothing changed");
        assert!(texts(&panel).contains(&"Record a phrase to use this.".to_string()));
        assert_eq!(click(&mut panel, Control::Strictness(Strictness::Strict)), [Effect::Apply(Scope::InPlace)]);
        assert_eq!(panel.config.voice_clip_strictness, Strictness::Strict);
        assert!(panel.to_write(Scope::InPlace).merged_into("", Scope::InPlace).unwrap().contains("voice_clip = true\nvoice_clip_strictness = \"strict\""));
        fits(&panel);
        for stop in STOPS {
            assert_eq!(panel.shown(stop), panel.scene.stop(stop).is_some(), "{stop:?}");
        }
        // The keyboard reaches all of it.
        panel.focus = Some(Stop::Strictness);
        panel.input(key(Key::Right));
        assert_eq!(panel.config.voice_clip_strictness, Strictness::Normal);
        panel.focus = Some(Stop::Phrase);
        assert_eq!(panel.input(key(Key::Enter)), [Effect::RecordPhrase]);
        panel.focus = Some(Stop::Voice);
        assert_eq!(panel.input(key(Key::Left)), [Effect::Apply(Scope::InPlace)]);
        assert!(!panel.config.voice_clip && !panel.shown(Stop::Phrase));
    }

    #[test]
    fn notifications_can_be_let_in_where_the_daemon_knows_how() {
        let mut panel = more();
        assert!(!panel.shown(Stop::Notifications), "not where they are never kept out");
        let Daemon::Running(info) = running(true) else { unreachable!() };
        panel.set_daemon(Daemon::Running(Info { notifications: true, ..info }));
        assert!(Info::parse("notifications=known").notifications);
        assert!(texts(&panel).contains(&NOTIFICATIONS[0].to_string()));
        fits(&panel);
        shot("notifications", &mut panel, 1.0);
        assert_eq!(click(&mut panel, Control::Notifications(true)), [Effect::Apply(Scope::InPlace)]);
        assert!(texts(&panel).contains(&NOTIFICATIONS[1].to_string()));
        assert_eq!(panel.to_write(Scope::InPlace).merged_into("", Scope::InPlace).unwrap(), "notifications_in_clips = true\n");
        fits(&panel);
        for stop in STOPS {
            assert_eq!(panel.shown(stop), panel.scene.stop(stop).is_some(), "{stop:?}");
        }
        panel.focus = Some(Stop::Notifications);
        assert_eq!(panel.input(key(Key::Left)), [Effect::Apply(Scope::InPlace)]);
        assert!(!panel.config.notifications_in_clips);
    }

    /// The page with more options over a daemon that knows the colours of the
    /// windows, on a desktop with `accent`.
    #[cfg(not(windows))]
    fn more_in_colour(texts: &'static Texts, accent: Option<Accent>) -> Panel {
        let mut panel = panel_in(texts);
        let Daemon::Running(info) = running(true) else { unreachable!() };
        panel.set_daemon(Daemon::Running(Info { system_theme: true, ..info }));
        panel.set_system_accent(accent);
        click(&mut panel, Control::More);
        panel
    }

    #[cfg(not(windows))]
    #[test]
    fn the_windows_take_the_accent_of_the_desktop() {
        let accent = Accent::from_color(Color(0x737bde));
        let mut panel = more_in_colour(Texts::of(Lang::En), Some(accent));
        let height = panel.scene.height;
        assert_eq!(height, more().scene.height, "no taller than without the choice");
        assert_eq!(fills(&panel, Control::Scheme(Scheme::Normal)), [("pill", PINK)]);
        assert_eq!(click(&mut panel, Control::Scheme(Scheme::System)), [Effect::Apply(Scope::InPlace)]);
        assert_eq!(fills(&panel, Control::Scheme(Scheme::System)), [("pill", accent.main)]);
        assert_eq!(panel.to_write(Scope::InPlace).merged_into("", Scope::InPlace).unwrap(), "theme = \"system\"\n");
        assert!(!texts(&panel).join(" ").contains("Matugen"));
        assert_eq!(panel.scene.height, height);
        for stop in STOPS {
            assert_eq!(panel.shown(stop), panel.scene.stop(stop).is_some(), "{stop:?}");
        }
        // What is painted in pink on purpose is the input overlay's own.
        let held = panel.scene.hits.iter().find(|(control, _)| *control == Control::Color(Shade::Held, PINK)).unwrap().1;
        assert!(panel.scene.items.contains(&Item::Pill { rect: held, color: PINK }));
        assert_eq!(panel.config.colors(Colors::STANDARD), Config::default().colors(Colors::STANDARD));
        shot("system-theme", &mut panel, 1.0);
        click(&mut panel, Control::More);
        assert_eq!(fills(&panel, Control::Fps(60)), [("pill", accent.main)]);
        shot("system-theme-settings", &mut panel, 1.0);
        click(&mut panel, Control::More);
        panel.focus = Some(Stop::Scheme);
        assert_eq!(panel.input(key(Key::Left)), [Effect::Apply(Scope::InPlace)]);
        assert_eq!((panel.config.theme, panel.accent()), (Scheme::Normal, Accent::PINK));
    }

    #[cfg(not(windows))]
    #[test]
    fn an_older_daemon_is_not_given_the_colours_of_the_windows() {
        assert!(Info::parse("system_theme=known").system_theme && !Info::parse("language=known").system_theme);
        let mut panel = more();
        assert!(!panel.shown(Stop::Scheme) && panel.scene.stop(Stop::Scheme).is_none());
        panel.set_daemon(Daemon::NotRunning);
        assert!(panel.shown(Stop::Scheme), "the next one to start knows them");
    }

    #[cfg(not(windows))]
    #[test]
    fn the_colours_of_the_windows_fit_in_every_language() {
        for &lang in Lang::ALL {
            let words = Texts::of(lang);
            for inputs in [Some(true), Some(false), None] {
                let mut panel = more_in_colour(words, None);
                let Daemon::Running(info) = panel.daemon.clone() else { unreachable!() };
                panel.set_daemon(Daemon::Running(Info { inputs, notifications: true, ..info }));
                let height = panel.scene.height;
                click(&mut panel, Control::Scheme(Scheme::System));
                assert_eq!(panel.scene.height, height, "{lang:?}: the note makes it no taller");
                assert_eq!(fills(&panel, Control::Scheme(Scheme::System)), [("pill", PINK)]);
                // The note is there as a whole.
                let note = words.get(Text::NoSystemColors);
                let lines: Vec<&str> = panel.scene.items.iter().filter_map(|item| match item {
                    Item::Text { text, color, .. } if *color == PALE_PINK => Some(text.trim()),
                    _ => None,
                }).collect();
                let bare = |text: &str| text.replace(' ', "");
                assert!(bare(&lines.concat()).contains(&bare(note)), "{lang:?}: {lines:?}");
                // No text of the first rows runs into another one.
                let top = panel.scene.stop(Stop::Scheme).unwrap().y;
                let places: Vec<(Rect, &str)> = panel.scene.items.iter().filter_map(|item| match item {
                    Item::Text { face, size, x, baseline, text, .. } if (top..top + 2.0 * ROW).contains(baseline) => Some((Rect::new(*x, baseline - 10.0, panel.fonts.width(*face, *size, text), 12.0), text.as_str())),
                    _ => None,
                }).collect();
                for (index, (rect, text)) in places.iter().enumerate() {
                    assert!(rect.x >= PAD - 0.5 && rect.right() <= WIDTH - PAD + 0.5, "{lang:?}: {text}");
                    for (there, other) in &places[index + 1..] {
                        assert!(rect.right() <= there.x || there.right() <= rect.x || rect.bottom() <= there.y || there.bottom() <= rect.y, "{lang:?} {inputs:?}: {text} runs into {other}");
                    }
                }
                if inputs == Some(true) && matches!(lang, Lang::De | Lang::Ar) {
                    shot(&format!("system-theme-{}", lang.code()), &mut panel, 1.0);
                }
            }
        }
    }

    #[test]
    fn both_pages_are_as_tall_as_the_taller_one() {
        let mut panel = more();
        click(&mut panel, Control::Voice(true));
        let (button, height) = (panel.scene.stop(Stop::More).unwrap(), panel.scene.height);
        click(&mut panel, Control::More);
        let other = panel.scene.stop(Stop::More).unwrap();
        // The button ends at the same place under either name.
        assert_eq!((other.y, other.right(), panel.scene.height), (button.y, button.right(), height));
    }

    #[test]
    fn the_phrase_is_recorded_from_the_panel_take_by_take() {
        let mut panel = more();
        click(&mut panel, Control::Voice(true));
        assert_eq!(click(&mut panel, Control::Phrase), [Effect::RecordPhrase]);
        let lit = |panel: &Panel| panel.scene.items.iter().any(|item| matches!(item, Item::Pill { rect, color } if (rect.w, rect.h, *color) == (10.0, 10.0, PINK) && rect.y > 200.0));
        panel.set_phrase(Spoken::Recording(Step::Ready { take: 1, refused: None }));
        assert!(texts(&panel).contains(&"Take 1 of 3. Get ready.".to_string()) && texts(&panel).contains(&"Cancel".to_string()) && !lit(&panel));
        panel.set_phrase(Spoken::Recording(Step::Speak { take: 1 }));
        assert!(texts(&panel).contains(&"Take 1 of 3. Say the phrase now.".to_string()) && lit(&panel));
        // The longest reason that a take does not count for.
        let why = "it lasted 0.9 s again, and the first take 0.5 s, so all takes start over";
        panel.set_phrase(Spoken::Recording(Step::Ready { take: 1, refused: Some(Refusal::UnlikeAgain { secs: 0.9, first: 0.5 }) }));
        assert!(texts(&panel).contains(&format!("The last take did not count: {why}.")), "{:?}", texts(&panel));
        fits(&panel);
        assert_eq!(click(&mut panel, Control::Phrase), [Effect::StopPhrase]);

        panel.set_phrase(Spoken::Kept(0.4));
        assert!(texts(&panel).contains(&"Recorded, 0.4 s long. A longer phrase saves fewer clips by mistake.".to_string()) && texts(&panel).contains(&"Record again".to_string()));
        panel.set_phrase(Spoken::Kept(1.04));
        assert!(texts(&panel).contains(&"Recorded, 1.0 s long.".to_string()));
        panel.set_phrase(Spoken::Failed("the microphone cannot be used: no such device".to_string()));
        assert!(texts(&panel).contains(&"The microphone cannot be used: no such device.".to_string()));
        assert_eq!(click(&mut panel, Control::Phrase), [Effect::RecordPhrase]);
    }

    #[test]
    fn recording_the_phrase_stops_when_its_row_goes_out_of_sight() {
        let recording = || {
            let mut panel = more();
            click(&mut panel, Control::Voice(true));
            panel.set_phrase(Spoken::Recording(Step::Speak { take: 2 }));
            panel
        };
        assert_eq!(click(&mut recording(), Control::More), [Effect::StopPhrase]);
        assert_eq!(click(&mut recording(), Control::Voice(false)), [Effect::Apply(Scope::InPlace), Effect::StopPhrase]);
        // Nothing to stop while none is recorded.
        let mut panel = more();
        assert!(click(&mut panel, Control::More).is_empty());
    }

    #[test]
    fn a_daemon_from_before_the_phrase_is_not_given_it() {
        let mut panel = more();
        let Daemon::Running(info) = running(true) else { unreachable!() };
        assert!(info.voice && info.voice_problem.is_none());
        panel.set_daemon(Daemon::Running(Info { voice: false, ..info.clone() }));
        assert!(!panel.shown(Stop::Voice) && texts(&panel).contains(&DAEMON_OLD.to_string()));
        // Why a daemon that knows it does not listen takes the place of the
        // explanation, while the phrase is on.
        let problem = Info { voice_problem: Some("the microphone cannot be used: no such device".to_string()), ..info };
        assert_eq!(Info::parse("voice=known\nvoice_problem=the microphone cannot be used: no such device").voice_problem, problem.voice_problem);
        panel.set_daemon(Daemon::Running(problem));
        assert!(texts(&panel).contains(&VOICE.to_string()));
        click(&mut panel, Control::Voice(true));
        let why = "The microphone cannot be used: no such device.".to_string();
        assert!(texts(&panel).contains(&why) && !texts(&panel).contains(&VOICE.to_string()));
        assert!(texts(&panel).contains(&EXPERIMENTAL.to_string()), "it stays beside the reason");
        // A reason that the panel found too is not said twice.
        panel.set_phrase(Spoken::Failed("the microphone cannot be used: no such device".to_string()));
        assert_eq!(texts(&panel).iter().filter(|text| **text == why).count(), 1);
        assert!(texts(&panel).contains(&VOICE.to_string()));
    }

    #[test]
    fn many_displays_and_long_names_stay_on_their_side() {
        let mut panel = panel_with_displays("", &["DP-1 A display with quite a long name", "DP-2 Another one with a name that is a lot longer than the row", "DP-3 C", "DP-4 D"]);
        click(&mut panel, Control::Displays);
        for index in 0..4 {
            let rect = panel.scene.hit_of(Control::Display(index)).unwrap();
            assert!(rect.x >= PAD + panel.texts.labels() && rect.right() <= PAD + SIDE && rect.bottom() < panel.scene.height, "{index}: {rect:?}");
            assert_eq!(panel.scene.hit(rect.x + 1.0, rect.middle()), Some(Control::Display(index)), "above what it covers");
        }
    }

    fn chord(key: Key, mods: Mods, name: &str) -> Input {
        Input::Key(KeyPress { key, mods, name: name.to_string() })
    }

    const ALT: Mods = Mods { ctrl: false, alt: true, shift: false, logo: false };

    #[test]
    fn every_control_is_there_and_answers_at_its_middle() {
        let panel = panel();
        let mut expected = vec![Control::Close, Control::Length, Control::Bitrate(-1), Control::Bitrate(1), Control::Save, Control::Capture, Control::Next, Control::Report, Control::Languages, Control::More];
        expected.extend([0, 1].map(Control::Record));
        expected.extend(FPS_CHOICES.map(Control::Fps));
        expected.extend([0, 1, 2].map(Control::Codec));
        expected.extend(Track::ALL.map(Control::Track));
        expected.extend([false, true].map(Control::Inputs));
        expected.extend([false, true].map(Control::Compress));
        expected.extend(Action::ALL.map(Control::Key));
        expected.push(Control::Film);
        expected.extend([Clip::Short, Clip::Medium].into_iter().flat_map(|clip| [-1, 1].map(|by| Control::ClipLength(clip, by))));
        expected.extend([true, false].map(Control::Fresh));
        for control in &expected {
            let (x, y) = middle(&panel, *control);
            let (x, y) = panel.to_panel(x, y);
            assert_eq!(panel.scene.hit(x, y), Some(*control));
        }
        assert_eq!(panel.scene.hits.len(), expected.len());
        for stop in STOPS {
            // Shown only with staged settings, with the input overlay on, with
            // small copies on, and while copies are made.
            let hidden = matches!(stop, Stop::Apply | Stop::Discard | Stop::Position | Stop::Theme | Stop::Size | Stop::Encoder | Stop::Original | Stop::Cancel | Stop::Display | Stop::Color(_) | Stop::OwnTrack | Stop::Scheme | Stop::Notifications | Stop::Voice | Stop::Phrase | Stop::Strictness);
            assert_eq!(panel.scene.stop(stop).is_some(), !hidden, "{stop:?} and its place for the focus ring");
        }
    }

    #[test]
    fn the_window_below_the_panel_is_captured_and_let_go() {
        let mut panel = panel();
        assert_eq!(click(&mut panel, Control::Capture), [Effect::Capture(0x5f3a)]);
        assert_eq!(click(&mut panel, Control::Next), [Effect::Remember("Minecraft 1.12.2".to_string())]);
        assert!(texts(&panel).contains(&"Minecraft 1.12.2".to_string()));
        let rect = panel.scene.stop(Stop::Next).unwrap();
        assert!(rect.right() <= PAD + SIDE, "both buttons fit: {}", rect.right());

        let Daemon::Running(mut info) = running(true) else { unreachable!() };
        (info.picked, info.window, info.source) = (Some("Minecraft 1.12.2".to_string()), None, Some("window".to_string()));
        panel.set_daemon(Daemon::Running(info.clone()));
        assert_eq!(panel.source_note(), Some(("Records only the window you picked", false)));
        assert_eq!(click(&mut panel, Control::Capture), [Effect::Release]);
        info.remembered = Some(true);
        panel.set_daemon(Daemon::Running(info.clone()));
        assert_eq!(click(&mut panel, Control::Next), [Effect::Forget("Minecraft 1.12.2".to_string())]);
        shot("captured", &mut panel, 1.0);

        // Nothing to press: no window, no Hyprland, an older daemon.
        for (capture, text) in [(Some(true), "No other window to capture"), (Some(false), "Works on Hyprland only"), (None, DAEMON_OLD)] {
            (info.capture, info.picked) = (capture, None);
            panel.set_daemon(Daemon::Running(info.clone()));
            assert!(panel.scene.stop(Stop::Capture).is_none() && panel.scene.stop(Stop::Next).is_none());
            assert!(texts(&panel).contains(&text.to_string()), "{text}");
        }
    }

    #[test]
    fn a_bug_can_be_reported_from_the_panel() {
        let mut panel = panel();
        assert_eq!(click(&mut panel, Control::Report), [Effect::Report]);
    }

    #[test]
    fn the_input_overlay_turns_on_without_a_question_while_recording() {
        let mut panel = panel();
        assert!(!panel.config.input_overlay);
        assert_eq!(click(&mut panel, Control::Inputs(true)), [Effect::Apply(Scope::InPlace)]);
        assert!(panel.config.input_overlay && !panel.staged);
        assert!(panel.scene.stop(Stop::Position).is_some());
        assert_eq!(click(&mut panel, Control::Inputs(true)), []);
        shot("input-overlay", &mut panel, 1.0);
        assert_eq!(click(&mut panel, Control::Inputs(false)), [Effect::Apply(Scope::InPlace)]);
        assert!(panel.scene.stop(Stop::Position).is_none());
    }

    const COMPRESS_STOPS: [Stop; 3] = [Stop::Size, Stop::Encoder, Stop::Original];

    #[test]
    fn the_settings_are_split_over_two_sides() {
        let mut panel = panel();
        let height = panel.scene.height;
        for (on, off) in [(Control::Inputs(true), Control::Inputs(false)), (Control::Compress(true), Control::Compress(false))] {
            click(&mut panel, on);
            // The left side is the taller one, so nothing below them moves.
            assert_eq!(panel.scene.height, height);
            click(&mut panel, off);
        }
        click(&mut panel, Control::Inputs(true));
        click(&mut panel, Control::Compress(true));
        assert_eq!(panel.scene.height, height, "both of them");
        click(&mut panel, Control::Key(Action::Screenshot));
        assert_eq!(panel.scene.height, height, "waiting for a key");
        // It fits a 1080p screen at a scale of 1.25 without being shrunk.
        assert!(height <= 864.0 - 2.0 * MARGIN, "{height}");
        let right = [
            Stop::ClipLength(Clip::Short), Stop::ClipLength(Clip::Medium), Stop::Fresh,
            Stop::Inputs, Stop::Position, Stop::Theme, Stop::Compress, Stop::Size, Stop::Encoder, Stop::Original,
        ];
        for (stop, rect) in &panel.scene.stops {
            match stop {
                Stop::Save | Stop::Film | Stop::Language | Stop::More | Stop::Report | Stop::Close | Stop::Cancel | Stop::Apply | Stop::Discard => {}
                stop if right.contains(stop) => assert!(rect.x >= RIGHT_SIDE + panel.texts.labels() && rect.right() <= RIGHT_SIDE + SIDE, "{stop:?} at {rect:?}"),
                _ => assert!(rect.x >= PAD && rect.right() <= PAD + SIDE, "{stop:?} at {rect:?}"),
            }
        }
        assert_eq!(panel.scene.stop(Stop::ClipLength(Clip::Short)).unwrap().y, panel.scene.stop(Stop::Record).unwrap().y);
    }

    #[test]
    fn small_copies_are_set_up_without_a_question_while_recording() {
        let mut panel = panel();
        assert!(COMPRESS_STOPS.iter().all(|stop| panel.scene.stop(*stop).is_none()));
        assert!(!texts(&panel).join(" ").contains("trash"));
        let applied = [Effect::Apply(Scope::InPlace)];
        assert_eq!(click(&mut panel, Control::Compress(true)), applied);
        assert!(COMPRESS_STOPS.iter().all(|stop| panel.scene.stop(*stop).is_some()));
        assert!(texts(&panel).join(" ").contains("Clips over 30 s may look trash at 10 MB."));
        assert!(texts(&panel).join(" ").contains("Copies are made after you close the game."));
        assert_eq!(click(&mut panel, Control::Size(50)), applied);
        assert!(texts(&panel).join(" ").contains("Clips over 150 s may look trash at 50 MB."));
        assert_eq!(click(&mut panel, Control::Size(500)), applied);
        assert!(!texts(&panel).join(" ").contains("trash"));
        assert_eq!(click(&mut panel, Control::Encoder(Encoder::Gpu)), applied);
        assert_eq!(click(&mut panel, Control::Original(false)), applied);
        assert_eq!(click(&mut panel, Control::Original(false)), []);
        assert!(!panel.staged);
        assert_eq!(panel.config, Config { compress: true, compress_size_mb: 500, compress_encoder: Encoder::Gpu, keep_original: false, ..Config::default() });
        // Off hides the rows and keeps what they were set to.
        assert_eq!(click(&mut panel, Control::Compress(false)), applied);
        assert!(COMPRESS_STOPS.iter().all(|stop| panel.scene.stop(*stop).is_none()));
        assert_eq!(panel.config.compress_size_mb, 500);
    }

    #[test]
    fn copies_can_be_cancelled_while_there_are_any() {
        let with = |copies: usize, game: &str| {
            let Daemon::Running(info) = running(!game.is_empty()) else { unreachable!() };
            Daemon::Running(Info { copies, game: game.to_string(), ..info })
        };
        assert_eq!(Info::parse("compress=known\ncopies=3").copies, 3);
        let mut panel = panel();
        let height = panel.scene.height;
        assert!(panel.scene.stop(Stop::Cancel).is_none());
        panel.set_daemon(with(3, ""));
        assert!(texts(&panel).join(" ").contains("Cancel compressing 3 clips left"));
        assert_eq!(click(&mut panel, Control::Cancel), [Effect::CancelCopies]);
        panel.set_daemon(with(1, ""));
        assert!(texts(&panel).join(" ").contains("1 clip left"));
        // Beside the longest game name nothing runs into anything.
        panel.set_daemon(with(12, &"Hollow Knight Silksong ".repeat(9)));
        assert!(texts(&panel).join(" ").contains("12 clips wait until the game is closed"));
        let rect = panel.scene.stop(Stop::Cancel).unwrap();
        for item in &panel.scene.items {
            if let Item::Text { face, size, x, baseline, text, .. } = item {
                let end = x + panel.fonts.width(*face, *size, text);
                assert!(end <= WIDTH - PAD + 0.5, "{text} ends at {end}");
                assert!(text == "Cancel compressing" || *baseline < rect.y || *baseline - size * 0.7 > rect.bottom() || end <= rect.x || *x >= rect.right(), "{text} is under the button");
            }
        }
        assert_eq!(panel.scene.height, height);
        panel.focus = Some(Stop::Close);
        panel.input(key(Key::Tab));
        assert_eq!(panel.focus, Some(Stop::Cancel));
        assert_eq!(panel.input(key(Key::Enter)), [Effect::CancelCopies]);
        // The button goes with the last copy, and the focus stays on a control.
        panel.set_daemon(with(0, ""));
        assert!(panel.scene.stop(Stop::Cancel).is_none() && panel.scene.stop(panel.focus.unwrap()).is_some());
    }

    #[test]
    fn the_keyboard_sets_up_small_copies() {
        let mut panel = panel();
        let applied = [Effect::Apply(Scope::InPlace)];
        panel.focus = Some(Stop::Compress);
        assert_eq!(panel.input(key(Key::Enter)), applied);
        assert_eq!(panel.input(key(Key::Tab)), []);
        assert_eq!(panel.focus, Some(Stop::Size));
        assert_eq!(panel.input(key(Key::Right)), applied);
        assert_eq!(panel.input(key(Key::Left)), applied);
        assert_eq!(panel.input(key(Key::Left)), []);
        panel.input(key(Key::Tab));
        assert_eq!(panel.input(key(Key::Right)), applied);
        panel.input(key(Key::Tab));
        assert_eq!(panel.input(key(Key::Right)), applied);
        assert_eq!(panel.config, Config { compress: true, compress_encoder: Encoder::Gpu, keep_original: false, ..Config::default() });
        panel.input(key(Key::Tab));
        assert_eq!(panel.focus, Some(Stop::Save));
    }

    #[test]
    fn small_copies_are_offered_only_by_a_daemon_that_knows_them() {
        assert!(Info::parse("compress=known").compress && !Info::parse("state=idle").compress);
        let mut panel = panel();
        click(&mut panel, Control::Compress(true));
        panel.focus = Some(Stop::Original);
        let Daemon::Running(info) = running(true) else { unreachable!() };
        panel.set_daemon(Daemon::Running(Info { compress: false, ..info }));
        assert_eq!(panel.focus, Some(Stop::Key(Action::Save)));
        assert!(panel.scene.stop(Stop::Compress).is_none() && panel.scene.stop(Stop::Size).is_none());
        panel.set_daemon(Daemon::NotRunning);
        assert!(panel.scene.stop(Stop::Compress).is_some());
    }

    #[test]
    fn the_input_overlay_is_dragged_over_the_small_screen() {
        let mut panel = panel();
        click(&mut panel, Control::Inputs(true));
        let screen = panel.scene.stop(Stop::Position).unwrap();
        let (fit, origin) = panel.placement();
        let at = |x: f32, y: f32| (origin.0 + (screen.x + x * screen.w) * fit, origin.1 + (screen.y + y * screen.h) * fit);
        let (x, y) = at(0.5, 0.5);
        assert_eq!(panel.input(Input::Press { x, y }), [Effect::ApplySoon(Scope::InPlace)]);
        assert_eq!(panel.config.input_overlay_position, [50, 50]);
        // Past a corner it stays in that corner.
        let (x, y) = at(1.3, -0.4);
        assert_eq!(panel.input(Input::PointerMove { x, y }), [Effect::ApplySoon(Scope::InPlace)]);
        assert_eq!(panel.config.input_overlay_position, [100, 0]);
        assert_eq!(panel.config.duration_secs, Config::default().duration_secs);
        assert_eq!(panel.input(Input::Release { x, y }), [Effect::Apply(Scope::InPlace)]);
        let (x, y) = at(0.2, 0.2);
        assert_eq!(panel.input(Input::PointerMove { x, y }), []);
    }

    #[test]
    fn the_keyboard_turns_the_input_overlay_on_and_moves_it() {
        let mut panel = panel();
        panel.focus = Some(Stop::Inputs);
        assert_eq!(panel.input(key(Key::Enter)), [Effect::Apply(Scope::InPlace)]);
        panel.input(key(Key::Tab));
        assert_eq!(panel.focus, Some(Stop::Position));
        let mut corners = Vec::new();
        for _ in 0..4 {
            assert_eq!(panel.input(key(Key::Enter)), [Effect::ApplySoon(Scope::InPlace)]);
            corners.push(panel.config.input_overlay_position);
        }
        assert_eq!(corners, [[2, 3], [98, 3], [98, 97], [2, 97]]);
        panel.input(key(Key::Right));
        assert_eq!(panel.config.input_overlay_position, [7, 97]);
        panel.input(key(Key::Tab));
        assert_eq!(panel.input(key(Key::Right)), [Effect::Apply(Scope::InPlace)]);
        assert_eq!(panel.config.input_overlay_theme, Theme::Custom);
        assert_eq!(click(&mut panel, Control::Theme(Theme::Standard)), [Effect::Apply(Scope::InPlace)]);
    }

    #[test]
    fn the_input_overlay_is_offered_only_where_it_can_work() {
        for (line, hint) in [("", DAEMON_OLD), ("\ninput_overlay=missing", INPUTS_MISSING)] {
            let mut panel = panel();
            panel.set_daemon(Daemon::Running(Info::parse(&format!("state=idle{line}"))));
            assert_eq!(panel.inputs_hint(), Some(hint));
            assert!(panel.scene.stop(Stop::Inputs).is_none());
            assert!(panel.scene.items.iter().any(|item| matches!(item, Item::Text { text, .. } if text == hint)));
        }
        // An overlay that is on can be turned off after the helper is gone.
        let mut panel = panel();
        panel.config.input_overlay = true;
        panel.set_daemon(Daemon::Running(Info::parse("state=idle\ninput_overlay=missing")));
        assert_eq!(click(&mut panel, Control::Inputs(false)), [Effect::Apply(Scope::InPlace)]);
    }

    #[test]
    fn controls_stay_inside_the_panel_and_do_not_overlap() {
        let mut panel = panel();
        click(&mut panel, Control::Inputs(true));
        let hits = &panel.scene.hits;
        for (index, (control, rect)) in hits.iter().enumerate() {
            assert!(rect.x >= PAD && rect.right() <= WIDTH - PAD && rect.y >= 0.0 && rect.bottom() <= panel.scene.height, "{control:?} leaves the panel");
            for (other, there) in &hits[index + 1..] {
                let apart = rect.right() <= there.x || there.right() <= rect.x || rect.bottom() <= there.y || there.bottom() <= rect.y;
                assert!(apart, "{control:?} overlaps {other:?}");
            }
        }
    }

    #[test]
    fn text_stays_between_the_margins() {
        let mut panel = panel();
        panel.set_note("saved /home/someone/Videos/clips/Hollow Knight Silksong/Replay_2026-12-22_18-04-59.mp4", false);
        let mut info = Info::parse("state=idle\nstatus=cannot record: the capture helper is missing CAP_SYS_ADMIN, run: sudo setcap cap_sys_admin+ep /usr/local/bin/nvr-kms-helper and then start the daemon again");
        info.keys[..3].clone_from_slice(&[
            "save key ALT+F10: not registered, bind ALT+F10 to this command in your desktop's shortcut settings: nvr save".to_string(),
            "overlay key ALT+Z: not registered, your Hyprland config already binds ALT+Z".to_string(),
            String::new(),
        ]);
        panel.set_daemon(Daemon::Running(info));
        let mut texts = 0;
        for item in &panel.scene.items {
            if let Item::Text { face, size, x, text, .. } = item {
                let right = x + panel.fonts.width(*face, *size, text);
                assert!(*x >= PAD - 0.5 && right <= WIDTH - PAD + 0.5, "{text:?} spans {x} to {right}");
                texts += 1;
            }
        }
        assert!(texts > 20);
    }

    #[test]
    fn the_slider_covers_five_seconds_through_five_minutes_in_steps_of_five() {
        let mut panel = panel();
        let (fit, origin) = panel.placement();
        assert_eq!(fit, 1.0);
        let (_, y) = middle(&panel, Control::Length);
        let at = |share: f32| origin.0 + KNOB_START + share * KNOB_TRAVEL;
        assert_eq!(panel.input(Input::Press { x: at(0.0), y }), [Effect::ApplySoon(Scope::InPlace)]);
        assert_eq!(panel.config.duration_secs, 5);
        // Dragging goes on outside the slider, and past its ends.
        assert_eq!(panel.input(Input::PointerMove { x: at(0.5), y: y + 200.0 }), [Effect::ApplySoon(Scope::InPlace)]);
        assert_eq!(panel.config.duration_secs, 155);
        panel.input(Input::PointerMove { x: at(2.0), y });
        assert_eq!(panel.config.duration_secs, 300);
        panel.input(Input::PointerMove { x: at(0.26), y });
        assert_eq!(panel.config.duration_secs % 5, 0);
        // Letting go writes the setting at once.
        assert_eq!(panel.input(Input::Release { x: at(0.26), y }), [Effect::Apply(Scope::InPlace)]);
        assert_eq!(panel.input(Input::PointerMove { x: at(0.9), y }), []);
        assert_eq!(panel.config.duration_secs, 80);
    }

    #[test]
    fn the_wheel_moves_the_slider_and_the_bitrate() {
        let mut panel = panel();
        let (x, y) = middle(&panel, Control::Length);
        panel.config.duration_secs = 30;
        assert_eq!(panel.input(Input::Scroll { x, y, steps: 2 }), [Effect::ApplySoon(Scope::InPlace)]);
        assert_eq!(panel.config.duration_secs, 40);
        panel.input(Input::Scroll { x, y, steps: -100 });
        assert_eq!(panel.config.duration_secs, 5);
        assert_eq!(panel.input(Input::Scroll { x, y, steps: -1 }), []);
        let (x, y) = middle(&panel, Control::Bitrate(1));
        panel.input(Input::Scroll { x, y, steps: -2 });
        assert_eq!(panel.config.bitrate_mbps, 10);
    }

    #[test]
    fn clicks_change_frame_rate_codec_bitrate_and_tracks() {
        // Nothing records, so there is no buffer to lose and no need to ask.
        let mut panel = panel();
        panel.set_daemon(running(false));
        assert_eq!(click(&mut panel, Control::Fps(144)), [Effect::Apply(Scope::All)]);
        assert_eq!(panel.config.fps, 144);
        assert_eq!(click(&mut panel, Control::Fps(144)), []);
        assert_eq!(click(&mut panel, Control::Codec(1)), [Effect::Apply(Scope::All)]);
        assert_eq!(panel.config.codec, "hevc");
        assert_eq!(click(&mut panel, Control::Bitrate(1)), [Effect::ApplySoon(Scope::All)]);
        assert_eq!(panel.config.bitrate_mbps, 25);
        assert_eq!(click(&mut panel, Control::Track(Track::Mic)), [Effect::Apply(Scope::All)]);
        assert!(!panel.staged && panel.scene.stop(Stop::Apply).is_none());
        assert_eq!(panel.config.audio_tracks, [Track::Game, Track::Background, Track::Mic]);
        click(&mut panel, Control::Track(Track::Game));
        assert_eq!(panel.config.audio_tracks, [Track::Background, Track::Mic]);
        click(&mut panel, Control::Track(Track::Game));
        assert_eq!(panel.config.audio_tracks, [Track::Game, Track::Background, Track::Mic]);
        assert_eq!(click(&mut panel, Control::Save), [Effect::SaveClip]);
        assert_eq!(click(&mut panel, Control::Close), [Effect::Close]);
    }

    #[test]
    fn a_hand_ordered_track_list_keeps_its_order() {
        let mut tracks = vec![Track::Mic, Track::Game];
        toggle_track(&mut tracks, Track::Background);
        assert_eq!(tracks, [Track::Mic, Track::Game, Track::Background]);
    }

    #[test]
    fn bitrate_steps_through_one_and_the_multiples_of_five() {
        assert_eq!(stepped_bitrate(1, 1), 5);
        assert_eq!(stepped_bitrate(20, 1), 25);
        assert_eq!(stepped_bitrate(22, 1), 25);
        assert_eq!(stepped_bitrate(300, 1), 300);
        assert_eq!(stepped_bitrate(22, -1), 20);
        assert_eq!(stepped_bitrate(20, -1), 15);
        assert_eq!(stepped_bitrate(5, -1), 1);
        assert_eq!(stepped_bitrate(1, -1), 1);
    }

    #[test]
    fn a_frame_rate_from_the_config_file_joins_the_choices() {
        assert_eq!(fps_choices(60), FPS_CHOICES);
        assert_eq!(fps_choices(75), [30, 60, 75, 120, 144, 240]);
    }

    #[test]
    fn a_press_outside_the_panel_closes_it_and_one_on_its_ground_does_not() {
        let mut panel = panel();
        assert_eq!(panel.input(Input::Press { x: 20.0, y: 20.0 }), [Effect::Close]);
        let (_, origin) = panel.placement();
        assert_eq!(panel.input(Input::Press { x: origin.0 + 8.0, y: origin.1 + 40.0 }), []);
    }

    #[test]
    fn the_keyboard_reaches_and_changes_every_setting() {
        let mut panel = panel();
        assert_eq!(panel.input(key(Key::Tab)), []);
        assert_eq!(panel.focus, Some(Stop::Record));
        // A game is recorded, so the mode stops nothing and goes out at once.
        assert_eq!(panel.input(key(Key::Right)), [Effect::Apply(Scope::Mode)]);
        assert_eq!(panel.config.record, "always");
        assert_eq!(panel.input(key(Key::Right)), [], "there is no third mode");
        panel.input(key(Key::Tab));
        assert_eq!(panel.focus, Some(Stop::Capture));
        assert_eq!(panel.input(key(Key::Enter)), [Effect::Capture(0x5f3a)]);
        panel.input(key(Key::Tab));
        assert_eq!(panel.input(key(Key::Enter)), [Effect::Remember("Minecraft 1.12.2".to_string())]);
        panel.input(key(Key::Tab));
        assert_eq!(panel.focus, Some(Stop::Length));
        assert_eq!(panel.input(key(Key::Left)), [Effect::ApplySoon(Scope::InPlace)]);
        assert_eq!(panel.config.duration_secs, 295);
        panel.input(key(Key::Home));
        assert_eq!(panel.config.duration_secs, 5);
        panel.input(key(Key::Tab));
        panel.input(key(Key::Right));
        assert_eq!(panel.config.fps, 120);
        panel.input(key(Key::Down));
        panel.input(key(Key::Left));
        assert_eq!(panel.config.bitrate_mbps, 15);
        panel.input(key(Key::Tab));
        panel.input(key(Key::Right));
        panel.input(key(Key::Right));
        panel.input(key(Key::Right));
        assert_eq!(panel.config.codec, "av1");
        panel.input(key(Key::Tab));
        panel.input(key(Key::Right));
        assert_eq!(panel.focus, Some(Stop::Track(Track::Background)));
        assert_eq!(panel.input(key(Key::Space)), []);
        assert_eq!(panel.config.audio_tracks, [Track::Game]);
        panel.input(key(Key::BackTab));
        assert_eq!(panel.focus, Some(Stop::Track(Track::Game)));
        // A recording runs, so all of that is staged, and the two buttons
        // for staged settings sit between the hotkeys and "Save clip".
        for _ in 0..15 {
            panel.input(key(Key::Tab));
        }
        assert_eq!(panel.focus, Some(Stop::Apply));
        panel.input(key(Key::Tab));
        assert_eq!(panel.focus, Some(Stop::Discard));
        panel.input(key(Key::Tab));
        assert_eq!(panel.focus, Some(Stop::Save));
        assert_eq!(panel.input(key(Key::Enter)), [Effect::SaveClip]);
        panel.input(key(Key::Tab));
        assert_eq!(panel.input(key(Key::Enter)), [Effect::Film]);
        panel.input(key(Key::Tab));
        assert_eq!(panel.focus, Some(Stop::Language));
        panel.input(key(Key::Tab));
        assert!(panel.input(key(Key::Enter)).is_empty() && panel.more);
        assert!(panel.input(key(Key::Enter)).is_empty() && !panel.more);
        panel.input(key(Key::Tab));
        assert_eq!(panel.input(key(Key::Enter)), [Effect::Report]);
        panel.input(key(Key::Tab));
        assert_eq!(panel.input(key(Key::Enter)), [Effect::Close]);
        panel.input(key(Key::Tab));
        assert_eq!(panel.focus, Some(Stop::Record), "the focus wraps around");
        assert_eq!(panel.input(key(Key::Escape)), [Effect::Close]);
    }

    #[test]
    fn a_hotkey_is_set_by_clicking_it_and_pressing_the_new_keys() {
        let mut panel = panel();
        assert_eq!(click(&mut panel, Control::Key(Action::Save)), []);
        assert!(panel.captures_keys());
        // A letter alone would swallow typing, and ALT+Z is the other hotkey.
        assert_eq!(panel.input(chord(Key::Other, Mods::default(), "k")), []);
        assert_eq!(panel.input(chord(Key::Other, ALT, "z")), []);
        assert!(panel.captures_keys());
        assert_eq!(note_words(&panel).unwrap(), "ALT+Z is already the overlay key.");
        assert_eq!(panel.input(chord(Key::Other, Mods { ctrl: true, ..ALT }, "F9")), [Effect::Apply(Scope::InPlace)]);
        assert_eq!(panel.config.save_key, "CTRL+ALT+F9");
        assert!(!panel.captures_keys() && panel.note.is_none());
        // Escape here means "leave the key as it is", not "close".
        panel.input(key(Key::Tab));
        panel.focus = Some(Stop::Key(Action::Overlay));
        panel.input(key(Key::Enter));
        assert!(panel.captures_keys());
        assert_eq!(panel.input(chord(Key::Escape, Mods::default(), "Escape")), []);
        assert_eq!(panel.config.overlay_key, "ALT+Z");
        // Backspace removes the key.
        panel.input(key(Key::Enter));
        assert_eq!(panel.input(chord(Key::Backspace, Mods::default(), "BackSpace")), [Effect::Apply(Scope::InPlace)]);
        assert_eq!(panel.config.overlay_key, "");
        assert_eq!(panel.config.key(Action::Overlay), None);
    }

    #[test]
    fn a_small_screen_shrinks_the_panel_and_clicks_still_land() {
        let mut panel = panel();
        panel.resize(800.0, 480.0);
        let (fit, origin) = panel.placement();
        assert!(fit < 1.0 && origin.1 >= MARGIN - 1.0, "fit {fit}, origin {origin:?}");
        assert!(origin.1 + panel.scene.height * fit <= 480.0 - MARGIN + 1.0);
        assert_eq!(click(&mut panel, Control::Fps(30)), []);
        assert_eq!(panel.config.fps, 30);
    }

    #[test]
    fn the_status_names_the_game_and_the_daemon() {
        let mut panel = panel();
        assert_eq!(panel.status(), ("Recording", "Hollow Knight Silksong".to_string(), "HDMI-A-1 2560x1440 at 60 fps, h264, buffered 42 of 300 s, 96 MiB".to_string()));
        panel.set_daemon(Daemon::Running(Info::parse("state=idle\ngame=\nstatus=not recording, no game is running")));
        assert_eq!(panel.status(), ("Idle", String::new(), "Not recording, no game is running".to_string()));
        panel.set_daemon(Daemon::NotRunning);
        assert_eq!(panel.status().0, "Daemon not running");
    }

    #[test]
    fn a_hotkey_the_compositor_did_not_take_gets_its_reason_shown() {
        let mut panel = panel();
        assert_eq!(panel.key_note(Action::Save), Some(("Registered with Hyprland".to_string(), false)));
        let before = panel.scene.height;
        let mut info = Info::parse("state=idle\nfilm=\nsave=save key: not set");
        info.keys[1] = "overlay key ALT+Z: not registered, add to your Sway config: bindsym Mod1+z exec nvr overlay".to_string();
        panel.set_daemon(Daemon::Running(info));
        assert_eq!(panel.key_note(Action::Save), None);
        assert_eq!(panel.key_note(Action::Overlay), Some(("Add to your Sway config: bindsym Mod1+z exec nvr overlay".to_string(), true)));
        assert!(panel.scene.height > before - 18.0);
        assert!(panel.take_stale());
        assert!(!panel.take_stale());
    }

    #[test]
    fn the_codes_say_in_english_what_the_lines_say() {
        let lines = "state=recording\ngame=G\nstatus=recording HDMI-A-1 2560x1440 at 60 fps, h264, buffered 42 of 300 s, 96 MiB\nbuffered=42\nsave=save key ALT+F10: not registered, your Hyprland config already binds ALT+F10";
        let codes = "\nstatus_code=recording\nstatus_output=HDMI-A-1\nstatus_size=2560x1440\nstatus_fps=60\nstatus_codec=h264\nstatus_of=300\nstatus_mib=96\nsave_state=taken Hyprland";
        let (mut old, mut new) = (panel(), panel());
        old.set_daemon(Daemon::Running(Info::parse(lines)));
        new.set_daemon(Daemon::Running(Info::parse(&format!("{lines}{codes}"))));
        assert_eq!(texts(&old), texts(&new));
    }

    #[test]
    fn a_display_keeps_the_letters_of_its_name() {
        let line = "state=recording\nstatus=recording eDP-1 1920x1080 at 60 fps, h264, buffered 42 of 300 s, 96 MiB\nbuffered=42";
        let codes = "\nstatus_code=recording\nstatus_output=eDP-1\nstatus_size=1920x1080\nstatus_fps=60\nstatus_codec=h264\nstatus_of=300\nstatus_mib=96";
        let status = |reply: &str| {
            let mut panel = panel();
            panel.set_daemon(Daemon::Running(Info::parse(reply)));
            panel.status().2
        };
        assert_eq!(status(&format!("{line}{codes}")), "eDP-1 1920x1080 at 60 fps, h264, buffered 42 of 300 s, 96 MiB");
        // The line of a daemon without the codes begins with a capital letter,
        // whatever it begins with.
        assert_eq!(status(line), "EDP-1 1920x1080 at 60 fps, h264, buffered 42 of 300 s, 96 MiB");
    }

    #[test]
    fn every_key_state_is_read() {
        let named = |text: &str| text.to_string();
        let states = [
            ("unset", KeyState::Unset),
            ("registered", KeyState::Registered),
            ("taken KDE Plasma", KeyState::Taken(named("KDE Plasma"))),
            ("refused KDE Plasma\tno: such = key", KeyState::Refused(named("KDE Plasma"), named("no: such = key"))),
            ("sway bindsym Mod1+F10 exec nvr save", KeyState::Sway(named("bindsym Mod1+F10 exec nvr save"))),
            ("manual nvr save", KeyState::Manual(named("nvr save"))),
            ("used", KeyState::Used),
        ];
        let names = ["save_state", "overlay_state", "record_key_state", "short_clip_key_state", "medium_clip_key_state", "screenshot_key_state"];
        for (value, state) in states {
            for (action, name) in Action::ALL.into_iter().zip(names) {
                let mut expected: [Option<KeyState>; Action::COUNT] = Default::default();
                expected[action as usize] = Some(state.clone());
                assert_eq!(Info::parse(&format!("{name}={value}")).key_states, expected, "{name}={value}");
            }
        }
        // One that a newer daemon may say, and one that lacks what it needs.
        for value in ["", "stolen", "taken", "refused Hyprland", "sway", "manual"] {
            assert_eq!(Info::parse(&format!("save_state={value}")).key_states[0], None, "{value:?}");
        }
    }

    #[test]
    fn every_status_is_read() {
        let recording = "status_code=recording\nstatus_size=2560x1440\nstatus_fps=60\nstatus_of=300";
        let full = Status::Recording { output: Some("HDMI-A-1".to_string()), size: (2560, 1440), fps: 60, codec: Some("h264".to_string()), of: 300, mib: Some(96) };
        for (lines, state) in [
            ("status_code=idle", Status::Idle),
            ("status_code=starting", Status::Starting),
            ("status_code=begins", Status::Begins),
            ("status_code=cannot\nstatus_why=no card: a=b", Status::Cannot("no card: a=b".to_string())),
            (recording, Status::Recording { output: None, size: (2560, 1440), fps: 60, codec: None, of: 300, mib: None }),
            (&format!("{recording}\nstatus_output=HDMI-A-1\nstatus_codec=h264\nstatus_mib=96"), full),
        ] {
            assert_eq!(Info::parse(lines).state, Some(state), "{lines}");
        }
        for lines in ["", "status=recording", "status_code=asleep", "status_code=cannot", "status_code=recording", &recording.replace("2560x1440", "2560")] {
            assert_eq!(Info::parse(lines).state, None, "{lines}");
        }
    }

    #[test]
    fn with_codes_nothing_of_the_daemon_is_left_in_english() {
        check_words_of_codes(coded);
    }

    #[test]
    fn a_line_without_a_code_stays_as_the_daemon_says_it() {
        check_lines_without_codes(panel_in, coded);
    }

    #[test]
    fn a_note_about_a_key_takes_no_more_lines_than_in_english() {
        check_key_notes_take_no_more_lines();
    }

    #[test]
    fn a_note_after_an_action_loses_at_most_the_end_of_its_path() {
        check_notes_of_actions_lose_no_words(panel_in, quiet);
    }

    #[test]
    fn a_note_that_fits_is_broken_only_at_its_spaces() {
        check_notes_that_fit_are_broken_as_any_text(panel_in, quiet);
    }

    #[test]
    fn a_path_goes_on_at_the_right_edge_of_the_turned_panel() {
        check_a_path_on_two_lines_of_the_turned_panel(panel_in, quiet);
    }

    #[test]
    fn a_refused_take_is_said_in_the_language() {
        check_a_refused_take_is_said_in_the_language(panel_in, quiet);
    }

    #[test]
    fn a_refused_take_takes_no_more_lines_than_in_english() {
        check_refused_takes_take_no_more_lines(panel_in, quiet);
    }

    #[test]
    fn the_two_names_of_the_daemon_are_said_in_the_language() {
        check_the_two_names_of_the_daemon(panel_in, quiet);
    }

    #[test]
    fn a_short_note_about_a_key_leaves_the_panel_as_tall() {
        check_a_short_note_leaves_the_panel_as_tall(panel_in, quiet);
    }

    #[test]
    fn what_the_daemon_wrote_reads_from_the_left_in_every_line() {
        check_values_read_from_the_left_in_every_line();
    }

    #[test]
    fn a_note_that_is_known_is_said_in_the_language() {
        check_a_known_note_is_said_in_the_language(panel_in);
    }

    #[test]
    fn a_note_that_is_not_known_stays_as_it_is() {
        check_an_unknown_note_stays_as_it_is(panel_in);
    }

    #[test]
    fn an_english_note_is_the_line_that_came() {
        check_an_english_note_is_the_line_that_came(panel_in);
    }

    #[test]
    fn a_note_on_the_panel_follows_a_change_of_language() {
        check_a_note_follows_the_language(running(true));
    }

    #[test]
    fn an_entry_keeps_its_first_letter() {
        check_an_entry_keeps_its_first_letter(panel_in, coded);
    }

    #[test]
    fn lengths_and_memory_read_as_a_person_would_say_them() {
        let english = Texts::of(Lang::En);
        assert_eq!(length_text(english, 5), "5 s");
        assert_eq!(length_text(english, 60), "1 min");
        assert_eq!(length_text(english, 150), "2 min 30 s");
        assert_eq!(memory_text(english, &Config::default()), "about 750 MB of memory");
        assert_eq!(memory_text(english, &Config { bitrate_mbps: 50, ..Config::default() }), "about 1.9 GB of memory");
    }

    /// A daemon that records and names what the recording holds.
    fn recording_from(source: &str) -> Daemon {
        let Daemon::Running(mut info) = recording_with_defaults() else { unreachable!() };
        info.source = Some(source.to_string());
        Daemon::Running(info)
    }

    #[test]
    fn the_record_row_says_what_is_recorded() {
        let mut panel = panel();
        assert_eq!(panel.source_note(), None, "a daemon from before the line says nothing");
        let lines = [
            ("window", "Records the game's window only", false),
            ("waiting", "Records black until the game opens a window", false),
            ("screen", "Records the whole screen", false),
            ("no_window", "Whole screen: the game has shown no window", true),
            ("unsupported", "Whole screen: this desktop cannot record one window", true),
        ];
        let below = middle(&panel, Control::Fps(60));
        for (source, line, problem) in lines {
            panel.set_daemon(recording_from(source));
            assert_eq!(panel.source_note(), Some((line, problem)));
            assert!(texts(&panel).contains(&line.to_string()));
            assert!(panel.fonts.width(Face::Regular, 13.0, line) <= WIDTH - 2.0 * PAD - panel.texts.labels(), "{line} fits on one line");
            assert_eq!(middle(&panel, Control::Fps(60)), below, "the controls below stay where they are");
            shot(&format!("source-{source}"), &mut panel, 1.0);
        }
        // A name this panel does not know, and a daemon that is not recording.
        panel.set_daemon(recording_from("something new"));
        assert_eq!(panel.source_note(), None);
        let Daemon::Running(mut info) = recording_from("window") else { unreachable!() };
        info.recording = false;
        panel.set_daemon(Daemon::Running(info));
        assert_eq!(panel.source_note(), None);
    }

    /// Writes a painted frame as a PPM picture into the folder named by
    /// `NVR_PANEL_SHOTS`, for looking at the panel without a display.
    fn shot(name: &str, panel: &mut Panel, scale: f32) {
        let Some(folder) = std::env::var_os("NVR_PANEL_SHOTS") else { return };
        let (width, height, pixels, _) = painted(panel, scale);
        let mut data = format!("P6\n{width} {height}\n255\n").into_bytes();
        data.extend(over_game(width, height, &pixels).flatten());
        std::fs::write(std::path::Path::new(&folder).join(format!("{name}.ppm")), data).unwrap();
    }

    #[test]
    fn the_panel_paints_its_colours_over_a_dimmed_game() {
        let mut panel = panel();
        let (width, _, pixels, damage) = painted(&mut panel, 1.0);
        assert_eq!(damage, None, "the first frame is new all over");
        let at = |x: f32, y: f32| pixels[y as usize * width + x as usize];
        assert_eq!(at(5.0, 5.0), 0x9903_0303, "the game is dimmed, not hidden");
        let (_, origin) = panel.placement();
        assert_eq!(at(origin.0 + 12.0, origin.1 + 60.0), 0xff05_0505, "the panel is black");
        let (x, y) = middle(&panel, Control::Save);
        assert_eq!(at(x - 55.0, y), 0xffff_2e88, "the save button is pink while recording");
        let (x, y) = middle(&panel, Control::Fps(60));
        assert_eq!(at(x - 14.0, y - 10.0), 0xffff_2e88, "the chosen frame rate is a pink pill");
        let (x, y) = middle(&panel, Control::Fps(30));
        assert_eq!(at(x - 14.0, y - 10.0), 0xff05_0505, "the others are bare text");
        // A second frame only differs where the panel is.
        let damage = painted(&mut panel, 1.0).3.unwrap();
        assert!(damage.x > 400 && damage.width < 1100 && damage.y > 0, "{damage:?}");
        shot("recording", &mut panel, 1.0);
        shot("recording-at-2x", &mut panel, 2.0);
    }

    /// A daemon that records with the default settings and holds 42 s.
    fn recording_with_defaults() -> Daemon {
        let Daemon::Running(mut info) = running(true) else { unreachable!() };
        let more = Info::parse("fps=60\nbitrate_mbps=20\ncodec=h264\naudio_tracks=game,background\nbuffered=42");
        (info.fps, info.bitrate_mbps, info.codec, info.audio_tracks, info.buffered) = (more.fps, more.bitrate_mbps, more.codec, more.audio_tracks, more.buffered);
        Daemon::Running(info)
    }

    /// A daemon that records all the time by its config and holds 42 s,
    /// with the game that runs, or none.
    fn recording_always(game: &str) -> Daemon {
        let Daemon::Running(mut info) = recording_with_defaults() else { unreachable!() };
        (info.record, info.game) = (Some("always".to_string()), game.to_string());
        Daemon::Running(info)
    }

    /// The keys that the prints were taken with. The default ones follow the
    /// desktop that runs the tests.
    fn held_config() -> Config {
        Config { save_key: "ALT+F10".to_string(), record_key: "ALT+F9".to_string(), screenshot_key: "ALT+F8".to_string(), ..Config::default() }
    }

    /// The print of each walk at a scale of 1.0 and of 1.5.
    const PRINTS: [(&str, u64, u64); 13] = [
        ("recording", 0xe0fd_ad7f_3f14_bf1d, 0x923b_e21d_3264_ddb0),
        ("idle", 0x3d7d_d5c7_32f0_0c62, 0xe68f_7f4f_623e_428c),
        ("no daemon", 0x6288_0b30_ebb5_a056, 0xce98_730f_494e_c2b4),
        ("old daemon", 0xf9e4_8460_fc68_8ad3, 0xcc78_b731_6c58_a0fc),
        ("more", 0x6a29_dc4d_0b65_1304, 0xa9b5_4b30_b884_d1f9),
        ("more old daemon", 0x3710_86a5_eb86_c140, 0xeccb_ca36_33ab_4bcb),
        ("staged", 0xbc7e_dbf9_00ff_606c, 0x655e_426a_1b48_eb32),
        ("copies", 0xbad4_48fd_16ea_cc2a, 0x628f_335c_a067_2064),
        ("key waits", 0x53a7_c009_eded_5103, 0x684f_1711_b085_c7e5),
        ("phrase", 0xf3e5_5b9c_2f32_d333, 0xe56d_01a4_1a3d_0cad),
        ("compress", 0x2e6a_37c5_89df_63d9, 0x0632_90fe_65c8_beed),
        ("film", 0xee66_bd39_b836_d14c, 0x4f43_9be8_1b4b_3687),
        ("displays", 0x4ace_f3a6_c278_4393, 0xf596_de37_1a0d_f33c),
    ];

    #[test]
    fn the_english_panel_is_painted_as_before() {
        check_prints(walks(Texts::of(Lang::En), &held_config(), running), &PRINTS);
    }

    /// The print of the two pages with the icon for the languages.
    const ICON_PRINTS: [(&str, u64, u64); 2] = [("recording", 0xc105_b795_bf30_3d5c, 0xddf5_c777_a3ab_1cbf), ("more", 0xa7f7_58ff_6746_1ea5, 0xae40_567b_c5ac_74b8)];

    #[test]
    fn the_icon_is_painted_as_agreed() {
        check_icon_prints(walks(Texts::of(Lang::En), &held_config(), running), &ICON_PRINTS);
    }

    #[test]
    fn nothing_in_the_panel_is_written_in_code() {
        check_words_of_walks(quiet);
    }

    #[test]
    fn nothing_that_the_panel_shows_at_times_is_written_in_code() {
        check_words_beside_walks(panel_in, quiet);
    }

    #[test]
    fn every_language_fits() {
        check_every_language_fits(&held_config(), panel_in, quiet);
    }

    #[test]
    fn the_label_column_follows_the_language() {
        check_the_label_column_follows_the_language(quiet);
    }

    #[test]
    fn a_long_word_widens_the_close_button_to_the_left() {
        check_a_long_word_widens_the_close_button(quiet);
    }

    #[test]
    fn a_long_word_widens_the_save_button() {
        check_a_long_word_widens_the_save_button(quiet);
    }

    #[test]
    fn a_long_value_between_its_buttons_is_set_smaller() {
        check_a_long_value_between_its_buttons_is_set_smaller(panel_in);
    }

    #[test]
    fn english_keeps_the_size_of_every_value_between_its_buttons() {
        check_english_keeps_the_size_of_every_value_between_its_buttons(panel_in);
    }

    #[test]
    fn every_value_keeps_its_distance_from_its_buttons() {
        check_every_value_keeps_its_distance_from_its_buttons(panel_in);
    }

    #[test]
    fn the_button_of_a_key_is_as_wide_in_every_language() {
        check_a_key_is_as_wide_in_every_language(quiet);
    }

    #[test]
    fn a_label_of_a_key_that_is_too_long_is_found() {
        check_a_long_label_of_a_key_is_found(quiet);
    }

    #[test]
    fn a_long_key_is_whole_in_every_language() {
        check_long_keys_are_whole(panel_in, quiet);
    }

    #[test]
    fn every_pair_of_buttons_for_a_window_is_judged() {
        check_every_pair_of_buttons_is_judged(&held_config(), panel_in, quiet);
    }

    #[test]
    fn the_page_with_everything_on_is_judged() {
        check_the_tallest_page_is_judged(&held_config(), panel_in, quiet);
    }

    #[test]
    fn a_warning_is_judged_with_the_widest_length() {
        check_the_widest_length_is_judged(&held_config(), panel_in, quiet);
    }

    #[test]
    fn a_note_is_judged_beside_the_wider_button() {
        check_notes_are_judged_beside_the_wider_button(&held_config(), panel_in, quiet);
    }

    #[test]
    fn a_panel_without_its_lines_is_a_fault() {
        check_missing_lines_are_a_fault(quiet);
    }

    #[test]
    fn a_label_too_long_for_its_column_is_found_and_fits_a_wider_one() {
        check_a_label_that_is_too_long_is_found(quiet);
    }

    #[test]
    fn a_text_that_is_cut_is_found() {
        check_a_text_that_is_cut_is_found(quiet);
    }

    #[test]
    fn a_text_is_found_over_its_lines() {
        check_a_text_is_found_over_its_lines();
    }

    #[test]
    fn dots_after_wide_lines_are_judged() {
        check_dots_after_wide_lines_are_judged();
    }

    #[test]
    fn a_button_that_runs_into_its_neighbour_is_found() {
        check_a_button_that_meets_another_is_found(quiet);
    }

    #[test]
    fn a_panel_that_grows_taller_is_found() {
        check_a_taller_panel_is_found(quiet);
    }

    #[test]
    fn only_the_names_of_the_daemon_may_be_cut() {
        check_only_a_name_may_be_cut(quiet);
    }

    #[test]
    fn a_name_that_no_font_has_still_fits() {
        check_a_name_without_glyphs_fits(quiet);
    }

    #[test]
    fn a_change_of_language_reads_no_font_again() {
        check_a_change_of_language_reads_no_font_again(quiet);
    }

    #[test]
    fn the_list_of_languages_reads_its_fonts_at_once() {
        check_the_list_of_languages_reads_its_fonts_at_once(quiet(true));
    }

    #[test]
    fn nothing_waits_for_the_fonts_before_the_first_picture() {
        check_nothing_waits_for_the_fonts_before_the_first_picture(quiet(true));
    }

    #[test]
    fn a_line_is_drawn_in_the_order_of_the_whole_text() {
        check_a_line_is_drawn_in_the_order_of_the_whole_text(quiet(true));
    }

    #[test]
    fn a_name_that_is_cut_keeps_its_fonts() {
        check_a_name_that_is_cut_keeps_its_fonts(quiet(true));
    }

    #[test]
    fn the_panel_from_the_right_is_the_panel_turned_round() {
        check_the_turned_panel(&held_config(), quiet);
    }

    #[test]
    fn a_click_on_a_turned_control_does_what_it_did() {
        check_a_click_on_a_turned_control(panel_in);
    }

    #[test]
    fn the_slider_runs_from_the_right() {
        check_the_slider_from_the_right(panel_in);
    }

    #[test]
    fn a_movement_that_changes_nothing_builds_nothing() {
        check_a_movement_that_changes_nothing_builds_nothing(panel_in);
    }

    #[test]
    fn the_scene_follows_the_pointer() {
        check_the_scene_follows_the_pointer(panel_in);
    }

    #[test]
    fn the_arrows_go_where_they_point_in_a_panel_from_the_right() {
        check_the_arrows_from_the_right(panel_in);
    }

    #[test]
    fn the_arrows_go_where_they_point_on_a_row_of_colours_that_is_not_turned() {
        check_the_arrows_on_a_row_of_colours(panel_in);
    }

    #[test]
    fn left_and_right_go_on_in_the_list_of_languages_when_the_panel_is_turned() {
        check_left_and_right_in_the_list_of_languages(running(true));
    }

    #[test]
    fn left_and_right_go_the_same_way_in_the_list_of_displays_of_a_turned_panel() {
        check_left_and_right_in_the_list_of_displays(panel_in, quiet);
    }

    #[test]
    fn the_sample_keys_and_the_small_screen_keep_their_inside() {
        check_what_keeps_its_inside(panel_in);
    }

    #[test]
    fn the_name_stays_after_the_horse_in_the_turned_panel() {
        check_the_name_stays_after_the_horse(panel_in);
    }

    #[test]
    fn a_label_ends_where_it_began() {
        check_a_label_ends_where_it_began(quiet);
    }

    #[test]
    fn the_lines_of_a_turned_text_end_together() {
        check_the_lines_of_a_turned_text_end_together(panel_in);
    }

    #[test]
    fn a_latin_game_name_and_a_path_fit_in_the_turned_panel() {
        check_names_and_paths_in_the_turned_panel(panel_in, quiet);
    }

    #[test]
    fn a_long_name_is_cut_with_dots_in_the_turned_panel() {
        check_a_long_name_in_the_turned_panel(panel_in, quiet);
    }

    #[test]
    fn the_list_of_languages_opens_inside_the_turned_panel() {
        check_the_list_of_languages_in_the_turned_panel(panel_in);
    }

    #[test]
    fn the_letters_follow_the_language() {
        check_the_letters_follow_the_language(quiet);
    }

    #[test]
    fn what_only_some_states_show_is_judged_too() {
        check_a_state_beside_the_walks_is_judged(&held_config(), panel_in, quiet);
    }

    #[test]
    fn a_character_without_a_glyph_is_named() {
        check_a_character_without_a_glyph_is_named();
    }

    #[test]
    fn every_character_of_every_language_has_a_glyph() {
        check_every_character_has_a_glyph();
    }

    #[test]
    fn the_pictures_are_named_by_language_and_walk() {
        check_the_pictures_are_named(|texts| walks(texts, &held_config(), running));
    }

    #[test]
    fn the_state_pictures_show_what_the_walks_do_not() {
        check_the_state_pictures(|texts| walks(texts, &held_config(), running), panel_in, quiet);
    }

    /// Writes the pictures of the walks and of the states beside them in every
    /// language, to look at them.
    /// `RENVER_PICTURES_OF` with the code of a language writes that one only.
    #[test]
    #[ignore = "writes pictures"]
    fn pictures() {
        let Some(folder) = std::env::var_os("RENVER_PICTURES") else { return };
        let only = std::env::var_os("RENVER_PICTURES_OF").map(|code| code.to_string_lossy().into_owned());
        write_pictures(std::path::Path::new(&folder), only.as_deref(), |texts| walks(texts, &held_config(), running)).unwrap_or_else(|why| panic!("{why}"));
        write_state_pictures(std::path::Path::new(&folder), only.as_deref(), |texts| walks(texts, &held_config(), running), panel_in, quiet).unwrap_or_else(|why| panic!("{why}"));
    }

    /// The pills and rings drawn right on a control.
    fn fills(panel: &Panel, control: Control) -> Vec<(&'static str, Color)> {
        let rect = panel.scene.hits.iter().find(|(other, _)| *other == control).unwrap().1;
        panel.scene.items.iter().filter_map(|item| match item {
            Item::Pill { rect: there, color } if *there == rect => Some(("pill", *color)),
            Item::Ring { rect: there, color, .. } if *there == rect => Some(("ring", *color)),
            _ => None,
        }).collect()
    }

    #[test]
    fn info_carries_the_running_settings_and_the_buffer() {
        let info = Info::parse("state=recording\nfps=120\nbitrate_mbps=35\ncodec=hevc\naudio_tracks=mic,game\nbuffered=42");
        assert_eq!((info.fps, info.bitrate_mbps, info.codec.as_deref(), info.buffered), (Some(120), Some(35), Some("hevc"), Some(42)));
        assert_eq!(info.audio_tracks, Some(vec![Track::Mic, Track::Game]));
        assert_eq!(Info::parse("audio_tracks=").audio_tracks, Some(Vec::new()));
        // The tracks the daemon knows. A name from a newer daemon is passed by.
        assert_eq!(Info::parse("known_tracks=game,background,mic,discord").known_tracks, Some(Track::ALL.to_vec()));
        assert_eq!(Info::parse("known_tracks=game,surround,mic").known_tracks, Some(vec![Track::Game, Track::Mic]));
        assert_eq!(info.known_tracks, None);
        // An answer without them, or with ones that make no sense, says nothing.
        let old = Info::parse("state=idle\ncodec=vp9\naudio_tracks=desktop\nfps=fast");
        assert_eq!((old.fps, old.codec, old.audio_tracks, old.buffered), (None, None, None, None));
        // The mode of the config, and whether `--always` overrides it.
        let info = Info::parse("record=games\nalways=true");
        assert_eq!((info.record.as_deref(), info.always), (Some("games"), true));
        assert_eq!((old.record, old.always, Info::parse("record=sometimes\nalways=no").record), (None, false, None));
    }

    #[test]
    fn the_mode_goes_out_at_once_when_no_buffer_is_lost() {
        // To "always": while a game is recorded, while idle, with no daemon.
        for daemon in [recording_with_defaults(), running(false), Daemon::NotRunning] {
            let mut panel = panel();
            panel.set_daemon(daemon);
            assert_eq!(click(&mut panel, Control::Record(1)), [Effect::Apply(Scope::Mode)]);
            assert!(!panel.staged && panel.scene.stop(Stop::Apply).is_none());
            // Only the one key goes into the file.
            assert_eq!(panel.to_write(Scope::Mode).merged_into("fps = 30\n", Scope::Mode).unwrap(), "fps = 30\nrecord = \"always\"\n");
            assert_eq!(click(&mut panel, Control::Record(1)), [], "it is chosen already");
        }
        // To "games" while a game runs: the recording goes on.
        let mut panel = panel();
        panel.set_daemon(recording_always("Hollow Knight Silksong"));
        assert_eq!(panel.config.record, "always");
        assert_eq!(click(&mut panel, Control::Record(0)), [Effect::Apply(Scope::Mode)]);
        assert!(!panel.staged && panel.to_write(Scope::Mode).record == "games");
        // To "games" while nothing records.
        let Daemon::Running(mut info) = recording_always("") else { unreachable!() };
        (info.recording, info.buffered) = (false, None);
        panel.set_daemon(Daemon::Running(info));
        assert_eq!(click(&mut panel, Control::Record(0)), [Effect::Apply(Scope::Mode)]);
        assert!(!panel.staged);
    }

    #[test]
    fn leaving_always_while_no_game_runs_is_staged_and_says_what_it_costs() {
        let mut panel = panel();
        panel.set_daemon(recording_always(""));
        assert_eq!(fills(&panel, Control::Record(1)), [("pill", PINK)]);
        assert_eq!(click(&mut panel, Control::Record(0)), [], "nothing is written or sent");
        panel.input(Input::PointerLeave);
        assert!(panel.staged);
        let shown = texts(&panel).join(" ");
        assert!(shown.contains("Applying stops recording until a game starts and clears the 42 s in the buffer. Save a clip first to keep it."), "{shown}");
        assert!(shown.contains("Apply and clear buffer") && shown.contains("Discard changes"), "{shown}");
        assert_eq!(fills(&panel, Control::Record(1)), [("pill", DEEP_PINK)], "what still runs");
        assert_eq!(fills(&panel, Control::Record(0)), [("ring", PINK)], "what is staged");
        // No write that stops nothing carries it.
        assert_eq!((panel.to_write(Scope::Mode).record.as_str(), panel.to_write(Scope::InPlace).record.as_str()), ("always", "always"));
        panel.focus = Some(Stop::Length);
        assert_eq!(panel.input(key(Key::Left)), [Effect::ApplySoon(Scope::InPlace)]);
        assert_eq!(panel.to_write(Scope::InPlace).merged_into("", Scope::InPlace).unwrap(), "duration_secs = 295\n");
        // The daemon still records all the time, and the change still waits.
        panel.set_daemon(recording_always(""));
        assert!(panel.staged && panel.config.record == "games");
        // A restart setting staged with it: the words stay those of the stop.
        click(&mut panel, Control::Fps(144));
        let shown = texts(&panel).join(" ");
        assert!(shown.contains("Applying stops recording until a game starts and clears the 42 s in the buffer."), "{shown}");
        // Applying writes all of it and asks the daemon to take it.
        assert_eq!(click(&mut panel, Control::Apply), [Effect::Restart]);
        let applied = panel.to_write(Scope::All);
        assert_eq!((applied.record.as_str(), applied.fps), ("games", 144));
        assert!(panel.staged, "until the daemon has answered");
        panel.mark_applied(&applied);
        assert!(!panel.staged && panel.config.record == "games" && panel.scene.stop(Stop::Apply).is_none());
    }

    #[test]
    fn a_staged_mode_is_dropped_by_discard_and_by_choosing_what_runs() {
        let mut panel = panel();
        panel.set_daemon(recording_always(""));
        click(&mut panel, Control::Record(0));
        assert_eq!(click(&mut panel, Control::Discard), []);
        assert!(!panel.staged && panel.config.record == "always");
        panel.focus = Some(Stop::Record);
        assert_eq!(panel.input(key(Key::Left)), []);
        assert!(panel.staged && panel.config.record == "games");
        assert_eq!(panel.input(key(Key::Right)), []);
        assert!(!panel.staged && panel.config.record == "always");
    }

    #[test]
    fn a_staged_mode_that_stops_nothing_any_more_says_so() {
        let mut panel = panel();
        panel.set_daemon(recording_always(""));
        click(&mut panel, Control::Record(0));
        // A game started, so the recording would go on.
        panel.set_daemon(recording_always("Hollow Knight Silksong"));
        let shown = texts(&panel).join(" ");
        assert!(panel.staged && shown.contains("This change is not applied yet. Applying it does not clear the buffer."), "{shown}");
        assert!(!shown.contains("Apply and clear buffer"), "{shown}");
        // With a restart setting staged as well, the restart is what costs.
        click(&mut panel, Control::Fps(144));
        let shown = texts(&panel).join(" ");
        assert!(shown.contains("Applying restarts recording and clears the 42 s in the buffer.") && shown.contains("Apply and clear buffer"), "{shown}");
        // The daemon stopped recording: no buffer is at stake.
        let Daemon::Running(mut info) = recording_always("") else { unreachable!() };
        (info.recording, info.buffered) = (false, None);
        panel.set_daemon(Daemon::Running(info));
        let shown = texts(&panel).join(" ");
        assert!(panel.staged && shown.contains("Nothing is recording, so no buffer is lost.") && !shown.contains("Apply and clear buffer"), "{shown}");
    }

    #[test]
    fn the_row_shows_what_the_daemon_runs_with_unless_a_change_waits() {
        let mut panel = panel();
        // The mode changed under the panel.
        panel.set_daemon(recording_always("Hollow Knight Silksong"));
        assert_eq!((panel.config.record.as_str(), panel.staged), ("always", false));
        assert_eq!((fills(&panel, Control::Record(1)), fills(&panel, Control::Record(0))), (vec![("pill", PINK)], vec![]));
        // A change went out at once, and the daemon kept its mode because
        // the game had closed: the row goes back to what runs.
        assert_eq!(click(&mut panel, Control::Record(0)), [Effect::Apply(Scope::Mode)]);
        panel.input(Input::PointerLeave);
        panel.set_daemon(recording_always(""));
        assert_eq!((panel.config.record.as_str(), panel.staged), ("always", false));
        assert_eq!((fills(&panel, Control::Record(1)), fills(&panel, Control::Record(0))), (vec![("pill", PINK)], vec![]));
        // A staged change stays through the daemon's answers, with its
        // warning, and ends once the daemon runs with it.
        click(&mut panel, Control::Record(0));
        panel.set_daemon(recording_always(""));
        assert_eq!((panel.config.record.as_str(), panel.staged), ("games", true));
        assert!(texts(&panel).join(" ").contains("Applying stops recording until a game starts"));
        panel.set_daemon(running(false));
        assert_eq!((panel.config.record.as_str(), panel.staged), ("games", false));
        // Another setting is staged: the row still follows the daemon.
        panel.set_daemon(recording_with_defaults());
        click(&mut panel, Control::Fps(144));
        panel.set_daemon(recording_always("Hollow Knight Silksong"));
        assert_eq!((panel.config.record.as_str(), panel.staged, panel.config.fps), ("always", true, 144));
    }

    #[test]
    fn a_mode_chosen_while_an_apply_is_on_its_way_gives_way_to_what_was_applied() {
        let mut panel = panel();
        panel.set_daemon(recording_always(""));
        click(&mut panel, Control::Record(0));
        assert_eq!(click(&mut panel, Control::Apply), [Effect::Restart]);
        let sent = panel.to_write(Scope::All);
        // Back to "All the time" before the daemon answered.
        assert_eq!(click(&mut panel, Control::Record(1)), []);
        assert!(!panel.staged);
        panel.mark_applied(&sent);
        assert_eq!((panel.config.record.as_str(), panel.staged), ("games", false));
    }

    #[test]
    fn before_the_daemon_answers_a_mode_change_waits_like_the_staged_settings() {
        let mut panel = Panel::new(Config { record: "always".to_string(), ..Config::default() });
        panel.resize(1920.0, 1080.0);
        assert_eq!(click(&mut panel, Control::Record(0)), []);
        let shown = texts(&panel).join(" ");
        assert!(panel.staged && shown.contains("Applying stops recording until a game starts and clears the buffer. Save a clip first to keep it."), "{shown}");
        let mut panel = Panel::new(Config::default());
        panel.resize(1920.0, 1080.0);
        assert_eq!(click(&mut panel, Control::Record(1)), []);
        let shown = texts(&panel).join(" ");
        assert!(panel.staged && shown.contains("This change is not applied yet. Applying it does not clear the buffer."), "{shown}");
        // The daemon answers. The change still waits for the user's word.
        panel.set_daemon(running(false));
        assert!(panel.staged && panel.config.record == "always");
        assert!(texts(&panel).join(" ").contains("Nothing is recording, so no buffer is lost."));
        assert_eq!(click(&mut panel, Control::Apply), [Effect::Restart]);
    }

    #[test]
    fn always_on_the_command_line_shows_the_mode_and_takes_no_change() {
        // A change staged before the daemon answered is dropped.
        let mut panel = Panel::new(Config::default());
        panel.resize(1920.0, 1080.0);
        click(&mut panel, Control::Record(1));
        panel.focus = Some(Stop::Record);
        let Daemon::Running(mut info) = recording_with_defaults() else { unreachable!() };
        info.always = true;
        panel.set_daemon(Daemon::Running(info));
        assert_eq!((panel.config.record.as_str(), panel.staged, panel.focus), ("games", false, Some(Stop::Length)));
        let shown = texts(&panel);
        assert!(shown.iter().any(|text| text == "All the time") && shown.iter().any(|text| text == "Set by --always"), "{shown:?}");
        assert!(!shown.iter().any(|text| text == "During games"), "{shown:?}");
        assert!(panel.scene.stop(Stop::Record).is_none() && panel.scene.hit_of(Control::Record(0)).is_none() && panel.scene.hit_of(Control::Record(1)).is_none());
        // Tab passes the row by, in both directions.
        panel.input(key(Key::BackTab));
        assert_eq!(panel.focus, Some(Stop::Next));
        panel.input(key(Key::BackTab));
        assert_eq!(panel.focus, Some(Stop::Capture));
        panel.input(key(Key::BackTab));
        assert_eq!(panel.focus, Some(Stop::Close));
        panel.input(key(Key::Tab));
        assert_eq!(panel.focus, Some(Stop::Capture));
        // The reason fits beside the mode.
        let Some(Item::Text { face, size, x, text, .. }) = panel.scene.items.iter().find(|item| matches!(item, Item::Text { text, .. } if text == "Set by --always")) else { unreachable!() };
        assert!(x + panel.fonts.width(*face, *size, text) <= WIDTH - PAD);
    }

    #[test]
    fn a_daemon_from_before_the_mode_gets_no_config_that_names_it() {
        let mut panel = Panel::new(Config::default());
        panel.resize(1920.0, 1080.0);
        click(&mut panel, Control::Record(1));
        let Daemon::Running(mut info) = recording_with_defaults() else { unreachable!() };
        info.record = None;
        panel.set_daemon(Daemon::Running(info));
        let shown = texts(&panel);
        assert!(shown.iter().any(|text| text == "Restart the daemon to change this"), "{shown:?}");
        assert!(!shown.iter().any(|text| text == "During games" || text == "All the time"), "{shown:?}");
        assert!(panel.scene.stop(Stop::Record).is_none() && panel.scene.hit_of(Control::Record(1)).is_none());
        assert_eq!((panel.staged, panel.to_write(Scope::All).merged_into("", Scope::All).unwrap().as_str()), (false, ""));
    }

    /// A recording daemon from before the Discord track: it lists no tracks.
    fn recording_without_the_discord_track() -> Daemon {
        let Daemon::Running(mut info) = recording_with_defaults() else { unreachable!() };
        info.known_tracks = None;
        Daemon::Running(info)
    }

    #[test]
    fn the_discord_chip_is_staged_like_the_other_tracks() {
        let mut panel = panel();
        panel.set_daemon(recording_with_defaults());
        assert_eq!(fills(&panel, Control::Track(Track::Discord)), [("ring", LINE)], "off until the user turns it on");
        shot("discord-off", &mut panel, 1.0);
        assert_eq!(click(&mut panel, Control::Track(Track::Discord)), [], "nothing is written while a buffer is at stake");
        assert!(panel.staged);
        assert_eq!(panel.config.audio_tracks, [Track::Game, Track::Background, Track::Discord]);
        assert_eq!(fills(&panel, Control::Track(Track::Discord)), [("ring", PINK)]);
        let shown = texts(&panel).join(" ");
        assert!(shown.contains("Applying restarts recording and clears the 42 s in the") && shown.contains("Apply and clear buffer") && shown.contains("Discard changes"), "{shown}");
        // A write of another setting meanwhile leaves the track out.
        assert_eq!(panel.to_write(Scope::InPlace).audio_tracks, [Track::Game, Track::Background]);
        panel.input(Input::PointerLeave);
        shot("discord-staged", &mut panel, 1.0);
        assert_eq!(click(&mut panel, Control::Apply), [Effect::Restart]);
        assert_eq!(panel.to_write(Scope::All).merged_into("", Scope::All).unwrap(), "audio_tracks = [\"game\", \"background\", \"discord\"]\n");
        // The microphone goes in front of it, as in `Track::ALL`.
        click(&mut panel, Control::Track(Track::Mic));
        assert_eq!(panel.config.audio_tracks, [Track::Game, Track::Background, Track::Mic, Track::Discord]);
        click(&mut panel, Control::Discard);
        assert_eq!((panel.staged, panel.config.audio_tracks.as_slice()), (false, [Track::Game, Track::Background].as_slice()));
    }

    #[test]
    fn four_tracks_fit_in_one_row_at_every_size() {
        let mut panel = panel();
        let Daemon::Running(mut info) = recording_with_defaults() else { unreachable!() };
        info.audio_tracks = Some(Track::ALL.to_vec());
        panel.config.audio_tracks = Track::ALL.to_vec();
        panel.set_daemon(Daemon::Running(info));
        let chips = Track::ALL.map(|track| panel.scene.hit_of(Control::Track(track)).unwrap());
        assert!(chips[0].x == PAD + panel.texts.labels() && chips[3].right() <= WIDTH - PAD, "{chips:?}");
        for pair in chips.windows(2) {
            assert!(pair[0].y == pair[1].y && pair[0].right() + 8.0 <= pair[1].x + 0.01, "{pair:?}");
        }
        for (name, width, height) in [("discord-on", 1920.0, 1080.0), ("discord-on-small-screen", 800.0, 480.0)] {
            panel.resize(width, height);
            shot(name, &mut panel, 1.0);
            let (fit, origin) = panel.placement();
            assert!(origin.0 >= MARGIN && origin.1 + panel.scene.height * fit <= height - MARGIN + 1.0);
        }
    }

    #[test]
    fn a_daemon_from_before_the_discord_track_gets_no_config_that_names_it() {
        // The track is in the config file, and the daemon has not answered:
        // the chip waits for a daemon that says it knows the track.
        let mut panel = Panel::new(Config { audio_tracks: vec![Track::Game, Track::Discord], ..Config::default() });
        panel.resize(1920.0, 1080.0);
        let shown = texts(&panel);
        assert!(panel.scene.hit_of(Control::Track(Track::Discord)).is_none() && !shown.iter().any(|text| text == DISCORD_HINT), "{shown:?}");
        click(&mut panel, Control::Track(Track::Mic));
        let height = panel.scene.height;
        panel.set_daemon(recording_without_the_discord_track());
        assert_eq!(panel.config.audio_tracks, [Track::Game, Track::Mic]);
        let shown = texts(&panel);
        assert!(shown.iter().any(|text| text == DISCORD_HINT) && !shown.iter().any(|text| text == "Discord"), "{shown:?}");
        assert!(panel.scene.stop(Stop::Track(Track::Discord)).is_none() && panel.scene.hit_of(Control::Track(Track::Discord)).is_none());
        assert!(PAD + panel.texts.labels() + panel.fonts.width(Face::Regular, 13.0, DISCORD_HINT) <= WIDTH - PAD);
        // The other tracks are still the panel's to change, and applying
        // them takes the track out of the file.
        assert!(panel.staged && panel.scene.height > height);
        assert_eq!(click(&mut panel, Control::Apply), [Effect::Restart]);
        assert_eq!(panel.to_write(Scope::All).merged_into("audio_tracks = [\"game\", \"discord\"]\n", Scope::All).unwrap(), "audio_tracks = [\"game\", \"mic\"]\n");
        // The keyboard passes the missing chip by, in both directions.
        panel.focus = Some(Stop::Track(Track::Mic));
        panel.input(key(Key::Right));
        assert_eq!(panel.focus, Some(Stop::Track(Track::Mic)));
        panel.input(key(Key::Tab));
        assert_eq!(panel.focus, Some(Stop::Key(Action::Save)));
        panel.input(key(Key::BackTab));
        assert_eq!(panel.focus, Some(Stop::Track(Track::Mic)));
        // A daemon that lists its tracks without this one gets the same.
        let Daemon::Running(mut info) = recording_with_defaults() else { unreachable!() };
        info.known_tracks = Some(OLD_TRACKS.to_vec());
        panel.set_daemon(Daemon::Running(info));
        assert!(panel.scene.hit_of(Control::Track(Track::Discord)).is_none() && texts(&panel).iter().any(|text| text == DISCORD_HINT));
        // After its restart the daemon knows the track, and the chip is there.
        panel.set_daemon(recording_with_defaults());
        assert!(panel.scene.hit_of(Control::Track(Track::Discord)).is_some() && !texts(&panel).iter().any(|text| text == DISCORD_HINT));
        // The daemon goes back to an old one while the chip has the focus.
        panel.focus = Some(Stop::Track(Track::Discord));
        panel.set_daemon(recording_without_the_discord_track());
        assert_eq!(panel.focus, Some(Stop::Key(Action::Save)));
        // While no daemon runs, the next one to start is this program.
        panel.set_daemon(Daemon::NotRunning);
        panel.discard();
        assert_eq!(click(&mut panel, Control::Track(Track::Discord)), [Effect::Apply(Scope::All)]);
        assert_eq!(panel.to_write(Scope::All).audio_tracks, [Track::Game, Track::Background, Track::Discord]);
        let mut panel = self::panel();
        panel.set_daemon(recording_without_the_discord_track());
        for (name, width, height) in [("discord-old-daemon", 1920.0, 1080.0), ("discord-old-daemon-small-screen", 800.0, 480.0)] {
            panel.resize(width, height);
            shot(name, &mut panel, 1.0);
        }
    }

    #[test]
    fn settings_that_restart_recording_are_staged_while_a_buffer_is_at_stake() {
        let mut panel = panel();
        panel.set_daemon(recording_with_defaults());
        let height = panel.scene.height;
        for control in [Control::Fps(144), Control::Codec(1), Control::Bitrate(1), Control::Track(Track::Mic)] {
            assert_eq!(click(&mut panel, control), [], "{control:?} must not write or reload anything");
        }
        let (x, y) = middle(&panel, Control::Bitrate(1));
        assert_eq!(panel.input(Input::Scroll { x, y, steps: 1 }), []);
        panel.focus = Some(Stop::Fps);
        assert_eq!(panel.input(key(Key::Right)), []);
        assert!(panel.staged);
        // The controls show the staged choice.
        assert_eq!((panel.config.fps, panel.config.codec.as_str(), panel.config.bitrate_mbps), (240, "hevc", 30));
        assert_eq!(panel.config.audio_tracks, [Track::Game, Track::Background, Track::Mic]);
        // The warning names what is lost, and the two buttons are there to
        // press and to reach with Tab.
        let shown = texts(&panel).join(" ");
        assert!(shown.contains("Applying restarts recording and clears the 42 s in the"), "{shown}");
        assert!(shown.contains("Apply and clear buffer") && shown.contains("Discard changes") && shown.contains("now 20"), "{shown}");
        assert!(panel.scene.height > height);
        for (control, stop) in [(Control::Apply, Stop::Apply), (Control::Discard, Stop::Discard)] {
            let (x, y) = middle(&panel, control);
            let (x, y) = panel.to_panel(x, y);
            assert_eq!(panel.scene.hit(x, y), Some(control));
            assert!(panel.scene.stop(stop).is_some());
        }
        // The amount follows the buffer as it grows.
        let Daemon::Running(mut info) = recording_with_defaults() else { unreachable!() };
        info.buffered = Some(95);
        panel.set_daemon(Daemon::Running(info));
        assert!(texts(&panel).join(" ").contains("clears the 1 min 35 s in the"));
        assert!(panel.staged);
        // "Save clip" still works, so the buffer can be kept first.
        assert_eq!(click(&mut panel, Control::Save), [Effect::SaveClip]);
        assert!(panel.staged);
    }

    #[test]
    fn a_choice_is_marked_as_running_staged_or_on_its_way_out() {
        assert_eq!([Mark::of(true, true), Mark::of(true, false), Mark::of(false, true), Mark::of(false, false)], [Mark::On, Mark::Staged, Mark::Leaving, Mark::Off]);
        let mut panel = panel();
        panel.set_daemon(recording_with_defaults());
        assert_eq!(fills(&panel, Control::Fps(60)), [("pill", PINK)]);
        click(&mut panel, Control::Fps(144));
        panel.input(Input::PointerLeave);
        assert_eq!(fills(&panel, Control::Fps(60)), [("pill", DEEP_PINK)], "what still runs");
        assert_eq!(fills(&panel, Control::Fps(144)), [("ring", PINK)], "what is staged");
        click(&mut panel, Control::Track(Track::Game));
        click(&mut panel, Control::Track(Track::Mic));
        panel.input(Input::PointerLeave);
        assert_eq!(fills(&panel, Control::Track(Track::Game)), [("pill", DEEP_PINK)]);
        assert_eq!(fills(&panel, Control::Track(Track::Mic)), [("ring", PINK)]);
        assert_eq!(fills(&panel, Control::Track(Track::Background)), [("pill", PINK)]);
    }

    #[test]
    fn discarding_returns_the_controls_to_what_runs() {
        let mut panel = panel();
        panel.set_daemon(recording_with_defaults());
        click(&mut panel, Control::Fps(144));
        click(&mut panel, Control::Track(Track::Mic));
        // The buffer length is not staged and survives the discard.
        panel.config.duration_secs = 30;
        assert_eq!(click(&mut panel, Control::Discard), []);
        assert!(!panel.staged);
        assert_eq!(panel.config, Config { duration_secs: 30, ..Config::default() });
        assert!(panel.scene.stop(Stop::Apply).is_none() && panel.scene.hit_of(Control::Discard).is_none());
        // With the keyboard, and the focus does not stay on a button that is gone.
        click(&mut panel, Control::Codec(2));
        panel.focus = Some(Stop::Discard);
        assert_eq!(panel.input(key(Key::Enter)), []);
        assert_eq!((panel.config.codec.as_str(), panel.staged, panel.focus), ("h264", false, Some(Stop::Save)));
        // Setting a staged control back by hand is the same as discarding.
        click(&mut panel, Control::Fps(30));
        assert!(panel.staged);
        click(&mut panel, Control::Fps(60));
        assert!(!panel.staged);
    }

    #[test]
    fn applying_asks_for_the_restart_and_keeps_the_stage_until_it_is_done() {
        let mut panel = panel();
        panel.set_daemon(recording_with_defaults());
        click(&mut panel, Control::Fps(144));
        assert_eq!(click(&mut panel, Control::Apply), [Effect::Restart]);
        assert_eq!(panel.to_write(Scope::All).fps, 144);
        // Still staged: the daemon has not answered. A failed reload leaves it so.
        assert!(panel.staged);
        panel.set_note("the daemon answered: no", true);
        panel.set_daemon(recording_with_defaults());
        assert!(panel.staged && panel.config.fps == 144);
        // Done: nothing is staged, and the pill is plain again.
        let applied = panel.to_write(Scope::All);
        panel.mark_applied(&applied);
        assert!(!panel.staged && panel.config.fps == 144 && panel.scene.stop(Stop::Apply).is_none());
        // The same with the keyboard.
        click(&mut panel, Control::Codec(1));
        panel.focus = Some(Stop::Apply);
        assert_eq!(panel.input(key(Key::Space)), [Effect::Restart]);
        // The daemon reporting the new settings also ends the stage.
        let Daemon::Running(mut info) = recording_with_defaults() else { unreachable!() };
        (info.fps, info.codec) = (Some(144), Some("hevc".to_string()));
        panel.set_daemon(Daemon::Running(info));
        assert!(!panel.staged);
        assert_eq!(panel.focus, Some(Stop::Save));
    }

    #[test]
    fn an_in_place_change_while_settings_are_staged_writes_only_itself() {
        let mut panel = panel();
        panel.set_daemon(recording_with_defaults());
        click(&mut panel, Control::Fps(144));
        click(&mut panel, Control::Bitrate(1));
        click(&mut panel, Control::Track(Track::Mic));
        panel.focus = Some(Stop::Length);
        assert_eq!(panel.input(key(Key::Left)), [Effect::ApplySoon(Scope::InPlace)]);
        click(&mut panel, Control::Key(Action::Save));
        assert_eq!(panel.input(chord(Key::Other, Mods { ctrl: true, ..ALT }, "F9")), [Effect::Apply(Scope::InPlace)]);
        // What goes to the file holds the new length and key and the running
        // frame rate, bitrate and tracks. The stage is untouched.
        let written = panel.to_write(Scope::InPlace);
        assert_eq!(written, Config { duration_secs: 295, save_key: "CTRL+ALT+F9".to_string(), ..Config::default() });
        assert!(panel.staged);
        assert_eq!((panel.config.fps, panel.config.bitrate_mbps, panel.config.audio_tracks.len()), (144, 25, 3));
        // Written into a file, the keys of the staged settings do not appear.
        let text = written.merged_into("", Scope::InPlace).unwrap();
        assert_eq!(text, "duration_secs = 295\nsave_key = \"CTRL+ALT+F9\"\n");
    }

    #[test]
    fn closing_with_staged_settings_applies_nothing() {
        for close in [Input::Key(KeyPress { key: Key::Escape, mods: Mods::default(), name: "Escape".to_string() }), Input::Press { x: 20.0, y: 20.0 }] {
            let mut panel = panel();
            panel.set_daemon(recording_with_defaults());
            click(&mut panel, Control::Fps(144));
            assert_eq!(panel.input(close), [Effect::Close]);
        }
        let mut panel = panel();
        panel.set_daemon(recording_with_defaults());
        click(&mut panel, Control::Codec(2));
        assert_eq!(click(&mut panel, Control::Close), [Effect::Close]);
        // All that closing can still write is what changes in place.
        assert_eq!(panel.to_write(Scope::InPlace), Config::default());
    }

    #[test]
    fn without_a_buffer_nothing_is_staged_and_a_late_recording_holds_the_change() {
        for daemon in [Daemon::NotRunning, running(false)] {
            let mut panel = panel();
            panel.set_daemon(daemon);
            assert_eq!(click(&mut panel, Control::Fps(144)), [Effect::Apply(Scope::All)]);
            assert!(!panel.staged && !panel.hold());
            // A recording started before the change went out: it is held.
            panel.set_daemon(recording_with_defaults());
            assert!(panel.hold() && panel.staged);
            assert_eq!(panel.to_write(Scope::InPlace).fps, 60);
        }
        // Before the daemon has answered at all, the change waits.
        let mut panel = Panel::new(Config::default());
        panel.resize(1920.0, 1080.0);
        assert_eq!(click(&mut panel, Control::Fps(144)), []);
        assert!(panel.staged);
        // Staged while recording, then the game closed: still not applied
        // by itself, and the words say that nothing is lost now.
        panel.set_daemon(running(false));
        assert!(panel.staged);
        let shown = texts(&panel).join(" ");
        assert!(shown.contains("not applied yet") && !shown.contains("Apply and clear buffer"), "{shown}");
        assert_eq!(click(&mut panel, Control::Apply), [Effect::Restart]);
    }

    #[test]
    fn the_staged_state_paints() {
        let mut panel = panel();
        panel.set_daemon(recording_with_defaults());
        click(&mut panel, Control::Fps(144));
        click(&mut panel, Control::Bitrate(1));
        click(&mut panel, Control::Codec(1));
        click(&mut panel, Control::Track(Track::Game));
        click(&mut panel, Control::Track(Track::Mic));
        panel.input(Input::PointerLeave);
        shot("staged-settings", &mut panel, 1.0);
        panel.resize(800.0, 480.0);
        shot("staged-settings-small-screen", &mut panel, 1.0);
        let (fit, origin) = panel.placement();
        assert!(origin.1 + panel.scene.height * fit <= 480.0 - MARGIN + 1.0);

        // A mode that waits, with its own warning.
        let mut panel = self::panel();
        panel.set_daemon(recording_always(""));
        click(&mut panel, Control::Record(0));
        panel.input(Input::PointerLeave);
        shot("staged-mode", &mut panel, 1.0);
        panel.resize(800.0, 480.0);
        shot("staged-mode-small-screen", &mut panel, 1.0);
        let (fit, origin) = panel.placement();
        assert!(origin.1 + panel.scene.height * fit <= 480.0 - MARGIN + 1.0);
    }

    #[test]
    fn the_other_states_paint_too() {
        let mut panel = panel();
        panel.set_daemon(Daemon::NotRunning);
        shot("daemon-not-running", &mut panel, 1.0);

        let mut info = Info::parse("state=idle\ngame=\nstatus=not recording, no game is running\nrecord=games\nknown_tracks=game,background,mic,discord");
        info.keys[..3].clone_from_slice(&[
            "save key ALT+F10: not registered, bind ALT+F10 to this command in your desktop's shortcut settings: nvr save".to_string(),
            "overlay key ALT+Z: not registered, bind ALT+Z to this command in your desktop's shortcut settings: nvr overlay".to_string(),
            String::new(),
        ]);
        panel.set_daemon(Daemon::Running(info));
        panel.config = Config { duration_secs: 45, fps: 75, bitrate_mbps: 1, codec: "av1".to_string(), audio_tracks: vec![Track::Mic], ..Config::default() };
        panel.applied = panel.config.clone();
        panel.rebuild();
        shot("idle-on-another-desktop", &mut panel, 1.0);

        let mut panel = self::panel();
        let Daemon::Running(mut info) = recording_with_defaults() else { unreachable!() };
        info.always = true;
        panel.set_daemon(Daemon::Running(info));
        shot("record-set-by-always", &mut panel, 1.0);

        let mut panel = self::panel();
        click(&mut panel, Control::Key(Action::Overlay));
        panel.input(chord(Key::Other, ALT, "F10"));
        shot("waiting-for-keys", &mut panel, 1.0);

        let mut panel = self::panel();
        panel.config.save_key = String::new();
        panel.set_note("saved /home/someone/Videos/clips/Hollow Knight Silksong/Replay_2026-12-22_18-04-59.mp4", false);
        for _ in 0..3 {
            panel.input(key(Key::Tab));
        }
        let (x, y) = middle(&panel, Control::Track(Track::Mic));
        panel.input(Input::PointerMove { x, y });
        shot("keyboard-focus-and-hover", &mut panel, 1.0);

        panel.resize(800.0, 480.0);
        shot("small-screen", &mut panel, 1.0);
        let (width, height, pixels, _) = painted(&mut panel, 1.0);
        assert_eq!((width, height), (800, 480));
        assert!(pixels.contains(&0xffff_2e88));
    }
}
