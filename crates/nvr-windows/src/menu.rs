//! What the tray menu offers.

use std::path::{Path, PathBuf};

use crate::games::{listed, plain};
use crate::session::State;

/// What the player can pick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Save,
    /// Start recording to a file, or end the recording that runs.
    Film,
    /// Capture this program until it closes.
    Record(PathBuf),
    Stop,
    /// Capture this program whenever it runs, or no longer.
    Autodetect(PathBuf, bool),
    Clips,
    Config,
    Log,
    Report,
    Bug,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Line,
    /// Only to read.
    Grey(String),
    Item { text: String, choice: Choice },
}

/// The menu for `state`, from top to bottom. `front` is the program that was
/// last in front, and `name` what the player knows a program as.
pub fn entries(state: &State, front: Option<&Path>, name: impl Fn(&Path) -> String) -> Vec<Entry> {
    let item = |text: &str, choice| Entry::Item { text: shown(text), choice };
    let recorded = state.program.as_ref();
    let picked = recorded.filter(|program| program.by_hand).map(|program| Path::new(&program.exe));
    let mut menu = vec![Entry::Grey(shown(&state.text)), Entry::Line, item("Save clip", Choice::Save), item(if state.filmed.is_some() { "Stop recording" } else { "Start recording" }, Choice::Film), Entry::Line];

    menu.push(match (picked, front) {
        (Some(exe), _) => item(&format!("Stop capturing {}", name(exe)), Choice::Stop),
        (None, Some(exe)) => item(&format!("Capture {} until it closes", name(exe)), Choice::Record(exe.to_path_buf())),
        (None, None) => Entry::Grey("Capture a program until it closes".to_string()),
    });

    let remembered = || recorded.filter(|program| program.in_games || program.from_games).map(|program| Path::new(&program.exe));
    if let Some(exe) = picked.or(front).or_else(remembered) {
        let path = plain(&exe.to_string_lossy());
        // Renver detects such a game without being told.
        let found = recorded.is_some_and(|program| !program.by_hand && !program.in_games && !program.from_games && plain(&program.exe) == path);
        if listed(&state.games, &path) {
            menu.push(item(&format!("Stop detecting {}", name(exe)), Choice::Autodetect(exe.to_path_buf(), false)));
        } else if !found {
            menu.push(item(&format!("Detect {} next time", name(exe)), Choice::Autodetect(exe.to_path_buf(), true)));
        }
        // There is always a place to turn off what records by itself.
        if let Some(other) = recorded.filter(|program| !program.by_hand && program.in_games && program.from_games && plain(&program.exe) != path) {
            let exe = Path::new(&other.exe);
            menu.push(item(&format!("Stop detecting {}", name(exe)), Choice::Autodetect(exe.to_path_buf(), false)));
        }
    }

    menu.extend([
        Entry::Line,
        item("Open clips folder", Choice::Clips),
        item("Open config file", Choice::Config),
        item("Open log", Choice::Log),
        item("Create report", Choice::Report),
        item("Report a bug", Choice::Bug),
        Entry::Line,
        item("Quit", Choice::Quit),
    ]);
    menu
}

/// `text` for a menu, which must not get as wide as the screen. Windows takes a
/// single `&` as the mark of a shortcut.
fn shown(text: &str) -> String {
    shorten(text, 100).replace('&', "&&")
}

/// The first `most` characters of `text`, with dots if there are more.
pub(crate) fn shorten(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        None => text.to_string(),
        Some(_) => text.chars().take(most - 1).chain(['…']).collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Choice, Entry, entries};
    use crate::games::stem;
    use crate::session::{Recorded, State};

    const PAINT: &str = r"C:\Tools\Paint.exe";
    const OSU: &str = r"C:\Games\osu!\osu!.exe";

    fn menu(text: &str, program: Option<Recorded>, games: &[&str], front: Option<&str>) -> Vec<Entry> {
        let games = games.iter().map(|entry| entry.to_string()).collect();
        let state = State { text: text.to_string(), program, games, ..State::default() };
        entries(&state, front.map(Path::new), |exe| stem(exe.to_str().unwrap()))
    }

    fn recorded(by_hand: bool, in_games: bool) -> Option<Recorded> {
        Some(Recorded { name: "osu!".to_string(), exe: OSU.to_string(), by_hand, in_games, from_games: in_games })
    }

    /// The texts as a player sees them.
    fn shown(menu: &[Entry]) -> Vec<String> {
        let shown = |entry: &Entry| match entry {
            Entry::Line => None,
            Entry::Grey(text) => Some(format!("({text})")),
            Entry::Item { text, .. } => Some(text.clone()),
        };
        menu.iter().filter_map(shown).collect()
    }

    fn choices(menu: Vec<Entry>) -> Vec<Choice> {
        menu.into_iter().filter_map(|entry| if let Entry::Item { choice, .. } = entry { Some(choice) } else { None }).collect()
    }

    #[test]
    fn everything_is_there_in_order() {
        let menu = menu("Not recording, no game is running", None, &[], Some(PAINT));
        assert_eq!(
            shown(&menu),
            [
                "(Not recording, no game is running)",
                "Save clip",
                "Start recording",
                "Capture Paint until it closes",
                "Detect Paint next time",
                "Open clips folder",
                "Open config file",
                "Open log",
                "Create report",
                "Report a bug",
                "Quit"
            ]
        );
        assert_eq!(
            choices(menu),
            [
                Choice::Save,
                Choice::Film,
                Choice::Record(PAINT.into()),
                Choice::Autodetect(PAINT.into(), true),
                Choice::Clips,
                Choice::Config,
                Choice::Log,
                Choice::Report,
                Choice::Bug,
                Choice::Quit
            ]
        );
    }

    #[test]
    fn without_a_program_there_is_nothing_to_record() {
        let menu = menu("", None, &[], None);
        assert_eq!(shown(&menu)[3..5], ["(Capture a program until it closes)", "Open clips folder"]);
        assert!(!choices(menu).iter().any(|choice| matches!(choice, Choice::Record(_))));
    }

    #[test]
    fn a_picked_program_can_be_stopped_and_remembered() {
        for (games, text) in [(&[][..], "Detect osu! next time"), (&["osu!.exe"], "Stop detecting osu!")] {
            // Another program is in front meanwhile.
            let menu = menu("", recorded(true, !games.is_empty()), games, Some(PAINT));
            assert_eq!(shown(&menu)[3..5], ["Stop capturing osu!", text]);
            assert_eq!(choices(menu)[2..4], [Choice::Stop, Choice::Autodetect(OSU.into(), games.is_empty())]);
        }
    }

    #[test]
    fn both_entries_are_about_the_program_in_front() {
        // It is remembered, but not captured at the moment.
        let texts = shown(&menu("", None, &["PAINT.exe"], Some(PAINT)));
        assert_eq!(texts[3..5], ["Capture Paint until it closes", "Stop detecting Paint"]);
        // A game was found, and another program is in front.
        let texts = shown(&menu("", recorded(false, false), &[], Some(PAINT)));
        assert_eq!(texts[3..5], ["Capture Paint until it closes", "Detect Paint next time"]);
    }

    #[test]
    fn a_program_that_was_forgotten_while_recorded_can_be_remembered_again() {
        for front in [Some(OSU), None] {
            let forgotten = recorded(false, true).map(|program| Recorded { in_games: false, ..program });
            assert_eq!(shown(&menu("", forgotten, &[], front))[4], "Detect osu! next time");
        }
    }

    #[test]
    fn a_program_that_was_remembered_can_be_forgotten() {
        for front in [Some(OSU), None] {
            let menu = menu("", recorded(false, true), &[OSU], front);
            assert_eq!(shown(&menu)[4], "Stop detecting osu!");
            assert_eq!(choices(menu).into_iter().find(|choice| matches!(choice, Choice::Autodetect(..))), Some(Choice::Autodetect(OSU.into(), false)));
        }
    }

    #[test]
    fn a_remembered_program_can_be_forgotten_while_another_is_in_front() {
        let menu = menu("", recorded(false, true), &[OSU], Some(PAINT));
        assert_eq!(shown(&menu)[3..6], ["Capture Paint until it closes", "Detect Paint next time", "Stop detecting osu!"]);
        assert_eq!(choices(menu)[4], Choice::Autodetect(OSU.into(), false));
    }

    #[test]
    fn a_game_that_was_found_is_not_offered_for_detection() {
        let texts = shown(&menu("", recorded(false, false), &[], Some(r"c:\games/osu!/OSU!.exe")));
        assert_eq!(texts[3..5], ["Capture OSU! until it closes", "Open clips folder"]);
    }

    #[test]
    fn names_and_messages_are_shown_as_they_are_but_not_endless() {
        // Windows underlines the letter after a single `&`.
        let menu = menu(&format!("Tom & Jerry: {}", "é".repeat(500)), None, &[], Some(r"C:\Q&A.exe"));
        let texts = shown(&menu);
        assert!(texts[0].starts_with("(Tom && Jerry: é") && texts[0].ends_with("é…)") && texts[0].chars().count() < 120, "{}", texts[0]);
        assert_eq!(texts[3..5], ["Capture Q&&A until it closes", "Detect Q&&A next time"]);
    }
}
