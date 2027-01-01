//! Renver's own list of games: which programs are one, and their names. It is
//! part of the program, so nothing is downloaded.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::LazyLock;

use crate::games::plain;

/// One game in a line: the end of the program's path as `plain` gives it, a
/// tab and the game's name. A line that starts with `#` is a note.
const OWN: &str = include_str!("../assets/games.txt");

static LIST: LazyLock<List> = LazyLock::new(|| List::read(OWN));

/// The programs that are games.
struct List {
    /// By file name, the longest folder first.
    files: HashMap<&'static str, Vec<Entry>>,
}

/// The folder that a program must be in, empty for any, and the game's name.
type Entry = (&'static str, &'static str);

impl List {
    fn read(text: &'static str) -> Self {
        let mut files: HashMap<&str, Vec<Entry>> = HashMap::new();
        for (path, name) in entries(text) {
            let (folder, file) = split(path);
            files.entry(file).or_default().push((folder, name));
        }
        for entries in files.values_mut() {
            entries.sort_by_key(|(folder, _)| Reverse(folder.len()));
        }
        Self { files }
    }

    fn name_of(&self, exe: &str) -> Option<&'static str> {
        let path = plain(exe);
        let (folder, file) = split(&path);
        let ends_with = |end: &str| end.is_empty() || folder.strip_suffix(end).is_some_and(|rest| rest.is_empty() || rest.ends_with('\\'));
        self.files.get(file)?.iter().find(|(end, _)| ends_with(end)).map(|(_, name)| *name)
    }
}

/// The lines that hold a game, as path and name.
fn entries(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter(|line| !line.is_empty() && !line.starts_with('#')).filter_map(|line| line.split_once('\t'))
}

/// Folder and file name of a path from `plain`.
fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('\\').unwrap_or(("", path))
}

/// The name of the game that `exe` is, if it is on the list.
pub fn name_of(exe: &str) -> Option<&'static str> {
    LIST.name_of(exe)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{List, OWN, entries, name_of, split};
    use crate::games::plain;

    const SAMPLE: &str = "# A note.\n\nwin64\\cs2.exe\tCounter-Strike 2\nhl2.exe\tHalf-Life 2\r\nportal\\hl2.exe\tPortal\nmods\\portal\\hl2.exe\tPortal Mod\nno tab here\n";

    #[test]
    fn an_entry_is_the_end_of_a_path_in_whole_parts() {
        let list = List::read(SAMPLE);
        for exe in [r"C:\Games\csgo\bin\win64\cs2.exe", "d:/GAMES/bin/Win64/CS2.EXE", r"win64\cs2.exe"] {
            assert_eq!(list.name_of(exe), Some("Counter-Strike 2"), "{exe}");
        }
        for exe in [r"C:\Games\xwin64\cs2.exe", r"C:\Games\cs2.exe", r"C:\win64\xcs2.exe", r"C:\win64\cs2.exe\other.exe", "cs2.exe", ""] {
            assert_eq!(list.name_of(exe), None, "{exe}");
        }
    }

    #[test]
    fn the_longest_path_wins() {
        let list = List::read(SAMPLE);
        assert_eq!(list.name_of(r"C:\Games\hl2.exe"), Some("Half-Life 2"));
        assert_eq!(list.name_of(r"C:\Games\xhl2.exe"), None);
        assert_eq!(list.name_of(r"C:\Games\Portal\hl2.exe"), Some("Portal"));
        assert_eq!(list.name_of(r"C:\Mods\Portal\hl2.exe"), Some("Portal Mod"));
    }

    #[test]
    fn notes_and_lines_that_are_no_entry_are_passed_over() {
        assert_eq!(entries(SAMPLE).count(), 4);
        assert_eq!(List::read(SAMPLE).name_of("no tab here"), None);
        assert_eq!(List::read("").name_of("hl2.exe"), None);
    }

    #[test]
    fn the_own_list_knows_games_of_other_launchers() {
        assert_eq!(name_of(r"C:\Riot Games\VALORANT\live\ShooterGame\Binaries\Win64\VALORANT-Win64-Shipping.exe"), Some("VALORANT"));
        assert_eq!(name_of(r"D:\Battlestate Games\EFT\EscapeFromTarkov.exe"), Some("Escape from Tarkov"));
        assert_eq!(name_of("d:/games/warthunder/win64/aces.exe"), Some("War Thunder"));
        assert_eq!(name_of(r"C:\Windows\explorer.exe"), None);
    }

    #[test]
    fn every_line_of_the_own_list_is_an_entry_written_as_paths_are_compared() {
        let lines = OWN.lines().filter(|line| !line.is_empty() && !line.starts_with('#'));
        assert_eq!(lines.clone().count(), entries(OWN).count());
        assert!(lines.count() > 10_000);
        let mut paths = HashSet::new();
        for (path, name) in entries(OWN) {
            let (_, file) = split(path);
            assert_eq!(plain(path), path, "{path}");
            assert!(!file.is_empty() && !path.starts_with(['\\', '>']) && path.trim() == path, "{path}");
            assert!(!name.is_empty() && name.trim() == name && !name.contains(char::is_control), "{path}");
            assert!(paths.insert(path), "{path} stands twice");
            // Whether Java runs a game is told by its window.
            assert!(!matches!(file, "java.exe" | "javaw.exe"), "{path}");
        }
    }
}
