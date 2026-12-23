//! What the tray menu offers.

use std::path::{Path, PathBuf};

use crate::session::State;

/// What the player can pick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Save,
    /// Record this program until it closes.
    Record(PathBuf),
    Stop,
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
    Item { text: String, choice: Choice, checked: bool },
}

/// The menu for `state`, from top to bottom. `front` is the program that was
/// last in front, and `name` what the player knows a program as.
pub fn entries(state: &State, front: Option<&Path>, name: impl Fn(&Path) -> String) -> Vec<Entry> {
    let item = |text: &str, choice| Entry::Item { text: shown(text), choice, checked: false };
    let recorded = state.program.as_ref();
    let mut menu = vec![Entry::Grey(shown(&state.text)), Entry::Line, item("Save clip", Choice::Save), Entry::Line];

    menu.push(match (recorded.filter(|program| program.by_hand), front) {
        (Some(program), _) => item(&format!("Stop capturing {}", name(Path::new(&program.exe))), Choice::Stop),
        (None, Some(exe)) => item(&format!("Record {} until it closes", name(exe)), Choice::Record(exe.to_path_buf())),
        (None, None) => Entry::Grey("Record a program until it closes".to_string()),
    });
    if let Some(program) = recorded.filter(|program| program.by_hand || program.in_games) {
        let exe = PathBuf::from(&program.exe);
        let text = shown(&format!("Autodetect {} from now on", name(&exe)));
        menu.push(Entry::Item { text, choice: Choice::Autodetect(exe, !program.in_games), checked: program.in_games });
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

    fn menu(text: &str, program: Option<Recorded>, front: Option<&str>) -> Vec<Entry> {
        let state = State { text: text.to_string(), program, ..State::default() };
        entries(&state, front.map(Path::new), |exe| stem(exe.to_str().unwrap()))
    }

    fn recorded(by_hand: bool, in_games: bool) -> Option<Recorded> {
        Some(Recorded { exe: OSU.to_string(), by_hand, in_games })
    }

    /// The texts as a player sees them.
    fn shown(menu: &[Entry]) -> Vec<String> {
        let shown = |entry: &Entry| match entry {
            Entry::Line => None,
            Entry::Grey(text) => Some(format!("({text})")),
            Entry::Item { text, checked, .. } => Some(format!("{}{text}", if *checked { "x " } else { "" })),
        };
        menu.iter().filter_map(shown).collect()
    }

    fn choices(menu: Vec<Entry>) -> Vec<Choice> {
        menu.into_iter().filter_map(|entry| if let Entry::Item { choice, .. } = entry { Some(choice) } else { None }).collect()
    }

    #[test]
    fn everything_is_there_in_order() {
        let menu = menu("Not recording, no game is running", None, Some(PAINT));
        assert_eq!(
            shown(&menu),
            [
                "(Not recording, no game is running)",
                "Save clip",
                "Record Paint until it closes",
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
                Choice::Record(PAINT.into()),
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
        let menu = menu("", None, None);
        assert_eq!(shown(&menu)[2], "(Record a program until it closes)");
        assert!(!choices(menu).iter().any(|choice| matches!(choice, Choice::Record(_))));
    }

    #[test]
    fn a_picked_program_can_be_stopped_and_remembered() {
        for in_games in [false, true] {
            // Another program is in front meanwhile.
            let menu = menu("", recorded(true, in_games), Some(PAINT));
            let tick = if in_games { "x " } else { "" };
            assert_eq!(shown(&menu)[2..4], ["Stop capturing osu!".to_string(), format!("{tick}Autodetect osu! from now on")]);
            assert_eq!(choices(menu)[1..3], [Choice::Stop, Choice::Autodetect(OSU.into(), !in_games)]);
        }
    }

    #[test]
    fn a_program_that_was_remembered_can_be_forgotten() {
        let menu = menu("", recorded(false, true), Some(PAINT));
        assert_eq!(shown(&menu)[2..4], ["Record Paint until it closes", "x Autodetect osu! from now on"]);
        assert_eq!(choices(menu)[2], Choice::Autodetect(OSU.into(), false));
    }

    #[test]
    fn a_game_that_was_found_is_not_offered_for_autodetect() {
        let texts = shown(&menu("", recorded(false, false), Some(OSU)));
        assert_eq!(texts[2..4], ["Record osu! until it closes", "Open clips folder"]);
    }

    #[test]
    fn names_and_messages_are_shown_as_they_are_but_not_endless() {
        // Windows underlines the letter after a single `&`.
        let menu = menu(&format!("Tom & Jerry: {}", "é".repeat(500)), None, Some(r"C:\Q&A.exe"));
        let texts = shown(&menu);
        assert!(texts[0].starts_with("(Tom && Jerry: é") && texts[0].ends_with("é…)") && texts[0].chars().count() < 120, "{}", texts[0]);
        assert_eq!(texts[2], "Record Q&&A until it closes");
    }
}
