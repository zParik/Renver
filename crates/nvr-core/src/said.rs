//! What the daemon says after an action that went well. The line is English
//! wherever it goes: to the command line, to a notification, to the log. The
//! panel reads it back and says the same in its own language.

use crate::compress::SAVED;
use crate::lang::{Text, Texts};
use crate::overlay::panel::shown_name;

/// What the daemon says after an action that went well. One place makes the
/// English line and reads it back.
#[derive(Debug, Clone, PartialEq)]
pub enum Said {
    /// The clip is being written.
    Saving,
    /// A clip, a screenshot or a recording is there, by its path or its name.
    Saved(String),
    /// The same, from a game whose picture stands still.
    SavedStill(String),
    Applied(Rest),
    Capturing(String),
    Released(String),
    Remembered(String),
    Forgotten(String),
    /// There was no window to let go of.
    NoWindow,
    CopiesNone,
    CopiesCancelled(u32),
    /// A recording that the player started goes to this file.
    FilmTo(String),
    FilmStopped,
    FilmStarted,
    SmallCopy { path: String, megabytes: String, original: Original },
}

/// What became of the settings that restart or stop recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rest {
    All,
    ExceptRestart,
    Restarted,
    Stopped,
    ExceptRestartOrStop,
    ExceptStop,
}

/// What became of the clip that a small copy was made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Original {
    Unsaid,
    /// It stays although the settings say otherwise.
    Kept,
    Deleted,
}

// The parts of the lines around a value, without the full stop at the end.
const STILL: &str = ". The game's picture stands still. Set the game to borderless mode, so that Renver can record it";
const UNTIL_IT_CLOSES: &str = " until it closes";
const NEXT_TIME: &str = " is captured by itself the next time it opens";
const NOT_ANY_MORE: &str = " is not captured by itself any more";

impl Rest {
    const ALL: [Rest; 6] = [Rest::All, Rest::ExceptRestart, Rest::Restarted, Rest::Stopped, Rest::ExceptRestartOrStop, Rest::ExceptStop];
}

impl Original {
    /// What follows the size of the copy, without the full stop at the end.
    fn ending(self) -> &'static str {
        match self {
            Original::Unsaid => "",
            Original::Kept => ". The original is kept, because parts of it could not be read",
            Original::Deleted => ". The original is deleted",
        }
    }
}

impl Said {
    /// The line that the daemon writes.
    pub fn english(&self) -> String {
        match self {
            Said::Saving => "saving the clip".to_string(),
            Said::Saved(path) => format!("saved {path}"),
            Said::SavedStill(name) => format!("saved {name}{STILL}."),
            Said::Applied(rest) => match rest {
                Rest::All => "settings applied",
                Rest::ExceptRestart => "settings applied, except those that restart recording",
                Rest::Restarted => "settings applied, recording restarted with an empty buffer",
                Rest::Stopped => "settings applied, recording stopped until a game starts",
                Rest::ExceptRestartOrStop => "settings applied, except those that restart or stop recording",
                Rest::ExceptStop => "settings applied, except those that stop recording",
            }
            .to_string(),
            Said::Capturing(name) => format!("capturing {name}{UNTIL_IT_CLOSES}"),
            Said::Released(name) => format!("stopped capturing {name}"),
            Said::Remembered(name) => format!("{name}{NEXT_TIME}"),
            Said::Forgotten(name) => format!("{name}{NOT_ANY_MORE}"),
            Said::NoWindow => "no window was being captured".to_string(),
            Said::CopiesNone => "no small copies were left to cancel".to_string(),
            Said::CopiesCancelled(1) => "cancelled 1 small copy, the clip is kept".to_string(),
            Said::CopiesCancelled(count) => format!("cancelled {count} small copies, the clips are kept"),
            Said::FilmTo(path) => format!("recording to {path}"),
            Said::FilmStopped => "recording stopped, saving it".to_string(),
            Said::FilmStarted => "Recording started".to_string(),
            Said::SmallCopy { path, megabytes, original } => {
                let end = if *original == Original::Unsaid { "" } else { "." };
                format!("{SAVED}: {path} ({megabytes} MB){}{end}", original.ending())
            }
        }
    }

    /// Reads a line back. Its first letter may be in either case, and a full
    /// stop at the end is fine, but for a line that ends in a name or a path:
    /// there it is one of theirs.
    pub fn read(line: &str) -> Option<Said> {
        let plain = without_stop(line);
        // A name can begin like any other line, so these come first.
        if let Some(name) = plain.strip_suffix(NEXT_TIME) {
            return Some(Said::Remembered(name.to_string()));
        }
        if let Some(name) = plain.strip_suffix(NOT_ANY_MORE) {
            return Some(Said::Forgotten(name.to_string()));
        }
        let whole = [Said::Saving, Said::NoWindow, Said::CopiesNone, Said::FilmStopped, Said::FilmStarted].into_iter().chain(Rest::ALL.map(Said::Applied));
        if let Some(said) = whole.into_iter().find(|said| same(&said.english(), line)) {
            return Some(said);
        }
        if let Some(copy) = after(plain, SAVED).and_then(|rest| rest.strip_prefix(": ")) {
            return small_copy(copy);
        }
        if let Some(name) = after(plain, "capturing ") {
            return name.strip_suffix(UNTIL_IT_CLOSES).map(|name| Said::Capturing(name.to_string()));
        }
        if let Some(count) = after(plain, "cancelled ") {
            let said = Said::CopiesCancelled(count.split(' ').next()?.parse().ok()?);
            return same(&said.english(), line).then_some(said);
        }
        if let Some(name) = after(plain, "saved ").and_then(|rest| rest.strip_suffix(STILL)) {
            return Some(Said::SavedStill(name.to_string()));
        }
        let value = |start: &str| after(line, start).map(str::to_string);
        value("saved ").map(Said::Saved).or_else(|| value("stopped capturing ").map(Said::Released)).or_else(|| value("recording to ").map(Said::FilmTo))
    }

    /// The sentence for it in the words of `texts`.
    pub fn sentence(&self, texts: &Texts) -> String {
        let get = |text| texts.get(text).to_string();
        let of_window = |text, name: &str| texts.fill(text, &[("name", &shown_name(texts, name))]);
        match self {
            Said::Saving => get(Text::SaidSaving),
            Said::Saved(path) => texts.fill(Text::SaidSaved, &[("path", path)]),
            Said::SavedStill(name) => texts.fill(Text::SaidSavedStill, &[("name", name)]),
            Said::Applied(rest) => get(match rest {
                Rest::All => Text::SaidApplied,
                Rest::ExceptRestart => Text::SaidAppliedExceptRestart,
                Rest::Restarted => Text::SaidAppliedRestarted,
                Rest::Stopped => Text::SaidAppliedStopped,
                Rest::ExceptRestartOrStop => Text::SaidAppliedExceptRestartOrStop,
                Rest::ExceptStop => Text::SaidAppliedExceptStop,
            }),
            Said::Capturing(name) => of_window(Text::SaidCapturing, name),
            Said::Released(name) => of_window(Text::SaidReleased, name),
            Said::Remembered(name) => of_window(Text::SaidRemembered, name),
            Said::Forgotten(name) => of_window(Text::SaidForgotten, name),
            Said::NoWindow => get(Text::SaidNoWindow),
            Said::CopiesNone => get(Text::SaidCopiesNone),
            Said::CopiesCancelled(count) => texts.count(Text::SaidCopiesCancelled, u64::from(*count), &[]),
            Said::FilmTo(path) => texts.fill(Text::SaidFilmTo, &[("path", path)]),
            Said::FilmStopped => get(Text::SaidFilmStopped),
            Said::FilmStarted => get(Text::SaidFilmStarted),
            Said::SmallCopy { path, megabytes, original } => {
                let text = match original {
                    Original::Unsaid => Text::SaidSmallCopy,
                    Original::Kept => Text::SaidSmallCopyKept,
                    Original::Deleted => Text::SaidSmallCopyDeleted,
                };
                let size = megabytes.parse().map_or_else(|_| megabytes.clone(), |size| texts.number(size, 1));
                texts.fill(text, &[("path", path), ("size", &size)])
            }
        }
    }
}

/// Reads what follows the start of a line about a small copy, which has no full
/// stop at its end.
fn small_copy(rest: &str) -> Option<Said> {
    let (rest, original) = [Original::Kept, Original::Deleted, Original::Unsaid].into_iter().find_map(|original| Some((rest.strip_suffix(original.ending())?, original)))?;
    let (path, megabytes) = rest.strip_suffix(" MB)")?.rsplit_once(" (")?;
    megabytes.parse::<f32>().ok()?;
    Some(Said::SmallCopy { path: path.to_string(), megabytes: megabytes.to_string(), original })
}

fn without_stop(line: &str) -> &str {
    line.strip_suffix('.').unwrap_or(line)
}

/// What follows `start` in `line`, whose first letter may be in either case.
fn after<'a>(line: &'a str, start: &str) -> Option<&'a str> {
    let (begin, rest) = line.split_at_checked(start.len())?;
    let mut letters = (begin.chars(), start.chars());
    let first = letters.0.next()?.to_lowercase().eq(letters.1.next()?.to_lowercase());
    (first && letters.0.as_str() == letters.1.as_str()).then_some(rest)
}

/// Whether two lines say the same: the case of the first letter and a full stop
/// at the end do not count.
pub(crate) fn same(one: &str, other: &str) -> bool {
    after(without_stop(one), without_stop(other)) == Some("")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::lang::Lang;

    /// Every line, with names and paths that could be taken for a part of it.
    pub(crate) fn samples() -> Vec<Said> {
        let names = ["mpv", "Hollow Knight: Silksong", "Wait until it closes", "Dr. Mario Inc.", "Saved", "osu!"];
        let paths = ["/a/b c.mp4", "/home/someone/Videos/Wait until it closes/Replay_2026-12-22_18-04-59.mp4", "C:\\Clips\\Fit (9.8 MB)\\a (1.0 MB).mp4"];
        let rests = [Rest::All, Rest::ExceptRestart, Rest::Restarted, Rest::Stopped, Rest::ExceptRestartOrStop, Rest::ExceptStop];
        let of_name = names.into_iter().flat_map(|name| [Said::Capturing, Said::Released, Said::Remembered, Said::Forgotten].map(|said| said(name.to_string())));
        let of_path = paths.into_iter().flat_map(|path| {
            let copy = |original| Said::SmallCopy { path: path.to_string(), megabytes: "9.8".to_string(), original };
            let lines = [Said::Saved, Said::SavedStill, Said::FilmTo].map(|said| said(path.to_string()));
            lines.into_iter().chain([Original::Unsaid, Original::Kept, Original::Deleted].map(copy))
        });
        [Said::Saving, Said::NoWindow, Said::CopiesNone, Said::CopiesCancelled(1), Said::CopiesCancelled(3), Said::FilmStopped, Said::FilmStarted]
            .into_iter()
            .chain(rests.map(Said::Applied))
            .chain(of_name)
            .chain(of_path)
            .collect()
    }

    #[test]
    fn every_line_is_read_back_as_what_was_said() {
        for said in samples() {
            assert_eq!(Said::read(&said.english()), Some(said.clone()), "{}", said.english());
        }
    }

    #[test]
    fn the_lines_are_the_lines_of_today() {
        assert_eq!(Said::Saved("/a/b c.mp4".to_string()).english(), "saved /a/b c.mp4");
        assert_eq!(Said::Applied(Rest::Restarted).english(), "settings applied, recording restarted with an empty buffer");
        assert_eq!(Said::CopiesCancelled(1).english(), "cancelled 1 small copy, the clip is kept");
        assert_eq!(Said::CopiesCancelled(3).english(), "cancelled 3 small copies, the clips are kept");
        assert_eq!(Said::read("Cancelled 3 small copies, the clips are kept."), Some(Said::CopiesCancelled(3)));
        assert_eq!(Said::read("error: the daemon is not running"), None);
    }

    #[test]
    fn each_line_is_the_one_that_was_written_before() {
        let name = || "Paint".to_string();
        let copy = |original| Said::SmallCopy { path: "/a/b_10MB.mp4".to_string(), megabytes: "9.8".to_string(), original };
        for (said, line) in [
            (Said::Saving, "saving the clip"),
            (Said::SavedStill("a.mp4".to_string()), "saved a.mp4. The game's picture stands still. Set the game to borderless mode, so that Renver can record it."),
            (Said::Applied(Rest::All), "settings applied"),
            (Said::Applied(Rest::ExceptRestart), "settings applied, except those that restart recording"),
            (Said::Applied(Rest::Stopped), "settings applied, recording stopped until a game starts"),
            (Said::Applied(Rest::ExceptRestartOrStop), "settings applied, except those that restart or stop recording"),
            (Said::Applied(Rest::ExceptStop), "settings applied, except those that stop recording"),
            (Said::Capturing(name()), "capturing Paint until it closes"),
            (Said::Released(name()), "stopped capturing Paint"),
            (Said::Remembered(name()), "Paint is captured by itself the next time it opens"),
            (Said::Forgotten(name()), "Paint is not captured by itself any more"),
            (Said::NoWindow, "no window was being captured"),
            (Said::CopiesNone, "no small copies were left to cancel"),
            (Said::FilmTo("/a/b.mp4".to_string()), "recording to /a/b.mp4"),
            (Said::FilmStopped, "recording stopped, saving it"),
            (Said::FilmStarted, "Recording started"),
            (copy(Original::Unsaid), "Small copy saved: /a/b_10MB.mp4 (9.8 MB)"),
            (copy(Original::Kept), "Small copy saved: /a/b_10MB.mp4 (9.8 MB). The original is kept, because parts of it could not be read."),
            (copy(Original::Deleted), "Small copy saved: /a/b_10MB.mp4 (9.8 MB). The original is deleted."),
        ] {
            assert_eq!(said.english(), line);
        }
    }

    #[test]
    fn a_capital_and_a_full_stop_change_nothing() {
        for said in samples() {
            let line = said.english();
            // At these ends stands a value, and the full stop is one of its own.
            let ends_in_a_value = matches!(said, Said::Saved(_) | Said::Released(_) | Said::FilmTo(_));
            // And here a value begins the line.
            let begins_with_a_value = matches!(said, Said::Remembered(_) | Said::Forgotten(_));
            if !ends_in_a_value {
                assert_eq!(Said::read(&format!("{}.", line.trim_end_matches('.'))), Some(said.clone()), "{line}");
            }
            if !begins_with_a_value {
                assert_eq!(Said::read(&(line[..1].to_uppercase() + &line[1..])), Some(said.clone()), "{line}");
                assert_eq!(Said::read(&(line[..1].to_lowercase() + &line[1..])), Some(said.clone()), "{line}");
            }
        }
    }

    #[test]
    fn a_line_that_goes_on_is_not_half_read() {
        for line in [
            "",
            "settings applied, but recording did not start again: no card",
            "settings applied, and more",
            "capturing Paint",
            "cancelled many small copies, the clips are kept",
            "cancelled 1 small copies, the clips are kept",
            "cancelled 3 small copies",
            "Small copy saved: /a/b.mp4",
            "Small copy saved: /a/b.mp4 (big MB)",
            "Small copy saved: /a/b.mp4 (9.8 MB). The original could not be deleted: Permission denied (os error 13)",
            "No small copy of /a/b.mp4: it does not fit into 10 MB. The original is kept.",
            "saved",
            "recorded /a/b.mp4",
        ] {
            assert_eq!(Said::read(line), None, "{line}");
        }
    }

    /// The panel shows the line itself in English, so the entry has to say the
    /// same, or a player who changes the language reads something else.
    #[test]
    fn the_english_entries_say_what_the_lines_say() {
        for said in samples() {
            let (line, sentence) = (said.english(), said.sentence(Texts::of(Lang::En)));
            assert!(same(&sentence, &line), "{sentence:?} and {line:?}");
        }
    }
}
