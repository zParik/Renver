//! The languages of the settings panel and their texts. Each language has a
//! file in `lang/` that is built into the program. Only the panel is
//! translated.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// The languages, in the order of the list in the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    En,
    Es,
    De,
    Fr,
    PtBr,
    It,
    Pl,
    Tr,
    Ru,
    ZhHans,
    Ja,
    Ko,
    Ar,
}

/// The number of languages, with or without a file.
const LANGUAGES: usize = Lang::Ar as usize + 1;

/// The file of a language, for those that have one.
fn source(lang: Lang) -> Option<&'static str> {
    match lang {
        Lang::En => Some(include_str!("../lang/en.toml")),
        Lang::Es => Some(include_str!("../lang/es.toml")),
        Lang::De => Some(include_str!("../lang/de.toml")),
        Lang::Fr => Some(include_str!("../lang/fr.toml")),
        Lang::PtBr => Some(include_str!("../lang/pt-BR.toml")),
        Lang::It => Some(include_str!("../lang/it.toml")),
        Lang::Pl => Some(include_str!("../lang/pl.toml")),
        Lang::Tr => Some(include_str!("../lang/tr.toml")),
        Lang::Ru => Some(include_str!("../lang/ru.toml")),
        Lang::ZhHans => Some(include_str!("../lang/zh-Hans.toml")),
        Lang::Ja => Some(include_str!("../lang/ja.toml")),
        Lang::Ko => Some(include_str!("../lang/ko.toml")),
        Lang::Ar => Some(include_str!("../lang/ar.toml")),
    }
}

impl Lang {
    /// The languages that have a file.
    pub const ALL: &'static [Lang] = &[Lang::En, Lang::Es, Lang::De, Lang::Fr, Lang::PtBr, Lang::It, Lang::Pl, Lang::Tr, Lang::Ru, Lang::ZhHans, Lang::Ja, Lang::Ko, Lang::Ar];

    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Es => "es",
            Lang::De => "de",
            Lang::Fr => "fr",
            Lang::PtBr => "pt-BR",
            Lang::It => "it",
            Lang::Pl => "pl",
            Lang::Tr => "tr",
            Lang::Ru => "ru",
            Lang::ZhHans => "zh-Hans",
            Lang::Ja => "ja",
            Lang::Ko => "ko",
            Lang::Ar => "ar",
        }
    }

    /// The language with exactly this code, when it has a file.
    pub fn from_code(code: &str) -> Option<Lang> {
        Lang::ALL.iter().copied().find(|lang| lang.code() == code)
    }

    /// The language of a locale such as `de_DE.UTF-8` or `zh-Hans-CN`, when it
    /// has a file.
    pub fn from_locale(locale: &str) -> Option<Lang> {
        language_of(locale).filter(|lang| Lang::ALL.contains(lang))
    }

    /// Whether the language is written from right to left.
    pub fn rtl(self) -> bool {
        self == Lang::Ar
    }

    /// What the language calls itself.
    pub fn own_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Es => "Español",
            Lang::De => "Deutsch",
            Lang::Fr => "Français",
            Lang::PtBr => "Português (Brasil)",
            Lang::It => "Italiano",
            Lang::Pl => "Polski",
            Lang::Tr => "Türkçe",
            Lang::Ru => "Русский",
            Lang::ZhHans => "简体中文",
            Lang::Ja => "日本語",
            Lang::Ko => "한국어",
            Lang::Ar => "العربية",
        }
    }
}

/// Whether `character` is of a script that is written from the right.
pub(crate) fn runs_from_the_right(character: char) -> bool {
    matches!(character, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}')
}

/// The language that a locale names, with or without a file.
fn language_of(locale: &str) -> Option<Lang> {
    // The character set and the variant after it say nothing about the words.
    let locale = locale.split(['.', '@']).next().unwrap_or_default();
    let mut parts = locale.split(['_', '-']);
    let language = parts.next().unwrap_or_default().to_ascii_lowercase();
    Some(match language.as_str() {
        "en" => Lang::En,
        "es" => Lang::Es,
        "de" => Lang::De,
        "fr" => Lang::Fr,
        "pt" => Lang::PtBr,
        "it" => Lang::It,
        "pl" => Lang::Pl,
        "tr" => Lang::Tr,
        "ru" => Lang::Ru,
        // Traditional characters are not the ones of the Chinese file.
        "zh" if parts.any(|part| ["HANT", "TW", "HK", "MO"].contains(&part.to_ascii_uppercase().as_str())) => return None,
        "zh" => Lang::ZhHans,
        "ja" => Lang::Ja,
        "ko" => Lang::Ko,
        "ar" => Lang::Ar,
        _ => return None,
    })
}

/// The plural forms of CLDR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Zero,
    One,
    Two,
    Few,
    Many,
    Other,
}

impl Form {
    /// The form with this name in a file.
    fn named(name: &str) -> Option<Form> {
        Some(match name {
            "zero" => Form::Zero,
            "one" => Form::One,
            "two" => Form::Two,
            "few" => Form::Few,
            "many" => Form::Many,
            "other" => Form::Other,
            _ => return None,
        })
    }
}

/// The form that a whole number takes, by the CLDR rule of the language.
/// Spanish, French, Italian and Portuguese also have "many" for millions, which
/// is left out: the panel never counts that far.
pub fn form(lang: Lang, n: u64) -> Form {
    let (ten, hundred) = (n % 10, n % 100);
    // 2, 3, 4, 22, 23, 24 and so on, but not 12, 13, 14.
    let few = (2..=4).contains(&ten) && !(12..=14).contains(&hundred);
    match lang {
        Lang::En | Lang::Es | Lang::De | Lang::It | Lang::Tr if n == 1 => Form::One,
        Lang::Fr | Lang::PtBr if n <= 1 => Form::One,
        Lang::En | Lang::Es | Lang::De | Lang::It | Lang::Tr | Lang::Fr | Lang::PtBr => Form::Other,
        Lang::Pl if n == 1 => Form::One,
        Lang::Ru if ten == 1 && hundred != 11 => Form::One,
        Lang::Pl | Lang::Ru if few => Form::Few,
        Lang::Pl | Lang::Ru => Form::Many,
        Lang::ZhHans | Lang::Ja | Lang::Ko => Form::Other,
        Lang::Ar => match (n, hundred) {
            (0, _) => Form::Zero,
            (1, _) => Form::One,
            (2, _) => Form::Two,
            (_, 3..=10) => Form::Few,
            (_, 11..=99) => Form::Many,
            _ => Form::Other,
        },
    }
}

/// Whether the program knows this value of `language`: "system", or the code of
/// a language with a file.
pub fn known(language: &str) -> bool {
    language == "system" || Lang::from_code(language).is_some()
}

/// The line for the log when the config names a language that is not known.
pub fn unknown_note(language: &str) -> Option<String> {
    (!known(language)).then(|| format!("the language \"{language}\" is not known, so the panel is in English"))
}

/// The language to show: "system" gives `system`, the code of a language with a
/// file gives that language, and anything else English.
pub fn chosen(language: &str, system: Lang) -> Lang {
    if !known(language) {
        return Lang::En;
    }
    // "system" is the known value that is no code.
    Lang::from_code(language).unwrap_or(system)
}

/// The locale for messages: the first of these that is set and not empty.
fn locale_from_env(get: impl Fn(&str) -> Option<String>) -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(|name| get(name).filter(|value| !value.is_empty()))
}

/// The language of the system, as its variables say. English when they name
/// none that has a file.
pub fn system_from_env(get: impl Fn(&str) -> Option<String>) -> Lang {
    locale_from_env(get).and_then(|locale| Lang::from_locale(&locale)).unwrap_or(Lang::En)
}

/// Makes `Text`, with one value for each entry of the files.
macro_rules! texts {
    ($($text:ident => $name:literal),* $(,)?) => {
        /// An entry of the files.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Text {
            $($text),*
        }

        impl Text {
            /// Every entry, in the order of the values.
            pub const ALL: &'static [Text] = &[$(Text::$text),*];

            /// The name of the entry in the files.
            pub fn name(self) -> &'static str {
                match self {
                    $(Text::$text => $name),*
                }
            }
        }
    };
}

texts! {
    ThemeStandard => "theme_standard",
    ThemeCustom => "theme_custom",
    SaveClipKey => "save_clip_key",
    ShortClip => "short_clip",
    PanelKey => "panel_key",
    MediumClip => "medium_clip",
    RecordKey => "record_key",
    Screenshot => "screenshot",
    RecordsWindow => "records_window",
    RecordsBlackUntilWindow => "records_black_until_window",
    RecordsScreen => "records_screen",
    ScreenAsNoWindow => "screen_as_no_window",
    ScreenAsUnsupported => "screen_as_unsupported",
    LengthSecs => "length_secs",
    LengthMinutes => "length_minutes",
    LengthMinutesSecs => "length_minutes_secs",
    MemoryMb => "memory_mb",
    MemoryGb => "memory_gb",
    AllTheTime => "all_the_time",
    DuringGames => "during_games",
    TrackGame => "track_game",
    TrackBackground => "track_background",
    TrackMic => "track_mic",
    SetByAlways => "set_by_always",
    RestartDaemonToChange => "restart_daemon_to_change",
    RestartDaemonToUse => "restart_daemon_to_use",
    KeyReaderMissing => "key_reader_missing",
    FfmpegMissing => "ffmpeg_missing",
    StartDaemonToUse => "start_daemon_to_use",
    HyprlandOnly => "hyprland_only",
    NoWindowToCapture => "no_window_to_capture",
    WarnStopsLength => "warn_stops_length",
    WarnStops => "warn_stops",
    WarnRestartsLength => "warn_restarts_length",
    WarnRestarts => "warn_restarts",
    WarnModeWaits => "warn_mode_waits",
    WarnIdle => "warn_idle",
    Idle => "idle",
    DaemonNotRunning => "daemon_not_running",
    HowToStartDaemon => "how_to_start_daemon",
    Recording => "recording",
    RecordsPickedWindow => "records_picked_window",
    RecordsBlackUntilPicture => "records_black_until_picture",
    Close => "close",
    ReportABug => "report_a_bug",
    Back => "back",
    MoreOptions => "more_options",
    SystemLanguage => "system_language",
    CopiesLeft => "copies_left",
    CopiesWait => "copies_wait",
    CancelCompressing => "cancel_compressing",
    ApplyAndClearBuffer => "apply_and_clear_buffer",
    Apply => "apply",
    DiscardChanges => "discard_changes",
    SaveClip => "save_clip",
    StopRecording => "stop_recording",
    StartRecording => "start_recording",
    EscCancelsKey => "esc_cancels_key",
    EscDropsChanges => "esc_drops_changes",
    EscCloses => "esc_closes",
    Record => "record",
    Display => "display",
    ChooseADisplay => "choose_a_display",
    BuiltInScreen => "built_in_screen",
    ThisWindow => "this_window",
    UnnamedWindow => "unnamed_window",
    StopCapturing => "stop_capturing",
    CaptureUntilItCloses => "capture_until_it_closes",
    StopDetecting => "stop_detecting",
    DetectNextTime => "detect_next_time",
    BufferLength => "buffer_length",
    FrameRate => "frame_rate",
    BitrateLabel => "bitrate_label",
    Bitrate => "bitrate",
    BitrateNow => "bitrate_now",
    Codec => "codec",
    AudioTracks => "audio_tracks",
    RestartDaemonForDiscord => "restart_daemon_for_discord",
    InputOverlay => "input_overlay",
    Off => "off",
    On => "on",
    DragToMove => "drag_to_move",
    OverlayTheme => "overlay_theme",
    AutoCompress => "auto_compress",
    SizeWarning => "size_warning",
    CopiesAfterGame => "copies_after_game",
    FitInto => "fit_into",
    Megabytes => "megabytes",
    EncodeOn => "encode_on",
    GpuOrCpu => "gpu_or_cpu",
    Original => "original",
    Keep => "keep",
    Discard => "discard",
    PressKeys => "press_keys",
    NoKey => "no_key",
    ShortAndMedium => "short_and_medium",
    AfterAClip => "after_a_clip",
    StartFresh => "start_fresh",
    KeepBuffer => "keep_buffer",
    NextClipStartsAfterThis => "next_clip_starts_after_this",
    ClipsCanOverlap => "clips_can_overlap",
    HeldKey => "held_key",
    ItsLetter => "its_letter",
    OtherKeys => "other_keys",
    TheirLetters => "their_letters",
    Mouse => "mouse",
    RecordPhrase => "record_phrase",
    RecordAPhraseToUse => "record_a_phrase_to_use",
    RecordAgain => "record_again",
    PhraseKeptShort => "phrase_kept_short",
    PhraseKept => "phrase_kept",
    Cancel => "cancel",
    TakeReady => "take_ready",
    TakeRefused => "take_refused",
    RefusedShort => "refused_short",
    RefusedQuiet => "refused_quiet",
    RefusedLength => "refused_length",
    RefusedUnlike => "refused_unlike",
    RefusedUnlikeAgain => "refused_unlike_again",
    RefusedFew => "refused_few",
    RefusedUneven => "refused_uneven",
    RefusedTwice => "refused_twice",
    TakeSpeak => "take_speak",
    PhraseRecorded => "phrase_recorded",
    Notifications => "notifications",
    KeepOut => "keep_out",
    LetIn => "let_in",
    NotificationsKeptOut => "notifications_kept_out",
    NotificationsLetIn => "notifications_let_in",
    ClipByVoice => "clip_by_voice",
    SayYourPhrase => "say_your_phrase",
    Experimental => "experimental",
    Phrase => "phrase",
    Strictness => "strictness",
    Strict => "strict",
    Normal => "normal",
    Loose => "loose",
    StrictOrLoose => "strict_or_loose",
    GoesInto => "goes_into",
    ThePicture => "the_picture",
    AFileOfItsOwn => "a_file_of_its_own",
    ColorTurnsOnCustom => "color_turns_on_custom",
    WindowColors => "window_colors",
    ColorsNormal => "colors_normal",
    SystemTheme => "system_theme",
    NoSystemColors => "no_system_colors",
    KeyCannotBeUsed => "key_cannot_be_used",
    KeyNeedsAModifier => "key_needs_a_modifier",
    KeyIsSave => "key_is_save",
    KeyIsOverlay => "key_is_overlay",
    KeyIsRecord => "key_is_record",
    KeyIsShort => "key_is_short",
    KeyIsMedium => "key_is_medium",
    KeyIsScreenshot => "key_is_screenshot",
    StatusRecordingFull => "status_recording_full",
    StatusRecording => "status_recording",
    StatusIdle => "status_idle",
    StatusStarting => "status_starting",
    StatusBegins => "status_begins",
    StatusCannot => "status_cannot",
    KeyTaken => "key_taken",
    KeyRefused => "key_refused",
    KeySway => "key_sway",
    KeyManual => "key_manual",
    KeyUsed => "key_used",
    SaidSaving => "said_saving",
    SaidSaved => "said_saved",
    SaidSavedStill => "said_saved_still",
    SaidApplied => "said_applied",
    SaidAppliedExceptRestart => "said_applied_except_restart",
    SaidAppliedRestarted => "said_applied_restarted",
    SaidAppliedStopped => "said_applied_stopped",
    SaidAppliedExceptRestartOrStop => "said_applied_except_restart_or_stop",
    SaidAppliedExceptStop => "said_applied_except_stop",
    SaidCapturing => "said_capturing",
    SaidReleased => "said_released",
    SaidRemembered => "said_remembered",
    SaidForgotten => "said_forgotten",
    SaidNoWindow => "said_no_window",
    SaidCopiesNone => "said_copies_none",
    SaidCopiesCancelled => "said_copies_cancelled",
    SaidFilmTo => "said_film_to",
    SaidFilmStopped => "said_film_stopped",
    SaidFilmStarted => "said_film_started",
    SaidSmallCopy => "said_small_copy",
    SaidSmallCopyKept => "said_small_copy_kept",
    SaidSmallCopyDeleted => "said_small_copy_deleted",
    CopySaveAs => "copy_save_as",
    CopyOneTrack => "copy_one_track",
    CopySeparate => "copy_separate",
    CopySize => "copy_size",
    CopyOriginalSize => "copy_original_size",
    CopySilent => "copy_silent",
    CopyTrack => "copy_track",
    CopyNoSound => "copy_no_sound",
    CopyFirstOnly => "copy_first_only",
    CopyPlaysAll => "copy_plays_all",
    CopySave => "copy_save",
}

/// Width of the column of labels, for a file that does not set it.
const LABELS: f32 = 148.0;
/// The least and the most that a file may set. The controls need the rest.
const LABELS_RANGE: [f32; 2] = [96.0, 200.0];

/// A language file as it is written.
#[derive(Deserialize)]
struct File {
    decimal: String,
    labels: Option<f32>,
    text: BTreeMap<String, Written>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Written {
    Plain(String),
    Counted(BTreeMap<String, String>),
}

/// Reads a file, and refuses one that is not put together as it should be.
fn parse(source: &str) -> Result<File, String> {
    let file: File = toml::from_str(source).map_err(|error| error.to_string())?;
    let [least, most] = LABELS_RANGE;
    if let Some(labels) = file.labels.filter(|labels| !(least..=most).contains(labels)) {
        return Err(format!("labels is not between {least} and {most}: {labels}"));
    }
    for (name, entry) in &file.text {
        let Written::Counted(forms) = entry else { continue };
        if let Some(form) = forms.keys().find(|form| Form::named(form).is_none()) {
            return Err(format!("{name} has a form that does not exist: {form}"));
        }
        if !forms.contains_key("other") {
            return Err(format!("{name} has no form `other`"));
        }
    }
    Ok(file)
}

/// `text` with U+200F in front, if it is in a language that runs from the right
/// and has a character that does. The mark makes the whole text run from there,
/// also one that begins with a word such as GPU. The panel never draws it.
fn from_its_side(lang: Lang, text: String) -> String {
    if lang.rtl() && text.contains(runs_from_the_right) && !text.starts_with('\u{200f}') { format!("\u{200f}{text}") } else { text }
}

/// The texts live as long as the program: each file is read only once.
fn kept(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

#[derive(Clone)]
enum Entry {
    Plain(&'static str),
    /// In the order of `Form`, with `Other` among them.
    Counted(Vec<(Form, &'static str)>),
}

impl Entry {
    fn read(lang: Lang, written: Written) -> Entry {
        let kept = |text: String| kept(from_its_side(lang, text));
        match written {
            Written::Plain(text) => Entry::Plain(kept(text)),
            Written::Counted(forms) => {
                let mut forms: Vec<(Form, &'static str)> = forms.into_iter().filter_map(|(name, text)| Some((Form::named(&name)?, kept(text)))).collect();
                forms.sort_by_key(|&(form, _)| form as usize);
                Entry::Counted(forms)
            }
        }
    }

    /// The text for this form, or the one for `Other` when it is missing.
    fn form(&self, wanted: Form) -> &'static str {
        match self {
            Entry::Plain(text) => text,
            Entry::Counted(forms) => {
                let find = |wanted| forms.iter().find(|&&(form, _)| form == wanted);
                find(wanted).or_else(|| find(Form::Other)).map_or("", |&(_, text)| text)
            }
        }
    }
}

/// The texts of one language.
pub struct Texts {
    lang: Lang,
    decimal: &'static str,
    labels: f32,
    /// In the order of `Text::ALL`.
    entries: Vec<Entry>,
}

impl Texts {
    /// The texts of a language, read when they are first asked for. An entry
    /// that its file lacks is the English one, and so is every entry of a
    /// language that has no file.
    pub fn of(lang: Lang) -> &'static Texts {
        static READ: [OnceLock<Texts>; LANGUAGES] = [const { OnceLock::new() }; LANGUAGES];
        READ[lang as usize].get_or_init(|| {
            if lang == Lang::En {
                // It is built in and tested, so it can only be broken in a
                // build that nobody tested.
                return Texts::read(lang, source(lang), None).unwrap_or_else(|error| panic!("the English texts are broken: {error}"));
            }
            let english = Texts::of(Lang::En);
            // A broken translation must not keep the panel from opening.
            Texts::read(lang, source(lang), Some(english)).unwrap_or_else(|error| {
                crate::log!("the texts for \"{}\" cannot be read, so the panel is in English: {error}", lang.code());
                english.in_place_of(lang)
            })
        })
    }

    /// These texts, for a language that has none of its own.
    fn in_place_of(&self, lang: Lang) -> Texts {
        Texts { lang, decimal: self.decimal, labels: self.labels, entries: self.entries.clone() }
    }

    /// Reads the file of a language. What it lacks is taken from `english`,
    /// which only English itself does without.
    fn read(lang: Lang, source: Option<&str>, english: Option<&Texts>) -> Result<Texts, String> {
        let Some(source) = source else {
            return english.map(|english| english.in_place_of(lang)).ok_or_else(|| "there is no file".to_string());
        };
        let mut file = parse(source)?;
        let entries = Text::ALL
            .iter()
            .map(|&text| match file.text.remove(text.name()) {
                Some(written) => Ok(Entry::read(lang, written)),
                None => english.map(|english| english.entries[text as usize].clone()).ok_or_else(|| format!("{} is missing", text.name())),
            })
            .collect::<Result<_, _>>()?;
        Ok(Texts { lang, decimal: kept(file.decimal), labels: file.labels.unwrap_or(LABELS), entries })
    }

    pub fn lang(&self) -> Lang {
        self.lang
    }

    /// The text of an entry; of one that counts, the form `other`.
    pub fn get(&self, text: Text) -> &'static str {
        self.entries[text as usize].form(Form::Other)
    }

    /// The text with each `{name}` replaced by its value.
    pub fn fill(&self, text: Text, values: &[(&str, &str)]) -> String {
        self.with_values(self.get(text), values)
    }

    /// A text that is a name, with `place` in brackets after it to tell two of the
    /// same name apart.
    pub fn placed(&self, text: Text, place: &str) -> String {
        self.with_values(&format!("{} ({{place}})", self.get(text)), &[("place", place)])
    }

    /// `text` with its values. In a language that runs from the right each is
    /// put between U+2068 and U+2069, so that a path, a key or the name of a
    /// game has an order of its own. The panel never draws these marks.
    fn with_values(&self, text: &str, values: &[(&str, &str)]) -> String {
        if !self.lang.rtl() {
            return filled(text, values);
        }
        let apart: Vec<String> = values.iter().map(|(_, value)| format!("\u{2068}{value}\u{2069}")).collect();
        filled(text, &values.iter().zip(&apart).map(|((name, _), value)| (*name, value.as_str())).collect::<Vec<_>>())
    }

    /// Every form of an entry; one for an entry that does not count.
    pub fn forms(&self, text: Text) -> Vec<&'static str> {
        match &self.entries[text as usize] {
            Entry::Plain(text) => vec![text],
            Entry::Counted(forms) => forms.iter().map(|&(_, text)| text).collect(),
        }
    }

    /// The sentence for `n` things, with `{n}` and the other values filled in.
    pub fn count(&self, text: Text, n: u64, values: &[(&str, &str)]) -> String {
        let number = n.to_string();
        let mut all = vec![("n", number.as_str())];
        all.extend_from_slice(values);
        self.with_values(self.entries[text as usize].form(form(self.lang, n)), &all)
    }

    /// A number with so many places, with the decimal sign of the language.
    pub fn number(&self, value: f32, places: usize) -> String {
        format!("{value:.places$}").replace('.', self.decimal)
    }

    /// The width of the column of labels to the left of the controls, in units
    /// of the panel.
    pub fn labels(&self) -> f32 {
        self.labels
    }

    /// The texts of a file that only a test knows. What it lacks is English.
    #[cfg(test)]
    pub fn made_up(lang: Lang, source: &str) -> &'static Texts {
        let texts = Texts::read(lang, Some(source), Some(Texts::of(Lang::En)));
        Box::leak(Box::new(texts.unwrap_or_else(|error| panic!("{error}: {source}"))))
    }

    /// English with every letter turned into x, so that a text which does not
    /// come from here shows. The widths stay close to the English ones.
    #[cfg(test)]
    pub fn pseudo() -> &'static Texts {
        static PSEUDO: OnceLock<Texts> = OnceLock::new();
        PSEUDO.get_or_init(|| {
            let english = Texts::of(Lang::En);
            let turned = |text: &str| kept(pseudo_of(text));
            let entries = english
                .entries
                .iter()
                .map(|entry| match entry {
                    Entry::Plain(text) => Entry::Plain(turned(text)),
                    Entry::Counted(forms) => Entry::Counted(forms.iter().map(|&(form, text)| (form, turned(text))).collect()),
                })
                .collect();
            Texts { lang: Lang::En, decimal: english.decimal, labels: english.labels, entries }
        })
    }

    /// The same words, said to be of a language that runs from the right.
    #[cfg(test)]
    pub fn pseudo_rtl() -> &'static Texts {
        static PSEUDO: OnceLock<Texts> = OnceLock::new();
        PSEUDO.get_or_init(|| Texts::pseudo().in_place_of(Lang::Ar))
    }
}

/// `text` with each `{name}` that has a value replaced by it. A value is put in
/// as it is, whatever braces it holds.
fn filled(text: &str, values: &[(&str, &str)]) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        result.push_str(&rest[..open]);
        rest = &rest[open..];
        let found = values.iter().find(|(name, _)| rest[1..].strip_prefix(name).is_some_and(|after| after.starts_with('}')));
        match found {
            Some((name, value)) => {
                result.push_str(value);
                rest = &rest[name.len() + 2..];
            }
            None => {
                result.push('{');
                rest = &rest[1..];
            }
        }
    }
    result.push_str(rest);
    result
}

/// `text` with x for each letter and X for each capital, outside of `{...}`.
#[cfg(test)]
fn pseudo_of(text: &str) -> String {
    let mut inside = false;
    text.chars()
        .map(|letter| {
            inside = (inside || letter == '{') && letter != '}';
            match letter {
                _ if inside || !letter.is_alphabetic() => letter,
                _ if letter.is_uppercase() => 'X',
                _ => 'x',
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Every language, with or without a file.
    const EVERY: [Lang; 13] = [Lang::En, Lang::Es, Lang::De, Lang::Fr, Lang::PtBr, Lang::It, Lang::Pl, Lang::Tr, Lang::Ru, Lang::ZhHans, Lang::Ja, Lang::Ko, Lang::Ar];

    fn file(lang: Lang) -> File {
        parse(source(lang).unwrap_or_else(|| panic!("{lang:?} has no file"))).unwrap_or_else(|error| panic!("{lang:?}: {error}"))
    }

    fn written(entry: &Written) -> Vec<&str> {
        match entry {
            Written::Plain(text) => vec![text],
            Written::Counted(forms) => forms.values().map(String::as_str).collect(),
        }
    }

    /// The `{...}` of a text.
    fn places(text: &str) -> BTreeSet<&str> {
        text.split('{').skip(1).filter_map(|rest| rest.split_once('}')).map(|(name, _)| name).collect()
    }

    #[test]
    fn locales_name_their_language() {
        for (locale, lang) in [("de_DE.UTF-8", Some(Lang::De)), ("de-CH", Some(Lang::De)), ("pt_PT.UTF-8", Some(Lang::PtBr)), ("zh_CN.UTF-8", Some(Lang::ZhHans)),
            ("zh-Hans-CN", Some(Lang::ZhHans)), ("zh_TW.UTF-8", None), ("zh_HK", None), ("zh-Hant", None), ("AR_eg", Some(Lang::Ar)), ("ja_JP.eucJP", Some(Lang::Ja)),
            ("de_DE.UTF-8@euro", Some(Lang::De)), ("sr_RS@latin", None), ("nb_NO", None), ("C", None), ("POSIX", None), ("", None), ("en_US.UTF-8", Some(Lang::En))] {
            // What the locale means, also for a language that has no file yet.
            assert_eq!(language_of(locale), lang, "{locale}");
            assert_eq!(Lang::from_locale(locale), lang.filter(|lang| Lang::ALL.contains(lang)), "{locale}");
        }
    }

    #[test]
    fn numbers_take_the_form_of_their_language() {
        use Form::*;
        for (lang, n, expected) in [(Lang::En, 1, One), (Lang::En, 0, Other), (Lang::Fr, 0, One), (Lang::Fr, 2, Other), (Lang::PtBr, 1, One), (Lang::ZhHans, 1, Other),
            (Lang::Ru, 1, One), (Lang::Ru, 21, One), (Lang::Ru, 11, Many), (Lang::Ru, 2, Few), (Lang::Ru, 22, Few), (Lang::Ru, 12, Many), (Lang::Ru, 5, Many), (Lang::Ru, 0, Many),
            (Lang::Pl, 1, One), (Lang::Pl, 21, Many), (Lang::Pl, 22, Few), (Lang::Pl, 12, Many),
            (Lang::Es, 1, One), (Lang::Es, 2, Other), (Lang::De, 1, One), (Lang::De, 2, Other), (Lang::It, 1, One), (Lang::It, 2, Other), (Lang::Tr, 1, One), (Lang::Tr, 2, Other),
            (Lang::Fr, 1, One), (Lang::PtBr, 0, One), (Lang::PtBr, 2, Other), (Lang::Ja, 1, Other), (Lang::Ko, 1, Other), (Lang::Ru, 111, Many),
            (Lang::Ar, 0, Zero), (Lang::Ar, 1, One), (Lang::Ar, 2, Two), (Lang::Ar, 3, Few), (Lang::Ar, 10, Few), (Lang::Ar, 11, Many), (Lang::Ar, 99, Many), (Lang::Ar, 100, Other), (Lang::Ar, 103, Few)] {
            assert_eq!(form(lang, n), expected, "{lang:?} {n}");
        }
    }

    #[test]
    fn codes_name_only_languages_that_have_a_file() {
        for lang in EVERY {
            assert_eq!(Lang::from_code(lang.code()), Some(lang).filter(|lang| Lang::ALL.contains(lang)), "{lang:?}");
            assert_eq!(source(lang).is_some(), Lang::ALL.contains(&lang), "{lang:?}");
            assert_eq!(lang.rtl(), lang == Lang::Ar, "{lang:?}");
        }
        assert_eq!(Lang::from_code("EN"), None);
        assert_eq!(Lang::from_code("en_US"), None);
    }

    #[test]
    fn the_english_file_has_exactly_the_entries_that_code_names() {
        let named: BTreeSet<&str> = Text::ALL.iter().map(|text| text.name()).collect();
        let written: BTreeSet<String> = file(Lang::En).text.into_keys().collect();
        assert_eq!(written.iter().map(String::as_str).collect::<BTreeSet<_>>(), named);
    }

    /// What is wrong with the file of a language, measured against the English
    /// one.
    fn faults(lang: Lang, source: &str) -> Vec<String> {
        let mut theirs = match parse(source) {
            Ok(file) => file,
            Err(error) => return vec![error],
        };
        let mut faults = Vec::new();
        if theirs.decimal.chars().count() != 1 {
            faults.push(format!("decimal is not one character: `{}`", theirs.decimal));
        }
        for (name, english) in file(Lang::En).text {
            match theirs.text.remove(&name) {
                Some(entry) => faults.extend(entry_faults(lang, &english, &entry).into_iter().map(|fault| format!("{name}{fault}"))),
                None => faults.push(format!("{name} is missing")),
            }
        }
        faults.extend(theirs.text.keys().map(|name| format!("{name} is unknown")));
        faults
    }

    /// What is wrong with one entry, each fault as it goes on after the name.
    fn entry_faults(lang: Lang, english: &Written, theirs: &Written) -> Vec<String> {
        let counts = matches!(english, Written::Counted(_));
        let expected: BTreeSet<&str> = written(english).into_iter().flat_map(places).collect();
        // The numbers that the panel may count to, by the form that each takes.
        let numbers = |wanted: Form| (0..=200).filter(|&n| form(lang, n) == wanted).count();
        let used: Vec<Form> = [Form::Zero, Form::One, Form::Two, Form::Few, Form::Many, Form::Other]
            .into_iter()
            .filter(|&wanted| wanted == Form::Other || numbers(wanted) > 0)
            .collect();
        let mut faults = Vec::new();
        if !counts && let Written::Counted(_) = theirs {
            // The panel would only ever show `other`.
            faults.push(": forms for an entry that does not count".to_string());
        }
        let forms: Vec<(Option<Form>, &str)> = match theirs {
            Written::Plain(text) => {
                // Only a language with one form for every number can do so.
                if counts && used != [Form::Other] {
                    faults.push(": one plain text for a count".to_string());
                }
                vec![(None, text.as_str())]
            }
            Written::Counted(forms) => forms.iter().map(|(name, text)| (Form::named(name), text.as_str())).collect(),
        };
        let named = |form: Form| format!("{form:?}").to_lowercase();
        if counts && let Written::Counted(_) = theirs {
            let has = |wanted| forms.iter().any(|&(form, _)| form == Some(wanted));
            faults.extend(used.iter().filter(|&&form| !has(form)).map(|&form| format!(": no form `{}`", named(form))));
            faults.extend(forms.iter().filter_map(|&(form, _)| form).filter(|form| !used.contains(form)).map(|form| format!(": the form `{}` is never used", named(form))));
        }
        for (form, text) in forms {
            if text.trim().is_empty() {
                faults.push(form.map_or(": empty".to_string(), |form| format!(": `{}` is empty", named(form))));
                continue;
            }
            let found = places(text);
            // "One clip" needs no digit, where the form stands for one number.
            let may_lack_n = counts && form.is_some_and(|form| numbers(form) == 1);
            let mut wanted = expected.clone();
            if may_lack_n && !found.contains("n") {
                wanted.remove("n");
            }
            if found != wanted {
                let of = form.map_or("the places".to_string(), |form| format!("the places of `{}`", named(form)));
                faults.push(format!(": {of} are not the English ones: {text}"));
            }
            let rest = found.iter().fold(text.to_string(), |rest, name| rest.replace(&format!("{{{name}}}"), ""));
            if rest.contains(['{', '}']) {
                faults.push(format!(": a brace is left over: {text}"));
            }
        }
        faults
    }

    /// The faults of an entry that is written as `line`, leaving out that a
    /// file with one line lacks all the others.
    fn faults_of(lang: Lang, line: &str) -> Vec<String> {
        faults(lang, &format!("decimal = \".\"\n[text]\n{line}\n")).into_iter().filter(|fault| !fault.ends_with(" is missing")).collect()
    }

    #[test]
    fn every_language_file_is_without_fault() {
        let english = file(Lang::En).text;
        for &lang in Lang::ALL {
            assert_eq!(faults(lang, source(lang).unwrap()), [""; 0], "{lang:?}");
            // And the panel makes a whole sentence of every count.
            let texts = Texts::of(lang);
            for &text in Text::ALL {
                let Written::Counted(forms) = &english[text.name()] else { continue };
                let values: Vec<(&str, &str)> = forms.values().flat_map(|form| places(form)).map(|name| (name, "x")).collect();
                for n in 0..=200 {
                    let sentence = texts.count(text, n, &values);
                    assert!(!sentence.is_empty() && !sentence.contains('{'), "{lang:?} {} {n}: {sentence}", text.name());
                }
            }
        }
    }

    #[test]
    fn a_count_has_the_forms_of_its_language_and_no_others() {
        let russian = r#"copies_left = { one = "{n} a", few = "{n} b", many = "{n} c", other = "{n} d" }"#;
        assert_eq!(faults_of(Lang::Ru, russian), [""; 0]);
        let without_few = r#"copies_left = { one = "{n} a", many = "{n} c", other = "{n} d" }"#;
        assert_eq!(faults_of(Lang::Ru, without_few), ["copies_left: no form `few`"]);
        let english = r#"copies_left = { one = "{n} a", few = "{n} b", other = "{n} c" }"#;
        assert_eq!(faults_of(Lang::En, english), ["copies_left: the form `few` is never used"]);
        let plain = r#"copies_left = "{n} a""#;
        assert_eq!(faults_of(Lang::De, plain), ["copies_left: one plain text for a count"]);
        for lang in [Lang::ZhHans, Lang::Ja, Lang::Ko] {
            assert_eq!(faults_of(lang, plain), [""; 0], "{lang:?}");
        }
    }

    #[test]
    fn only_a_form_for_one_number_may_leave_the_number_out() {
        // "one" and "two" stand for 1 and 2 alone, and "zero" for 0.
        let arabic = r#"copies_left = { zero = "a", one = "b", two = "c", few = "{n} d", many = "{n} e", other = "{n} f" }"#;
        assert_eq!(faults_of(Lang::Ar, arabic), [""; 0]);
        // In Russian "one" stands for 21 and 31 as well.
        let russian = r#"copies_left = { one = "a", few = "{n} b", many = "{n} c", other = "{n} d" }"#;
        assert_eq!(faults_of(Lang::Ru, russian), ["copies_left: the places of `one` are not the English ones: a"]);
        // "few" stands for many numbers, and "other" in Russian for none.
        let arabic = r#"copies_left = { zero = "a", one = "b", two = "c", few = "d", many = "{n} e", other = "{n} f" }"#;
        assert_eq!(faults_of(Lang::Ar, arabic), ["copies_left: the places of `few` are not the English ones: d"]);
        let russian = r#"copies_left = { one = "{n} a", few = "{n} b", many = "{n} c", other = "d" }"#;
        assert_eq!(faults_of(Lang::Ru, russian), ["copies_left: the places of `other` are not the English ones: d"]);
    }

    #[test]
    fn a_text_has_the_places_of_english() {
        let more = r#"copies_left = { one = "{n} a {x}", other = "{n} b" }"#;
        assert_eq!(faults_of(Lang::De, more), ["copies_left: the places of `one` are not the English ones: {n} a {x}"]);
        let less = r#"memory_gb = "a GB""#;
        assert_eq!(faults_of(Lang::De, less), ["memory_gb: the places are not the English ones: a GB"]);
        assert_eq!(faults_of(Lang::De, r#"close = "a {n}""#), ["close: the places are not the English ones: a {n}"]);
    }

    #[test]
    fn a_text_is_not_empty_and_has_no_brace_left_over() {
        assert_eq!(faults_of(Lang::De, r#"close = """#), ["close: empty"]);
        assert_eq!(faults_of(Lang::De, r#"close = "  ""#), ["close: empty"]);
        let form = r#"copies_left = { one = "", other = "{n} b" }"#;
        assert_eq!(faults_of(Lang::De, form), ["copies_left: `one` is empty"]);
        for text in ["a {", "a }", "a {b"] {
            assert_eq!(faults_of(Lang::De, &format!("close = \"{text}\"")), [format!("close: a brace is left over: {text}")]);
        }
        assert_eq!(faults_of(Lang::De, r#"memory_gb = "{{n}} GB""#), ["memory_gb: a brace is left over: {{n}} GB"]);
    }

    #[test]
    fn a_file_has_the_entries_of_english_and_a_decimal_sign() {
        let english = source(Lang::En).unwrap();
        let without = english.replace("close = \"Close\"\n", "");
        assert_eq!(faults(Lang::En, &without), ["close is missing"]);
        let unknown = format!("{english}clothes = \"Close\"\n");
        assert_eq!(faults(Lang::En, &unknown), ["clothes is unknown"]);
        for sign in ["", ".,"] {
            let changed = english.replace("decimal = \".\"", &format!("decimal = \"{sign}\""));
            assert_eq!(faults(Lang::En, &changed), [format!("decimal is not one character: `{sign}`")]);
        }
        // One character of two bytes, as Arabic writes it.
        assert_eq!(faults(Lang::En, &english.replace("decimal = \".\"", "decimal = \"\u{66b}\"")), [""; 0]);
        // A file that cannot be read has that one fault.
        assert_eq!(faults(Lang::De, "[text").len(), 1);
    }

    #[test]
    fn a_file_may_set_the_width_of_the_labels() {
        let with = |labels: &str| format!("decimal = \".\"\n{labels}\n[text]\n");
        for (labels, width) in [("", 148.0), ("labels = 120", 120.0), ("labels = 96", 96.0), ("labels = 200", 200.0), ("labels = 131.5", 131.5)] {
            assert_eq!(Texts::made_up(Lang::De, &with(labels)).labels(), width, "{labels}");
        }
        assert_eq!(Texts::of(Lang::En).labels(), 148.0);
        // A language without a file has the English texts, and their width.
        assert_eq!(Texts::of(Lang::En).in_place_of(Lang::De).labels(), 148.0);

        let english = source(Lang::En).unwrap();
        let faults_with = |labels: &str| faults(Lang::En, &english.replace("\n[text]\n", &format!("\n{labels}\n[text]\n")));
        for labels in ["", "labels = 96", "labels = 160", "labels = 200"] {
            assert_eq!(faults_with(labels), [""; 0], "{labels}");
        }
        for width in ["95.9", "0", "-120", "201", "nan", "inf"] {
            let found = faults_with(&format!("labels = {width}"));
            assert!(found.len() == 1 && found[0].starts_with("labels is not between 96 and 200: "), "{width}: {found:?}");
        }
        for labels in ["labels = \"160\"", "labels = true"] {
            assert_eq!(faults_with(labels).len(), 1, "{labels}");
        }
    }

    #[test]
    fn an_entry_that_does_not_count_has_no_forms() {
        let forms = r#"close = { one = "a", other = "b" }"#;
        assert_eq!(faults_of(Lang::De, forms), ["close: forms for an entry that does not count"]);
        assert_eq!(faults_of(Lang::De, r#"close = { other = "b" }"#), ["close: forms for an entry that does not count"]);
    }

    #[test]
    fn the_english_texts_are_the_ones_of_the_panel() {
        let english = Texts::of(Lang::En);
        assert_eq!(english.lang(), Lang::En);
        assert_eq!(english.get(Text::Close), "Close");
        assert_eq!(english.count(Text::CopiesLeft, 1, &[]), "1 clip left");
        assert_eq!(english.count(Text::CopiesLeft, 3, &[]), "3 clips left");
        assert_eq!(english.fill(Text::MemoryGb, &[("n", &english.number(1.5, 1))]), "about 1.5 GB of memory");
        assert_eq!(english.forms(Text::Close), ["Close"]);
        assert_eq!(english.forms(Text::CopiesLeft), ["{n} clip left", "{n} clips left"]);
        assert!(std::ptr::eq(english, Texts::of(Lang::En)));
    }

    #[test]
    fn fill_puts_values_in_their_places() {
        assert_eq!(filled("{a} and {b}, {a}", &[("a", "1"), ("b", "2")]), "1 and 2, 1");
        // A place without a value stays, and a value without a place is ignored.
        assert_eq!(filled("{name} is here", &[("other", "x")]), "{name} is here");
        // A value is never read for places: the name of a game may hold braces.
        assert_eq!(filled("{a} {b}", &[("a", "{b}"), ("b", "2")]), "{b} 2");
        assert_eq!(filled("a { b {c} {", &[("c", "3")]), "a { b 3 {");
        assert_eq!(Texts::of(Lang::En).fill(Text::MemoryGb, &[("m", "2")]), "about {n} GB of memory");
        // The number of a count is the one that was counted.
        assert_eq!(Texts::of(Lang::En).count(Text::CopiesLeft, 2, &[("n", "7")]), "2 clips left");
    }

    #[test]
    fn fill_sets_values_apart_in_a_language_from_the_right() {
        let source = "decimal = \".\"\n[text]\nmemory_gb = \"حوالي {n} غ\"\ncopies_left = { other = \"بقي {n}\" }\nclose = \"{n}\"\n";
        let arabic = Texts::made_up(Lang::Ar, source);
        assert_eq!(arabic.fill(Text::MemoryGb, &[("n", "1.5")]), "\u{200f}حوالي \u{2068}1.5\u{2069} غ");
        assert_eq!(arabic.count(Text::CopiesLeft, 3, &[]), "\u{200f}بقي \u{2068}3\u{2069}");
        assert_eq!(arabic.get(Text::MemoryGb), "\u{200f}حوالي {n} غ");
        // A value may hold a text that was filled already.
        assert_eq!(arabic.fill(Text::Close, &[("n", &arabic.fill(Text::Close, &[("n", "a")]))]), "\u{2068}\u{2068}a\u{2069}\u{2069}");
        // Also while the language has no file and shows the English texts.
        assert_eq!(Texts::of(Lang::En).in_place_of(Lang::Ar).fill(Text::MemoryGb, &[("n", "2")]), "about \u{2068}2\u{2069} GB of memory");
    }

    #[test]
    fn a_text_from_the_right_begins_with_the_mark_that_says_so() {
        let source = "decimal = \".\"\n[text]\nclose = \"Renver يحفظ\"\nback = \"\u{200f}GPU سريع\"\ncodec = \"H.264\"\ndisplay = \"GPU\"\ncopies_left = { one = \"مقطع\", few = \"{n} مقاطع\", other = \"{n} MB\" }\n";
        let arabic = Texts::made_up(Lang::Ar, source);
        assert_eq!(arabic.get(Text::Close), "\u{200f}Renver يحفظ");
        assert_eq!(arabic.get(Text::Back), "\u{200f}GPU سريع", "never twice");
        assert_eq!([arabic.get(Text::Codec), arabic.get(Text::Display)], ["H.264", "GPU"], "nothing in it runs from the right");
        assert_eq!(arabic.forms(Text::CopiesLeft), ["\u{200f}مقطع", "\u{200f}{n} مقاطع", "{n} MB"]);
        assert_eq!(arabic.count(Text::CopiesLeft, 1, &[]), "\u{200f}مقطع");
        assert_eq!(arabic.count(Text::CopiesLeft, 4, &[]), "\u{200f}\u{2068}4\u{2069} مقاطع");
        // What the file lacks is English.
        assert_eq!(arabic.get(Text::Cancel), Texts::of(Lang::En).get(Text::Cancel));

        let german = Texts::made_up(Lang::De, source);
        assert_eq!(german.get(Text::Close), "Renver يحفظ");
        assert_eq!(german.forms(Text::CopiesLeft), ["مقطع", "{n} مقاطع", "{n} MB"]);
    }

    /// The texts with a character from the right that would not run from there,
    /// as they are written and with their values.
    fn run_from_the_left(texts: &Texts) -> Vec<String> {
        let forms = Text::ALL.iter().flat_map(|&text| texts.forms(text)).filter(|text| text.contains(runs_from_the_right));
        let shown = forms.flat_map(|text| {
            let values: Vec<(&str, &str)> = places(text).into_iter().map(|name| (name, "ALT+F10")).collect();
            [text.to_string(), texts.with_values(text, &values)]
        });
        shown.filter(|text| unicode_bidi::get_base_direction_full(text.as_str()) != unicode_bidi::Direction::Rtl).collect()
    }

    #[test]
    fn every_text_of_a_language_from_the_right_runs_from_there() {
        for &lang in Lang::ALL.iter().filter(|lang| lang.rtl()) {
            assert_eq!(run_from_the_left(Texts::of(lang)), [""; 0], "{lang:?}");
        }
        // It would find one without the mark, also while no language is from
        // the right.
        let source = "decimal = \".\"\n[text]\nclose = \"Renver يحفظ {n}\"\nback = \"{n} يحفظ\"\n";
        assert_eq!(run_from_the_left(Texts::made_up(Lang::Ar, source)), [""; 0]);
        let mut bare = Texts::read(Lang::Ar, Some(source), Some(Texts::of(Lang::En))).unwrap();
        bare.entries[Text::Close as usize] = Entry::Plain("Renver يحفظ {n}");
        assert_eq!(run_from_the_left(&bare), ["Renver يحفظ {n}", "Renver يحفظ \u{2068}ALT+F10\u{2069}"]);
    }

    #[test]
    fn fill_leaves_values_bare_in_a_language_from_the_left() {
        for lang in EVERY.into_iter().filter(|lang| !lang.rtl()) {
            let texts = Texts::of(lang);
            let filled = [texts.fill(Text::MemoryGb, &[("n", "2")]), texts.count(Text::CopiesLeft, 3, &[])];
            assert!(filled.iter().all(|text| !text.contains(['\u{2068}', '\u{2069}'])), "{lang:?}: {filled:?}");
            assert!(filled[0].contains('2') && filled[1].contains('3'), "{lang:?}: {filled:?}");
        }
    }

    #[test]
    fn what_a_language_lacks_is_english() {
        let source = "decimal = \",\"\n[text]\nclose = \"Zu\"\n";
        let german = Texts::read(Lang::De, Some(source), Some(Texts::of(Lang::En))).unwrap();
        assert_eq!(german.lang(), Lang::De);
        assert_eq!(german.get(Text::Close), "Zu");
        assert_eq!(german.count(Text::CopiesLeft, 1, &[]), "1 clip left");
        assert_eq!(german.get(Text::MemoryGb), "about {n} GB of memory");
        assert_eq!(german.number(2.5, 1), "2,5");
        assert_eq!(german.number(2.0, 0), "2");

        for lang in EVERY.into_iter().filter(|lang| !Lang::ALL.contains(lang)) {
            let texts = Texts::of(lang);
            assert_eq!(texts.lang(), lang);
            for &text in Text::ALL {
                assert_eq!(texts.forms(text), Texts::of(Lang::En).forms(text), "{lang:?}");
            }
            assert_eq!(texts.number(2.5, 1), "2.5");
        }
    }

    #[test]
    fn a_form_that_is_missing_is_the_other_one() {
        let source = "decimal = \".\"\n[text]\ncopies_left = { other = \"{n} left\" }\n";
        let texts = Texts::read(Lang::Ru, Some(source), Some(Texts::of(Lang::En))).unwrap();
        assert_eq!(texts.count(Text::CopiesLeft, 1, &[]), "1 left");
        assert_eq!(texts.get(Text::CopiesLeft), "{n} left");
    }

    #[test]
    fn a_broken_file_is_refused() {
        for source in [
            "[text",
            "[text]\n",
            "decimal = \".\"\n[text]\nclose = 1\n",
            "decimal = \".\"\n[text]\ncopies_left = { one = \"a\" }\n",
            "decimal = \".\"\n[text]\ncopies_left = { onne = \"a\", other = \"b\" }\n",
        ] {
            assert!(parse(source).is_err(), "{source}");
        }
        // English has nothing to fall back on.
        assert!(Texts::read(Lang::En, Some("decimal = \".\"\n[text]\nclose = \"Close\"\n"), None).is_err());
    }

    #[test]
    fn a_known_language_is_the_system_or_a_code_with_a_file() {
        assert!(known("system"));
        for lang in EVERY {
            assert_eq!(known(lang.code()), Lang::ALL.contains(&lang), "{lang:?}");
        }
        for language in ["xx", "", "System", "en_US"] {
            assert!(!known(language), "{language}");
            assert_eq!(unknown_note(language), Some(format!("the language \"{language}\" is not known, so the panel is in English")));
        }
        assert_eq!(unknown_note("system"), None);
        assert_eq!(unknown_note("en"), None);
    }

    #[test]
    fn chosen_follows_the_system_or_the_code() {
        assert_eq!(chosen("system", Lang::De), Lang::De);
        assert_eq!(chosen("system", Lang::En), Lang::En);
        assert_eq!(chosen("en", Lang::De), Lang::En);
        assert_eq!(chosen("xx", Lang::De), Lang::En);
        assert_eq!(chosen("", Lang::De), Lang::En);
    }

    #[test]
    fn the_system_is_asked_in_the_order_of_the_variables() {
        let asked = |set: &[(&str, &str)]| locale_from_env(|name| set.iter().find(|(key, _)| *key == name).map(|(_, value)| value.to_string()));
        assert_eq!(asked(&[("LANG", "a"), ("LC_MESSAGES", "b"), ("LC_ALL", "c")]).as_deref(), Some("c"));
        assert_eq!(asked(&[("LANG", "a"), ("LC_MESSAGES", "b")]).as_deref(), Some("b"));
        assert_eq!(asked(&[("LANG", "a"), ("LC_MESSAGES", ""), ("LC_ALL", "")]).as_deref(), Some("a"));
        assert_eq!(asked(&[("LANG", "")]), None);
        assert_eq!(asked(&[]), None);
        assert_eq!(system_from_env(|_| None), Lang::En);
        assert_eq!(system_from_env(|_| Some("C".to_string())), Lang::En);
    }

    #[test]
    fn pseudo_texts_keep_places_and_everything_but_letters() {
        assert_eq!(pseudo_of("Save {n} clips, über 2.5 GB!"), "Xxxx {n} xxxxx, xxxx 2.5 XX!");
        let pseudo = Texts::pseudo();
        assert_eq!(pseudo.get(Text::Close), "Xxxxx");
        assert_eq!(pseudo.count(Text::CopiesLeft, 2, &[]), "2 xxxxx xxxx");
        assert_eq!(pseudo.fill(Text::MemoryGb, &[("n", "3")]), "xxxxx 3 XX xx xxxxxx");
    }
}
