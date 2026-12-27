//! The config file while the program runs: read again when it changes, and
//! written when the player adds a program to it.

use std::fs::{self, File};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use toml_edit::{Array, DocumentMut, RawString, Value};

use crate::config::{CODECS, Config, MAX_SECS, MIN_SECS, Scope};
use crate::games::{listed, plain};

/// Some editors put it at the start of a file. TOML does not know it.
const BYTE_ORDER_MARK: char = '\u{feff}';

/// How long a file that is out of reach at start holds up the first recording.
const START_PATIENCE: Duration = Duration::from_secs(10);

/// Changes when a file does. `None` for a file that does not exist.
type Stamp = Option<(Option<SystemTime>, u64)>;

pub struct Settings {
    /// The last good settings, or the defaults.
    pub config: Config,
    path: PathBuf,
    /// The file as it was when it was last read.
    seen: Option<Stamp>,
    /// How many times in a row the file was out of reach.
    misses: u32,
    begun: Instant,
}

impl Settings {
    pub fn new(path: PathBuf) -> Self {
        Self { config: Config::default(), path, seen: None, misses: 0, begun: Instant::now() }
    }

    /// Reads the file if it changed. `None` when there is nothing new. An error
    /// is returned once, and the settings stay as they were.
    pub fn refresh(&mut self) -> Option<Result<(), String>> {
        let stamp = stamp(&self.path);
        if self.seen == Some(stamp) {
            return None;
        }
        let text = match (stamp, read(&self.path)) {
            // An editor that saves the file can lock it or take it away for a
            // moment, so the next look decides.
            (None, _) if self.seen.is_some_and(|seen| seen.is_some()) && self.misses == 0 => {
                self.misses = 1;
                return None;
            }
            (_, Err(Unread::Blocked(error))) => {
                self.misses += 1;
                return (self.misses == 2).then_some(Err(error));
            }
            (_, Err(Unread::Encoding(error))) => Err(error),
            (_, Ok(text)) => Ok(text),
        };
        (self.seen, self.misses) = (Some(stamp), 0);
        let parsed = text.and_then(|text| Config::parse(without_mark(&text)).map_err(|error| self.named(error)));
        Some(parsed.map(|config| self.config = config))
    }

    /// Has a program recorded whenever it runs, or no longer: adds it to `games`
    /// in the file and takes it out of `not_games`, or takes it out of `games`.
    /// A file that cannot be understood stays as it is.
    pub fn autodetect(&self, exe: &str, on: bool) -> Result<(), String> {
        self.rewrite(|text| with_autodetect(text, exe, on))
    }

    /// Writes what the panel changed, as far as `scope` covers it. The rest of
    /// the file stays as it is.
    pub fn change(&self, config: &Config, scope: Scope) -> Result<(), String> {
        self.rewrite(|text| Ok(with_line_ends_of(text, config.merged_into(text, scope)?)))
    }

    fn rewrite(&self, change: impl FnOnce(&str) -> Result<String, String>) -> Result<(), String> {
        let text = read(&self.path).map_err(|(Unread::Blocked(error) | Unread::Encoding(error))| error)?;
        let bare = without_mark(&text);
        let changed = change(bare).map_err(|error| self.named(error))?;
        if changed == bare {
            return Ok(());
        }
        // Replacing a file can work although it is protected.
        if fs::metadata(&self.path).is_ok_and(|file| file.permissions().readonly()) {
            return Err(self.named("the file is read-only, allow changes in its properties first".to_string()));
        }
        let mark = &text[..text.len() - bare.len()];
        let partial = self.path.with_extension("toml.partial");
        // Renamed when complete, so that a full disk does not cost the file.
        let written = fs::create_dir_all(self.path.parent().unwrap_or(Path::new("")))
            .and_then(|()| {
                let mut file = File::create(&partial)?;
                file.write_all(format!("{mark}{changed}").as_bytes())?;
                // Else a power cut can leave an empty file under the new name.
                file.sync_all()
            })
            .and_then(|()| fs::rename(&partial, &self.path));
        written.map_err(|error| {
            let _ = fs::remove_file(&partial);
            self.named(error.to_string())
        })
    }

    /// Whether a recording can start with these settings: not with the defaults
    /// while there is a file that is out of reach, unless that takes long.
    pub fn ready(&self, now: Instant) -> bool {
        self.seen.is_some() || now.saturating_duration_since(self.begun) >= START_PATIENCE
    }

    fn named(&self, error: String) -> String {
        format!("{}: {error}", self.path.display())
    }
}

/// Writes a config file that names the settings with their defaults, if there is
/// none yet.
pub fn create(path: &Path) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("{}: {error}", path.display());
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(failed)?;
    }
    match fs::File::create_new(path) {
        Ok(mut file) => file.write_all(defaults().as_bytes()).map_err(failed),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(failed(error)),
    }
}

/// A config file in which every setting is a comment.
fn defaults() -> String {
    let config = Config::default();
    let tracks: Vec<String> = config.audio_tracks.iter().map(|track| format!("\"{}\"", track.key())).collect();
    let text = format!(
        "# Settings of Renver. To change one, take away the # before it and save the
# file. Renver reads it again by itself.

# How many seconds a clip holds, from {MIN_SECS} to {MAX_SECS}.
#duration_secs = {}

#fps = {}
#bitrate_mbps = {}
# One of: {}.
#codec = \"{}\"

# The folder of the clips. ~ is your user folder.
#output_dir = \"{}\"

# The sound tracks of a clip, in this order.
#audio_tracks = [{}]

# The key that saves a clip.
#save_key = \"{}\"
# Empty the buffer after such a clip, so that the next one starts where it
# ended.
#clip_clears_buffer = {}
# Keys for shorter clips, which leave the buffer as it is, and the seconds each
# of them holds.
#short_clip_key = \"{}\"
#short_clip_secs = {}
#medium_clip_key = \"{}\"
#medium_clip_secs = {}
# The key that saves a picture of what is recorded.
#screenshot_key = \"{}\"
# The key that opens the settings panel over the game.
#overlay_key = \"{}\"
# The key that starts and stops a recording.
#record_key = \"{}\"

# Programs that are recorded although Renver does not know them as games, and
# programs that never are. Write a file name, or a full path in single quotes:
# ['osu!.exe', 'D:\\Games\\game.exe']
#games = []
#not_games = []
",
        config.duration_secs,
        config.fps,
        config.bitrate_mbps,
        CODECS.join(", "),
        config.codec,
        config.output_dir,
        tracks.join(", "),
        config.save_key,
        config.clip_clears_buffer,
        config.short_clip_key,
        config.short_clip_secs,
        config.medium_clip_key,
        config.medium_clip_secs,
        config.screenshot_key,
        config.overlay_key,
        config.record_key,
    );
    text.replace('\n', "\r\n")
}

/// An error about the file in one line, for the player. The one of the TOML
/// reader shows the place in the file over several lines.
pub(crate) fn one_line(error: &str) -> String {
    let Some((before, rest)) = error.split_once("TOML parse error at ") else { return error.to_string() };
    let mut lines = rest.lines();
    let place = lines.next().unwrap_or_default().split(',').next().unwrap_or_default();
    // Lines from the file have their number and a bar before them.
    let shown = |line: &&str| line.trim_start().trim_start_matches(|c: char| c.is_ascii_digit()).trim_start().starts_with('|');
    let reason: Vec<&str> = lines.filter(|line| !shown(line)).map(str::trim).filter(|line| !line.is_empty()).collect();
    format!("{before}{place}: {}", reason.join(", "))
}

fn stamp(path: &Path) -> Stamp {
    match fs::metadata(path) {
        Ok(file) => Some((file.modified().ok(), file.len())),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        // There is something, and `read` will say why it is out of reach.
        Err(_) => Some((None, 0)),
    }
}

enum Unread {
    /// Another program may have locked it, which passes.
    Blocked(String),
    Encoding(String),
}

/// The text of the file, empty if there is none.
fn read(path: &Path) -> Result<String, Unread> {
    match fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| Unread::Encoding(format!("{}: save the file as UTF-8", path.display()))),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(Unread::Blocked(format!("{}: {error}", path.display()))),
    }
}

fn without_mark(text: &str) -> &str {
    text.strip_prefix(BYTE_ORDER_MARK).unwrap_or(text)
}

/// The config file `text` with `exe` in `games` and without the entries of
/// `not_games` that name it, or else without those of `games`.
fn with_autodetect(text: &str, exe: &str, on: bool) -> Result<String, String> {
    let mut expected = Config::parse(text)?;
    let path = plain(exe);
    let names_it = |entry: &str| listed(&[entry.to_string()], &path);
    let named = |list: &[String]| list.iter().any(|entry| names_it(entry));
    let add = on && !named(&expected.games);
    // The list that must not name it.
    let (key, wrong) = if on { ("not_games", &mut expected.not_games) } else { ("games", &mut expected.games) };
    let remove = named(wrong);
    if !add && !remove {
        return Ok(text.to_string());
    }

    let mut document: DocumentMut = text.parse().map_err(|error: toml_edit::TomlError| error.to_string())?;
    if remove {
        wrong.retain(|entry| !names_it(entry));
        if let Some(list) = document.get_mut(key).and_then(|item| item.as_array_mut()) {
            edit(list, |entries| entries.remove_all(names_it));
        }
    }
    if add {
        expected.games.push(exe.to_string());
        match document.get_mut("games").and_then(|item| item.as_array_mut()) {
            Some(list) => edit(list, |entries| entries.push(exe)),
            None => document["games"] = toml_edit::value(Array::from_iter([exe])),
        }
    }
    let changed = with_line_ends_of(text, document.to_string());
    match Config::parse(&changed) {
        Ok(written) if written == expected => Ok(changed),
        Ok(_) => Err("the settings did not survive being written".to_string()),
        Err(error) => Err(error),
    }
}

/// `changed` with the line ends of `text`: the library writes its own.
fn with_line_ends_of(text: &str, changed: String) -> String {
    if text.contains("\r\n") { changed.replace("\r\n", "\n").replace('\n', "\r\n") } else { changed }
}

/// A list in the file: each entry with the space and comments before it, and
/// those before the closing bracket.
struct Entries {
    list: Vec<(String, Value)>,
    end: String,
}

/// Changes a list. The library keeps a comment with the entry after it, and
/// would drop or misplace those beside the entry that changes.
fn edit(array: &mut Array, change: impl FnOnce(&mut Entries)) {
    let raw = |text: Option<&RawString>| text.and_then(RawString::as_str).unwrap_or_default().to_string();
    let mut entries = Entries { list: Vec::new(), end: String::new() };
    let mut before = String::new();
    for value in array.iter() {
        before += &raw(value.decor().prefix());
        entries.list.push((std::mem::take(&mut before), value.clone()));
        before = raw(value.decor().suffix());
    }
    entries.end = before + &raw(Some(array.trailing()));
    let comma = array.trailing_comma();

    change(&mut entries);
    array.clear();
    for (before, mut value) in entries.list {
        *value.decor_mut() = toml_edit::Decor::new(before, "");
        array.push_formatted(value);
    }
    array.set_trailing_comma(comma && !array.is_empty());
    array.set_trailing(entries.end);
}

impl Entries {
    fn remove_all(&mut self, unwanted: impl Fn(&str) -> bool) {
        while let Some(at) = self.list.iter().position(|(_, value)| value.as_str().is_some_and(&unwanted)) {
            let (before, _) = self.list.remove(at);
            let last = at == self.list.len();
            let after = if last { &mut self.end } else { &mut self.list[at].0 };
            *after = match (before.contains('#'), after.contains('#')) {
                (_, true) => before + after,
                // Up to the end of the comment's line.
                (true, false) if last => before.trim_end_matches([' ', '\t']).to_string(),
                (false, false) if last => continue,
                _ => before,
            };
        }
    }

    fn push(&mut self, entry: &str) {
        let before = match self.end.rfind('\n') {
            Some(line) => {
                let indent = self.list.iter().rev().find_map(|(before, _)| before.rsplit_once('\n')).map_or("    ", |(_, indent)| indent);
                let before = format!("{}{indent}", &self.end[..=line]);
                self.end.replace_range(..line, "");
                before
            }
            None if self.list.is_empty() => String::new(),
            None => " ".to_string(),
        };
        self.list.push((before, entry.into()));
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use super::{Settings, create, one_line, with_autodetect};
    use crate::config::{Config, Scope};

    const OSU: &str = r"C:\Games\osu!\osu!.exe";

    /// A folder of its own for one test, removed with it.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("renver-settings-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn settings(&self) -> Settings {
            Settings::new(self.0.join("Renver").join("config.toml"))
        }

        fn write(&self, text: impl AsRef<[u8]>) {
            fs::create_dir_all(self.0.join("Renver")).unwrap();
            fs::write(self.0.join("Renver").join("config.toml"), text).unwrap();
        }

        fn read(&self) -> String {
            fs::read_to_string(self.0.join("Renver").join("config.toml")).unwrap()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_file_with_a_byte_order_mark_is_read() {
        let folder = Folder::new("mark");
        folder.write("\u{feff}fps = 30\n");
        let mut settings = folder.settings();
        assert_eq!(settings.refresh(), Some(Ok(())));
        assert_eq!(settings.config.fps, 30);
    }

    #[test]
    fn a_missing_file_means_defaults() {
        let folder = Folder::new("missing");
        let mut settings = folder.settings();
        assert_eq!(settings.refresh(), Some(Ok(())));
        assert_eq!(settings.config, Config::default());
        assert_eq!(settings.refresh(), None);
    }

    #[test]
    fn a_file_is_read_again_only_when_it_changed() {
        let folder = Folder::new("changed");
        folder.write("fps = 30\n");
        let mut settings = folder.settings();
        assert_eq!(settings.refresh(), Some(Ok(())));
        assert_eq!(settings.refresh(), None);
        folder.write("fps = 120\n");
        assert_eq!(settings.refresh(), Some(Ok(())));
        assert_eq!(settings.config.fps, 120);
    }

    #[test]
    fn a_broken_file_is_reported_once_and_the_last_good_settings_stay() {
        let folder = Folder::new("broken");
        folder.write("fps = \n");
        let mut settings = folder.settings();
        assert!(settings.refresh().unwrap().is_err());
        assert_eq!(settings.refresh(), None);
        assert_eq!(settings.config, Config::default());

        folder.write("fps = 30\n");
        assert_eq!(settings.refresh(), Some(Ok(())));
        folder.write("fps = 1000\n");
        let error = settings.refresh().unwrap().unwrap_err();
        assert!(error.contains("config.toml") && error.contains("fps must be between 1 and 240, not 1000"), "{error}");
        assert_eq!(settings.refresh(), None);
        assert_eq!(settings.config.fps, 30);
    }

    #[test]
    fn a_file_in_another_encoding_is_reported() {
        let folder = Folder::new("encoding");
        folder.write([0xff, 0xfe, b'f', 0, b'p', 0]);
        let error = folder.settings().refresh().unwrap().unwrap_err();
        assert!(error.contains("UTF-8"), "{error}");
    }

    #[test]
    fn a_file_that_cannot_be_read_is_reported_once_and_tried_again() {
        let folder = Folder::new("blocked");
        // A folder in its place cannot be read, like a file that another
        // program has locked.
        fs::create_dir_all(folder.0.join("Renver").join("config.toml")).unwrap();
        let mut settings = folder.settings();
        // The first time it may be an editor that saves it at this moment.
        assert_eq!(settings.refresh(), None);
        assert!(settings.refresh().unwrap().is_err());
        assert_eq!(settings.refresh(), None);
        fs::remove_dir(folder.0.join("Renver").join("config.toml")).unwrap();
        folder.write("fps = 30\n");
        assert_eq!(settings.refresh(), Some(Ok(())));
        assert_eq!(settings.config.fps, 30);
    }

    #[test]
    fn a_file_out_of_reach_at_start_is_waited_for() {
        let folder = Folder::new("late");
        fs::create_dir_all(folder.0.join("Renver").join("config.toml")).unwrap();
        let mut settings = folder.settings();
        let now = Instant::now();
        assert_eq!(settings.refresh(), None);
        assert!(!settings.ready(now) && !settings.ready(now + Duration::from_secs(9)));
        // Better the defaults than no recording at all.
        assert!(settings.ready(now + Duration::from_secs(10)));
        fs::remove_dir(folder.0.join("Renver").join("config.toml")).unwrap();
        folder.write("fps = 30\n");
        assert_eq!(settings.refresh(), Some(Ok(())));
        assert!(settings.ready(now));

        // Neither a missing file nor a broken one gets better by waiting.
        for text in [None, Some("fps = \n")] {
            let folder = Folder::new("no-wait");
            text.into_iter().for_each(|text| folder.write(text));
            let mut settings = folder.settings();
            assert!(settings.refresh().is_some() && settings.ready(now));
        }
    }

    #[test]
    fn an_error_is_told_in_one_line_with_its_line_number() {
        for (text, reason) in [("# mine\nfps = \n", "value"), ("# mine\nfps = \"fast\"\n", "invalid type"), ("# mine\nfsp = 3\n", "fsp")] {
            let error = format!(r"C:\a\config.toml: {}", Config::parse(text).unwrap_err());
            assert!(error.contains('\n'), "{error}");
            let line = one_line(&error);
            assert!(line.starts_with(r"C:\a\config.toml: line 2: ") && line.contains(reason) && !line.contains(['\n', '|', '^']), "{line}");
        }
        assert_eq!(one_line("a: fps must be between 1 and 240, not 1000"), "a: fps must be between 1 and 240, not 1000");
    }

    #[test]
    fn a_change_from_the_panel_keeps_the_rest_of_the_file() {
        let folder = Folder::new("panel");
        folder.write("\u{feff}# mine\r\nfps = 30 # smooth\r\nrecord = \"always\"\r\ngames = ['C:\\a.exe']\r\n");
        let mut settings = folder.settings();
        settings.refresh();
        let changed = Config { fps: 60, duration_secs: 45, ..settings.config.clone() };
        settings.change(&changed, Scope::InPlace).unwrap();
        assert_eq!(folder.read(), "\u{feff}# mine\r\nfps = 30 # smooth\r\nrecord = \"always\"\r\ngames = ['C:\\a.exe']\r\nduration_secs = 45\r\n");
        settings.change(&changed, Scope::All).unwrap();
        assert!(folder.read().contains("fps = 60 # smooth\r\nrecord = \"always\"\r\n"), "{}", folder.read());

        folder.write("fps = \n");
        assert!(settings.change(&changed, Scope::All).unwrap_err().contains("config.toml"));
        assert_eq!(folder.read(), "fps = \n");
    }

    #[test]
    fn a_read_only_file_is_left_alone() {
        let folder = Folder::new("guarded");
        folder.write("fps = 30\n");
        let path = folder.0.join("Renver").join("config.toml");
        let writable = fs::metadata(&path).unwrap().permissions();
        let mut locked = writable.clone();
        locked.set_readonly(true);
        fs::set_permissions(&path, locked).unwrap();
        let result = folder.settings().autodetect(OSU, true);
        let left = fs::read_dir(folder.0.join("Renver")).unwrap().count();
        fs::set_permissions(&path, writable).unwrap();
        let error = result.unwrap_err();
        assert!(error.contains("config.toml") && error.contains("read-only"), "{error}");
        assert_eq!((folder.read().as_str(), left), ("fps = 30\n", 1));
    }

    #[test]
    fn a_program_is_added_and_the_rest_of_the_file_stays() {
        let text = "# mine\nfps = 30 # enough\n\ngames = [\"a.exe\"] # odd ones\nnot_games = [\"b.exe\"]\n# end\n";
        let expected = "# mine\nfps = 30 # enough\n\ngames = [\"a.exe\", 'C:\\Games\\osu!\\osu!.exe'] # odd ones\nnot_games = [\"b.exe\"]\n# end\n";
        assert_eq!(with_autodetect(text, OSU, true).unwrap(), expected);
    }

    #[test]
    fn a_list_over_several_lines_keeps_each_comment_at_its_entry() {
        for comma in [",", ""] {
            let text = format!("games = [\n    \"a.exe\", # first\n    \"b.exe\"{comma} # second\n]\n");
            let expected = format!("games = [\n    \"a.exe\", # first\n    \"b.exe\", # second\n    'C:\\Games\\osu!\\osu!.exe'{comma}\n]\n");
            assert_eq!(with_autodetect(&text, OSU, true).unwrap(), expected);
        }
    }

    #[test]
    fn a_program_is_taken_out_of_not_games_by_name_and_by_path() {
        let text = "not_games = [\"OSU!.exe\", \"b.exe\", 'c:/games/osu!/osu!.exe', 'D:\\osu!.exe']\n";
        let config = Config::parse(&with_autodetect(text, OSU, true).unwrap()).unwrap();
        assert_eq!(config.not_games, ["b.exe", r"D:\osu!.exe"]);
        assert_eq!(config.games, [OSU]);
    }

    #[test]
    fn comments_stay_when_an_entry_beside_them_goes() {
        let text = "not_games = [\n  \"a.exe\", # about a\n  \"osu!.exe\", # about osu\n  \"b.exe\", # about b\n]\n";
        let changed = with_autodetect(text, OSU, true).unwrap();
        for comment in ["# about a", "# about osu", "# about b"] {
            assert!(changed.contains(comment), "{changed}");
        }
        assert_eq!(Config::parse(&changed).unwrap().not_games, ["a.exe", "b.exe"]);

        // On a line of its own, before an entry on the same line as the next.
        for text in ["not_games = [\"a.exe\", # why\n \"osu!.exe\", \"b.exe\"]\n", "not_games = [ # why\n \"osu!.exe\"]\n", "not_games = [\n  \"osu!.exe\", # why\n]\n"] {
            let changed = with_autodetect(text, OSU, true).unwrap();
            assert!(changed.contains("# why") && !Config::parse(&changed).unwrap().not_games.contains(&"osu!.exe".to_string()), "{changed}");
        }
    }

    #[test]
    fn a_program_that_is_listed_already_is_not_listed_twice() {
        for text in ["games = [\"osu!.exe\"]\n", "games = ['c:\\games\\osu!\\OSU!.exe']\n"] {
            assert_eq!(with_autodetect(text, OSU, true).unwrap(), text);
        }
    }

    #[test]
    fn windows_line_ends_stay() {
        let changed = with_autodetect("# mine\r\nfps = 30\r\n", OSU, true).unwrap();
        assert_eq!(changed, "# mine\r\nfps = 30\r\ngames = ['C:\\Games\\osu!\\osu!.exe']\r\n");
    }

    #[test]
    fn a_program_is_taken_out_of_games_by_name_and_by_path() {
        let text = "# mine\ngames = [\n    \"OSU!.exe\", # by name\n    \"b.exe\",\n    'c:/games/osu!/osu!.exe',\n    'D:\\osu!.exe',\n]\nnot_games = [\"osu!.exe\"] # stays\n";
        let changed = with_autodetect(text, OSU, false).unwrap();
        let config = Config::parse(&changed).unwrap();
        assert_eq!(config.games, ["b.exe", r"D:\osu!.exe"]);
        assert_eq!(config.not_games, ["osu!.exe"]);
        for comment in ["# mine\n", "# by name\n", " # stays\n"] {
            assert!(changed.contains(comment), "{comment:?} is missing in {changed}");
        }
    }

    #[test]
    fn a_store_app_is_taken_out_after_its_update() {
        let app = |version: &str| format!(r"C:\Program Files\WindowsApps\Tribez_{version}_x64__abc\Tribez.exe");
        let text = format!("games = ['{}', \"b.exe\"]\n", app("1.0.0.0"));
        assert_eq!(Config::parse(&with_autodetect(&text, &app("1.1.0.0"), false).unwrap()).unwrap().games, ["b.exe"]);
        // Nor is it added a second time.
        assert_eq!(with_autodetect(&text, &app("1.1.0.0"), true).unwrap(), text);
    }

    #[test]
    fn a_program_that_is_not_in_games_changes_nothing_when_taken_out() {
        for text in ["", "# mine\nfps = 30\n", "games = ['D:\\osu!.exe']\nnot_games = [\"osu!.exe\"]\n"] {
            assert_eq!(with_autodetect(text, OSU, false).unwrap(), text);
        }
    }

    #[test]
    fn a_program_that_is_added_and_taken_out_again_leaves_the_settings_as_they_were() {
        for text in ["", "# mine\r\nfps = 30\r\n", "games = [\"a.exe\"]\n"] {
            let added = with_autodetect(text, OSU, true).unwrap();
            assert_ne!(added, text);
            let removed = with_autodetect(&added, OSU, false).unwrap();
            assert_eq!(Config::parse(&removed), Config::parse(text));
            assert_eq!(removed.contains("# mine\r\n"), text.contains("# mine\r\n"));
        }
    }

    #[test]
    fn a_new_file_names_the_defaults_and_changes_nothing() {
        let folder = Folder::new("defaults");
        let path = folder.0.join("Renver").join("config.toml");
        create(&path).unwrap();
        let text = folder.read();
        assert_eq!(Config::parse(&text).unwrap(), Config::default());
        // Notepad of older Windows needs these line ends.
        assert_eq!(text.matches('\n').count(), text.matches("\r\n").count());

        // With the marks taken away, each line is the default.
        let settings: Vec<&str> = text.lines().filter_map(|line| line.strip_prefix('#')).filter(|line| !line.starts_with(' ') && !line.is_empty()).collect();
        assert_eq!(Config::parse(&settings.join("\n")).unwrap(), Config::default());
        for key in ["duration_secs", "fps", "bitrate_mbps", "codec", "output_dir", "audio_tracks", "save_key", "clip_clears_buffer", "short_clip_key", "short_clip_secs", "medium_clip_key", "medium_clip_secs", "screenshot_key", "overlay_key", "record_key", "games", "not_games"] {
            assert_eq!(settings.iter().filter(|line| line.starts_with(&format!("{key} = "))).count(), 1, "{key}");
        }

        // What the player wrote is never replaced.
        folder.write("fps = 30\n");
        create(&path).unwrap();
        assert_eq!(folder.read(), "fps = 30\n");
    }

    #[test]
    fn a_program_goes_into_a_new_file_as_into_any_other() {
        let folder = Folder::new("defaults-program");
        create(&folder.0.join("Renver").join("config.toml")).unwrap();
        let mut settings = folder.settings();
        settings.autodetect(OSU, true).unwrap();
        assert_eq!(settings.refresh(), Some(Ok(())));
        assert_eq!(settings.config, Config { games: vec![OSU.to_string()], ..Config::default() });
    }

    #[test]
    fn a_missing_file_is_created_with_the_program() {
        let folder = Folder::new("create");
        let mut settings = folder.settings();
        settings.autodetect(OSU, true).unwrap();
        assert_eq!(settings.refresh(), Some(Ok(())));
        assert_eq!(settings.config, Config { games: vec![OSU.to_string()], ..Config::default() });
    }

    #[test]
    fn a_file_with_a_byte_order_mark_keeps_it() {
        let folder = Folder::new("keep-mark");
        folder.write("\u{feff}fps = 30\n");
        folder.settings().autodetect(OSU, true).unwrap();
        assert!(folder.read().starts_with("\u{feff}fps = 30\n"));
    }

    #[test]
    fn a_broken_file_is_left_alone() {
        let folder = Folder::new("alone");
        for text in ["fps = \n", "games = \"a.exe\"\n"] {
            folder.write(text);
            let error = folder.settings().autodetect(OSU, true).unwrap_err();
            assert!(error.contains("config.toml"), "{error}");
            assert_eq!(folder.read(), text);
        }
        assert_eq!(fs::read_dir(folder.0.join("Renver")).unwrap().count(), 1);
    }

    #[test]
    fn a_file_that_cannot_be_written_is_an_error() {
        let folder = Folder::new("unwritable");
        // A file where the folder should be.
        fs::write(folder.0.join("Renver"), "").unwrap();
        assert!(folder.settings().autodetect(OSU, true).is_err());
        assert_eq!(fs::read(folder.0.join("Renver")).unwrap(), b"");
    }
}
