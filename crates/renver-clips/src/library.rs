//! The videos in the folder of clips: what their names say, which belong
//! together, and in which order they are shown.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime};

const KINDS: [&str; 4] = ["mp4", "mkv", "mov", "webm"];

/// A video as the folder shows it, without a look inside.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub path: PathBuf,
    /// The name of its folder, which is that of the game.
    pub game: String,
    pub made: NaiveDateTime,
    pub bytes: u64,
    /// When it was last written, in seconds. With path and size it says
    /// whether a stored preview is still the right one.
    pub written: u64,
    /// It was started and stopped by hand.
    pub recording: bool,
    /// What its name has after the time. Empty for the clip itself.
    pub extra: String,
    /// Other videos of the same moment, such as small copies.
    pub copies: Vec<Clip>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Order {
    #[default]
    Newest,
    Longest,
    Largest,
}

/// Which clips are shown.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Shelf {
    #[default]
    All,
    Favorites,
    Game(String),
}

/// Reads `Replay_2026-12-29_22-04-11_10MB`: whether it is a recording, the
/// time, and the rest.
fn read_name(stem: &str) -> Option<(bool, NaiveDateTime, &str)> {
    let (kind, rest) = stem.split_once('_')?;
    let recording = match kind {
        "Replay" => false,
        "Recording" => true,
        _ => return None,
    };
    let made = NaiveDateTime::parse_from_str(rest.get(..19)?, "%Y-%m-%d_%H-%M-%S").ok()?;
    Some((recording, made, rest[19..].trim_start_matches('_')))
}

impl Clip {
    fn read(path: PathBuf, game: &str) -> Option<Self> {
        let kind = path.extension()?.to_str()?.to_lowercase();
        let meta = std::fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.len() == 0 || !KINDS.contains(&kind.as_str()) {
            return None;
        }
        let stem = path.file_stem()?.to_string_lossy().into_owned();
        let modified = meta.modified().unwrap_or(SystemTime::now());
        let written = modified.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
        let (recording, made, extra) = read_name(&stem).unwrap_or((false, DateTime::<Local>::from(modified).naive_local(), ""));
        Some(Self { game: game.to_string(), made, bytes: meta.len(), written, recording, extra: extra.to_string(), copies: Vec::new(), path })
    }

    /// Whether it is the same as another clip, only smaller or with other
    /// sound. A part that was cut out is something new.
    fn is_copy(&self) -> bool {
        // A second one of the same size ends with its number: `10MB_2`.
        let small = || self.extra.split('_').any(|word| word.strip_suffix("MB").is_some_and(|size| size.parse::<u32>().is_ok()));
        !self.extra.is_empty() && (!self.is_part() || small())
    }

    fn is_part(&self) -> bool {
        self.extra.starts_with("Clip")
    }

    /// The name of its previews.
    pub fn key(&self) -> String {
        // FNV-1a: short, and the same in every version of the program.
        let hash = |bytes: &[u8], from: u64| bytes.iter().fold(from, |hash, byte| (hash ^ *byte as u64).wrapping_mul(0x100_0000_01b3));
        let hash = hash(self.path.as_os_str().as_encoded_bytes(), 0xcbf2_9ce4_8422_2325);
        format!("{hash:016x}-{:x}-{:x}", self.bytes, self.written)
    }

    /// Whether the user looks for it with these words.
    pub fn matches(&self, words: &str) -> bool {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let text = format!("{} {} {} {name}", self.game, day(self.made.date(), self.made.date()), self.made.format("%A %Y-%m-%d %H:%M")).to_lowercase();
        words.to_lowercase().split_whitespace().all(|word| text.contains(word))
    }

    /// The name of the game without marks and additions that only take room.
    pub fn title(&self) -> String {
        title(&self.game)
    }
}

pub fn title(game: &str) -> String {
    let plain = game.replace(['™', '®', '©'], "");
    let mut words: Vec<&str> = plain.split_whitespace().collect();
    if words.len() > 3 && words.ends_with(&["Edition"]) {
        words.truncate(words.len() - 2);
    }
    let name = words.join(" ");
    // The name of a program, which nobody wrote for a title.
    if name.contains(char::is_uppercase) {
        return name;
    }
    let name = name.trim_end_matches("-stable");
    name.chars().take(1).flat_map(char::to_uppercase).chain(name.chars().skip(1)).collect()
}

/// How a day is called on this day.
pub fn day(day: NaiveDate, today: NaiveDate) -> String {
    match (today - day).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        2..300 => day.format("%A %-d %B").to_string(),
        _ => day.format("%-d %B %Y").to_string(),
    }
}

/// Finds the clips in the folders of `dir`, the newest first.
pub fn scan(dir: &Path) -> Vec<Clip> {
    let entries = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path());
    let mut found = Vec::new();
    for path in entries(dir) {
        // A name with a dot in front belongs to work that is not finished.
        let hidden = |path: &Path| path.file_name().is_some_and(|name| name.as_encoded_bytes().starts_with(b"."));
        if path.is_dir() && !hidden(&path) {
            let game = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            found.extend(entries(&path).filter(|path| !hidden(path)).filter_map(|path| Clip::read(path, &game)));
        } else if !hidden(&path) {
            found.extend(Clip::read(path, "Other"));
        }
    }
    group(found)
}

/// Puts copies under the clip that they were made of.
fn group(mut found: Vec<Clip>) -> Vec<Clip> {
    found.sort_by(|a, b| b.made.cmp(&a.made).then_with(|| a.game.cmp(&b.game)).then_with(|| a.recording.cmp(&b.recording)).then_with(|| a.is_part().cmp(&b.is_part())).then_with(|| a.extra.len().cmp(&b.extra.len())).then_with(|| a.path.cmp(&b.path)));
    let mut clips: Vec<Clip> = Vec::new();
    for clip in found {
        let same = |of: &&mut Clip| clip.is_copy() && (of.made, &of.game, of.recording) == (clip.made, &clip.game, clip.recording);
        match clips.last_mut().filter(same) {
            Some(of) => of.copies.push(clip),
            None => clips.push(clip),
        }
    }
    clips
}

/// The places in `clips` of what is shown, in order.
pub fn shown(clips: &[Clip], shelf: &Shelf, words: &str, order: Order, is_favorite: impl Fn(&Clip) -> bool, secs: impl Fn(&Clip) -> f64) -> Vec<usize> {
    let on_shelf = |clip: &Clip| match shelf {
        Shelf::All => true,
        Shelf::Favorites => is_favorite(clip),
        Shelf::Game(game) => clip.game == *game,
    };
    let mut places: Vec<usize> = (0..clips.len()).filter(|&i| on_shelf(&clips[i]) && clips[i].matches(words)).collect();
    match order {
        Order::Newest => {}
        Order::Longest => places.sort_by(|&a, &b| secs(&clips[b]).total_cmp(&secs(&clips[a]))),
        Order::Largest => places.sort_by_key(|&i| std::cmp::Reverse(clips[i].bytes)),
    }
    places
}

/// The games with the number of their clips, the most first.
pub fn games(clips: &[Clip]) -> Vec<(String, usize)> {
    let mut games: Vec<(String, usize)> = Vec::new();
    for clip in clips {
        match games.iter_mut().find(|(game, _)| *game == clip.game) {
            Some((_, count)) => *count += 1,
            None => games.push((clip.game.clone(), 1)),
        }
    }
    games.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    games
}

/// `72 MB`, `1.1 GB`.
pub fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1e6;
    if mb >= 1000.0 { format!("{:.1} GB", mb / 1000.0) } else { format!("{:.0} MB", mb.max(1.0)) }
}

/// `4:46`, `1:02:03`.
pub fn length(secs: f64) -> String {
    let secs = secs.max(0.0) as u64;
    let (hours, minutes, secs) = (secs / 3600, secs / 60 % 60, secs % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{secs:02}") } else { format!("{minutes}:{secs:02}") }
}

pub fn clock(time: NaiveTime) -> String {
    time.format("%H:%M").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, files: &[&str]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("renver-clips-{}-{name}", std::process::id()));
        for file in files {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x".repeat(file.len())).unwrap();
        }
        dir
    }

    #[test]
    fn names_of_renver_are_read() {
        let at = |text| NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").unwrap();
        assert_eq!(read_name("Replay_2026-12-29_22-04-11"), Some((false, at("2026-12-29 22:04:11"), "")));
        assert_eq!(read_name("Recording_2026-12-29_22-04-11_10MB"), Some((true, at("2026-12-29 22:04:11"), "10MB")));
        for name in ["Replay_2026-13-29_22-04-11", "holiday", "Replay_", "Replay_2026-12-29", "Screenshot_2026-12-29_22-04-11", "Replay_äöüäöüäöüäöüäöüäöü"] {
            assert_eq!(read_name(name), None, "{name}");
        }
    }

    #[test]
    fn clips_are_found_with_their_copies_and_the_newest_first() {
        let dir = folder("scan", &["War Thunder/Replay_2026-12-28_10-00-00.mp4", "War Thunder/Replay_2026-12-29_10-00-00_10MB.mp4", "War Thunder/Replay_2026-12-29_10-00-00.mp4", "War Thunder/Replay_2026-12-29_10-00-00_Clip.mp4", "War Thunder/Replay_2026-12-29_10-00-00_Clip_10MB.mp4", "War Thunder/Replay_2026-12-29_10-00-00_Clip_10MB_2.mp4", "War Thunder/notes.txt", "War Thunder/.renver-1-0MB.partial/cut.mp4", "Desktop/Recording_2026-12-29_10-00-00.mp4", ".hidden/Replay_2026-12-29_10-00-00.mp4"]);
        let clips = scan(&dir);
        let told: Vec<_> = clips.iter().map(|clip| (clip.game.as_str(), clip.made.format("%d").to_string(), clip.copies.iter().map(|copy| copy.extra.as_str()).collect::<Vec<_>>())).collect();
        assert_eq!(told, [("Desktop", "29".to_string(), vec![]), ("War Thunder", "29".to_string(), vec!["10MB"]), ("War Thunder", "29".to_string(), vec!["Clip_10MB", "Clip_10MB_2"]), ("War Thunder", "28".to_string(), vec![])]);
        assert_eq!(games(&clips), [("War Thunder".to_string(), 3), ("Desktop".to_string(), 1)]);
        assert!(scan(&dir.join("missing")).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_copy_without_its_clip_is_shown_itself() {
        let dir = folder("alone", &["Game/Replay_2026-12-29_10-00-00_10MB.mp4"]);
        assert_eq!(scan(&dir).len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn clips_are_searched_and_put_in_order() {
        let dir = folder("search", &["War Thunder/Replay_2026-12-29_10-00-00.mp4", "STAR WARS™ Battlefront™ II/Replay_2026-12-28_10-00-00.mp4"]);
        let clips = scan(&dir);
        let find = |shelf: Shelf, words: &str, order| shown(&clips, &shelf, words, order, |clip| clip.game == "War Thunder", |clip| if clip.game == "War Thunder" { 5.0 } else { 9.0 });
        assert_eq!(find(Shelf::All, "", Order::Newest), [0, 1]);
        assert_eq!(find(Shelf::All, "", Order::Longest), [1, 0]);
        assert_eq!(find(Shelf::All, "", Order::Largest), [1, 0]);
        assert_eq!(find(Shelf::Favorites, "", Order::Newest), [0]);
        assert_eq!(find(Shelf::Game("War Thunder".into()), "battle", Order::Newest), [0usize; 0]);
        for words in ["thunder", "TUESDAY", "2026-12-29", "war tuesday"] {
            assert_eq!(find(Shelf::All, words, Order::Newest), [0], "{words}");
        }
        assert_eq!(clips[1].title(), "STAR WARS Battlefront II");
        for (game, short) in [("Age of Empires II Definitive Edition", "Age of Empires II"), ("Special Edition", "Special Edition"), ("vivaldi-stable", "Vivaldi"), ("osu!", "Osu!"), ("RLCraft", "RLCraft"), ("", "")] {
            assert_eq!(title(game), short);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_changed_file_has_another_key() {
        let dir = folder("key", &["Game/Replay_2026-12-29_10-00-00.mp4"]);
        let clip = scan(&dir).remove(0);
        assert_eq!(clip.key(), clip.clone().key());
        assert_ne!(clip.key(), Clip { bytes: 1, ..clip.clone() }.key());
        assert_ne!(clip.key(), Clip { written: 1, ..clip.clone() }.key());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn numbers_and_days_are_written_for_people() {
        assert_eq!([0, 72_400_000, 1_140_000_000].map(size), ["1 MB", "72 MB", "1.1 GB"]);
        assert_eq!([0.0, 286.3, 3723.0].map(length), ["0:00", "4:46", "1:02:03"]);
        let date = |text: &str| text.parse::<NaiveDate>().unwrap();
        let today = date("2026-12-31");
        assert_eq!(["2026-12-31", "2026-12-30", "2026-12-28", "2025-12-28"].map(|text| day(date(text), today)), ["Today", "Yesterday", "Monday 28 December", "28 December 2025"]);
    }
}
