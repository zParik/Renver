//! When to record: follows the running games, keeps a recording for the one
//! that was found or chosen, saves clips and tells the player.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::games::{Game, Libraries, game_of, plain, stem};
use crate::keys::Combo;
use crate::processes::{self, Held, Process};
use crate::recorder::Recorder;
use crate::settings::{Settings, ignored};
use crate::video::{BORDERLESS, hint};
use crate::window::Window;
use crate::{libraries, log};

/// How often to look for games and at the config file.
const LOOK_EVERY: Duration = Duration::from_secs(2);
/// How often to ask the stores what is installed.
const LIBRARIES_EVERY: Duration = Duration::from_secs(60);
/// How long recording goes on after the game is gone, so that a launcher can
/// hand over to it.
const STOP_DELAY: Duration = Duration::from_secs(10);
/// How long to wait before the next try after recording failed.
const RETRY_DELAY: Duration = Duration::from_secs(15);
/// A recording that keeps breaking off is reported once in this time.
const REPORT_EVERY: Duration = Duration::from_secs(60);
/// How long quitting waits for the recorder, and for clips that are still
/// being written.
const QUIT_PATIENCE: Duration = Duration::from_secs(10);
const SAVE_PATIENCE: Duration = Duration::from_secs(60);

const NO_GAME: &str = "no game is running";

pub enum Event {
    /// Write the buffer to a clip.
    Save,
    Quit,
    /// Record the program with this path now, whatever the config says.
    RecordUntilClosed(PathBuf),
    /// Add the program with this path to the config.
    AlwaysRecord(PathBuf),
}

/// What the player sees and hears. Called from several threads.
pub trait Ui: Send + Sync {
    /// A clip is complete. `note` is what may be wrong with it.
    fn saved(&self, path: &Path, note: Option<&str>);
    /// A save gave no clip.
    fn failed(&self, reason: &str);
    /// Something else the player should know.
    fn tell(&self, text: &str);
    /// What Renver does at the moment, in one line. Called when it changes.
    fn state(&self, text: &str);
    /// The key that saves, at start and when it changes.
    fn save_key(&self, key: Option<Combo>);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Keep,
    /// Record this one, in place of any other.
    Start(Game),
    Stop,
}

/// Decides which game is recorded.
#[derive(Default)]
pub struct Follow {
    current: Option<Current>,
}

struct Current {
    game: Game,
    last_seen: Instant,
    by_hand: bool,
}

impl Follow {
    pub fn game(&self) -> Option<&Game> {
        self.current.as_ref().map(|current| &current.game)
    }

    /// Whether the player chose what is recorded.
    pub fn by_hand(&self) -> bool {
        self.current.as_ref().is_some_and(|current| current.by_hand)
    }

    /// Takes in the programs that run now: all games, and the chosen program.
    pub fn scan(&mut self, now: Instant, running: &[Game]) -> Step {
        if let Some(current) = &mut self.current {
            let is_it = |game: &Game| if current.by_hand { same_program(&game.exe, &current.game.exe) } else { game.name == current.game.name };
            if running.iter().any(is_it) {
                current.last_seen = now;
                return Step::Keep;
            }
            let gone = now.saturating_duration_since(current.last_seen) >= STOP_DELAY;
            // Another game takes over at once, but not from the player's choice.
            if !gone && (current.by_hand || running.is_empty()) {
                return Step::Keep;
            }
        }
        match running.first() {
            Some(game) => self.start(now, game.clone(), false),
            None if self.current.take().is_some() => Step::Stop,
            None => Step::Keep,
        }
    }

    /// The player chose `game`. `recorded` are the programs in the recording.
    pub fn choose(&mut self, now: Instant, game: Game, recorded: &[&str]) -> Step {
        if let Some(current) = &mut self.current
            && (same_program(&game.exe, &current.game.exe) || recorded.iter().any(|exe| same_program(exe, &game.exe)))
        {
            // The name stays, and with it the folder of the clips.
            (current.game.exe, current.last_seen, current.by_hand) = (game.exe, now, true);
            return Step::Keep;
        }
        self.start(now, game, true)
    }

    fn start(&mut self, now: Instant, game: Game, by_hand: bool) -> Step {
        self.current = Some(Current { game: game.clone(), last_seen: now, by_hand });
        Step::Start(game)
    }
}

/// When to try to record, and what to say when it does not work.
#[derive(Default)]
struct Attempts {
    /// Not before this time.
    retry_at: Option<Instant>,
    /// Why the last start failed.
    failure: Option<String>,
    /// When a recording last ended by itself.
    ended_at: Option<Instant>,
}

impl Attempts {
    fn due(&self, now: Instant) -> bool {
        self.retry_at.is_none_or(|at| now >= at)
    }

    /// Another game, or none: earlier failures no longer count.
    fn reset(&mut self) {
        (self.retry_at, self.failure) = (None, None);
    }

    fn started(&mut self) {
        self.reset();
    }

    /// Returns what the player is told: once, not at every retry.
    fn failed(&mut self, now: Instant, error: String) -> Option<String> {
        self.retry_at = Some(now + RETRY_DELAY);
        let told = self.failure.as_ref() == Some(&error);
        let text = (!told).then(|| format!("Cannot record: {error}"));
        self.failure = Some(error);
        text
    }

    /// A recording ended by itself. With `restart_now` a new one is likely to
    /// work at once. Returns what the player is told.
    fn ended(&mut self, now: Instant, restart_now: bool) -> Option<&'static str> {
        let since = self.ended_at.replace(now).map(|last| now.saturating_duration_since(last));
        let first = since.is_none_or(|since| since >= if restart_now { RETRY_DELAY } else { REPORT_EVERY });
        self.retry_at = (!restart_now || !first).then(|| now + RETRY_DELAY);
        first.then_some(match restart_now {
            true => "The recording had to start over, so the buffer is empty again.",
            false => "The recording broke off and starts again in a moment. The buffer is empty again. The log says why.",
        })
    }
}

/// Tells the player how a save went. `frozen` and `captured` are how the
/// recording was at that time: the picture stood still, and there was one.
fn answer(ui: &dyn Ui, result: Result<PathBuf, String>, frozen: bool, captured: bool) {
    match result {
        Ok(path) => {
            log!("saved {}", path.display());
            ui.saved(&path, frozen.then(|| hint(true)));
        }
        Err(error) => {
            log!("not saved: {error}");
            // Without any picture that is why there is no clip.
            match frozen && !captured {
                true => ui.failed(&format!("{error}. {BORDERLESS}")),
                false => ui.failed(&error),
            }
        }
    }
}

fn same_program(one: &str, other: &str) -> bool {
    plain(one) == plain(other)
}

/// What `find` says about a process. It can own windows of several classes,
/// such as a console beside the game, and each may be the one that tells.
fn game_in(process: &Process, windows: &[Window], find: &mut impl FnMut(&str, &str) -> Option<Game>) -> Option<Game> {
    let own = windows.iter().filter(|window| window.pid == process.pid);
    own.map(|window| window.class.as_str()).chain([""]).find_map(|class| find(&process.exe, class))
}

/// The games that have a window, the one in front first.
fn in_front(processes: &[Process], windows: &[Window], mut find: impl FnMut(&str, &str) -> Option<Game>) -> Vec<Game> {
    let owner = |window: &Window| processes.iter().find(|process| process.pid == window.pid);
    windows.iter().filter_map(|window| find(&owner(window)?.exe, &window.class)).collect()
}

/// The processes of `game`. `held` are those it had before: a minimised window
/// is not in `windows`, and without it nothing tells a game in Java.
fn members(game: &Game, by_hand: bool, processes: &[Process], windows: &[Window], held: &[u32], mut find: impl FnMut(&str, &str) -> Option<Game>) -> Vec<u32> {
    let belongs = |process: &&Process| match by_hand {
        true => same_program(&process.exe, &game.exe),
        false => held.contains(&process.pid) || game_in(process, windows, &mut find).is_some_and(|found| found.name == game.name),
    };
    processes.iter().filter(belongs).map(|process| process.pid).collect()
}

/// Whether Windows says nothing about any of these processes, so that they
/// cannot be kept open either.
fn denied(pids: &[u32], processes: &[Process]) -> bool {
    let mut own = processes.iter().filter(|process| pids.contains(&process.pid)).peekable();
    own.peek().is_some() && own.all(|process| process.created == 0)
}

/// The program with the path `exe` as a game, if it runs.
fn chosen(exe: &str, processes: &[Process], windows: &[Window], mut find: impl FnMut(&str, &str) -> Option<Game>) -> Option<Game> {
    let own: Vec<_> = processes.iter().filter(|process| same_program(&process.exe, exe)).collect();
    let first = own.first()?;
    let known = own.iter().find_map(|process| game_in(process, windows, &mut find));
    Some(known.unwrap_or_else(|| Game { name: stem(&first.exe), exe: first.exe.clone() }))
}

/// What wakes the session.
enum Note {
    From(Event),
    /// The start of the recording with this number is done.
    Started(u64, Result<Recorder, String>),
    Stopped,
    /// A save has ended, whatever came of it.
    SaveEnded,
    /// From a running recorder.
    Tell(String),
}

/// Reports the end of a save when dropped, so that a crash counts as one.
struct Saving(Sender<Note>);

impl Drop for Saving {
    fn drop(&mut self) {
        let _ = self.0.send(Note::SaveEnded);
    }
}

enum Stage {
    Idle,
    /// A recorder starts or stops on a thread of its own, which can take
    /// seconds. Its note ends this stage.
    Busy,
    Running(Recorder),
}

struct Session {
    ui: Arc<dyn Ui>,
    notes: Sender<Note>,
    settings: Settings,
    libraries: Libraries,
    libraries_at: Option<Instant>,
    /// What `game_of` said about a program and a window class, until the
    /// libraries or the config change.
    known: HashMap<(String, String), Option<Game>>,
    follow: Follow,
    attempts: Attempts,
    stage: Stage,
    /// Counts the games, to tell a start that nobody waits for any more.
    round: u64,
    /// The processes that are recorded.
    held: Vec<(u32, Held)>,
    saves: usize,
    /// What the player was last told.
    state: String,
    save_key: Option<Option<Combo>>,
}

/// Records until `Event::Quit`, or until nobody can send one.
pub fn run(events: Receiver<Event>, ui: Arc<dyn Ui>) {
    run_with(&Config::path(), events, ui);
}

/// The same with a config file of the caller's choice.
pub fn run_with(config: &Path, events: Receiver<Event>, ui: Arc<dyn Ui>) {
    let (sender, notes) = mpsc::channel();
    // One queue for all, so that nothing has to be asked again and again.
    let forward = sender.clone();
    std::thread::spawn(move || {
        while let Ok(event) = events.recv() {
            if forward.send(Note::From(event)).is_err() {
                return;
            }
        }
        let _ = forward.send(Note::From(Event::Quit));
    });

    let mut session = Session {
        ui,
        notes: sender,
        settings: Settings::new(config.to_path_buf()),
        libraries: Libraries::default(),
        libraries_at: None,
        known: HashMap::new(),
        follow: Follow::default(),
        attempts: Attempts::default(),
        stage: Stage::Idle,
        round: 0,
        held: Vec::new(),
        saves: 0,
        state: String::new(),
        save_key: None,
    };
    session.read_settings();
    for name in ignored(&session.settings.config) {
        log!("{name} has no effect on Windows");
    }
    let mut next_look = Instant::now();
    loop {
        match notes.recv_timeout(next_look.saturating_duration_since(Instant::now())) {
            Ok(Note::From(Event::Quit)) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(note) => session.take(note),
            Err(RecvTimeoutError::Timeout) => {
                session.look();
                next_look = Instant::now() + LOOK_EVERY;
            }
        }
        session.advance();
    }
    session.quit(&notes);
}

impl Session {
    fn take(&mut self, note: Note) {
        match note {
            Note::From(Event::Save) => self.save(),
            Note::From(Event::RecordUntilClosed(exe)) => self.record_until_closed(&exe.to_string_lossy()),
            Note::From(Event::AlwaysRecord(exe)) => self.always_record(&exe.to_string_lossy()),
            Note::From(Event::Quit) => {}
            Note::Started(round, result) => self.started(round, result),
            Note::Stopped => self.stage = Stage::Idle,
            Note::SaveEnded => self.saves -= 1,
            Note::Tell(text) => self.ui.tell(&text),
        }
    }

    fn read_settings(&mut self) {
        match self.settings.refresh() {
            Some(Ok(())) => {
                log!("the config file was read");
                self.known.clear();
            }
            Some(Err(error)) => {
                log!("the config file is not used: {error}");
                self.ui.tell(&format!("Renver cannot use the config file and keeps the settings it has. Please correct it. {error}"));
            }
            None => {}
        }
        // `Config` has checked the key.
        let key = Combo::parse(&self.settings.config.save_key).ok().flatten();
        if self.save_key.as_ref() != Some(&key) {
            self.ui.save_key(key.clone());
            self.save_key = Some(key);
        }
    }

    /// Calls `with` with a `game_of` that remembers.
    fn finding<T>(&mut self, with: impl FnOnce(&mut dyn FnMut(&str, &str) -> Option<Game>) -> T) -> T {
        let (known, libraries, config) = (&mut self.known, &self.libraries, &self.settings.config);
        with(&mut |exe, class| known.entry((exe.to_string(), class.to_string())).or_insert_with(|| game_of(exe, class, libraries, config)).clone())
    }

    /// Looks at the config file and at what runs.
    fn look(&mut self) {
        self.read_settings();
        if self.libraries_at.is_none_or(|at| at.elapsed() >= LIBRARIES_EVERY) {
            self.libraries = libraries::read();
            self.libraries_at = Some(Instant::now());
            // Also so that programs that are long gone are forgotten.
            self.known.clear();
        }
        let (processes, windows) = (processes::list(), processes::windows());
        self.hold(&processes, &windows);
        let mut running = self.finding(|find| in_front(&processes, &windows, find));
        // As long as its processes run: a minimised game has no window.
        if !self.held.is_empty() {
            running.extend(self.follow.game().cloned());
        }
        let step = self.follow.scan(Instant::now(), &running);
        self.apply(step, &processes, &windows);
    }

    /// Finds the processes of the recorded game and keeps them open, so that
    /// Windows gives their ids to no other program meanwhile.
    fn hold(&mut self, processes: &[Process], windows: &[Window]) {
        let Some(game) = self.follow.game().cloned() else { return };
        let by_hand = self.follow.by_hand();
        let before: Vec<u32> = self.held.iter().map(|(pid, _)| *pid).collect();
        let running: Vec<u32> = self.held.iter().filter(|(_, held)| held.runs()).map(|(pid, _)| *pid).collect();
        let pids = self.finding(|find| members(&game, by_hand, processes, windows, &running, find));

        let mut old = std::mem::take(&mut self.held);
        for process in processes.iter().filter(|process| pids.contains(&process.pid)) {
            // The one that is held stays held, unless it ended and another
            // process has its id.
            let kept = old.iter().position(|(pid, held)| *pid == process.pid && held.runs()).map(|at| old.swap_remove(at).1);
            self.held.extend(kept.or_else(|| Held::open(process)).map(|held| (process.pid, held)));
        }
        let now: Vec<u32> = self.pids();
        if now != before {
            log!("the processes of {} are {now:?}", game.name);
            if let Stage::Running(recorder) = &self.stage {
                recorder.set_game(&now);
            }
        }
        // Only here the old ones are closed: until now they were recorded.
        drop(old);
        if self.held.is_empty() && denied(&pids, processes) {
            let error = format!("Windows gives Renver no access to {}", game.name);
            if let Some(text) = self.attempts.failed(Instant::now(), error) {
                log!("{text}");
                self.ui.tell(&text);
            }
        }
    }

    fn pids(&self) -> Vec<u32> {
        self.held.iter().map(|(pid, _)| *pid).collect()
    }

    fn apply(&mut self, step: Step, processes: &[Process], windows: &[Window]) {
        match step {
            Step::Keep => return,
            Step::Start(game) => log!("the game is {}, {}", game.name, game.exe),
            Step::Stop => log!("the game is closed"),
        }
        self.round += 1;
        self.attempts.reset();
        self.stop_running();
        self.held.clear();
        self.hold(processes, windows);
    }

    /// Does what is due: replaces a recording that ended, starts one that is
    /// missing, and says how things are.
    fn advance(&mut self) {
        if matches!(&self.stage, Stage::Running(recorder) if !recorder.is_alive())
            && let Stage::Running(recorder) = std::mem::replace(&mut self.stage, Stage::Idle)
        {
            let restart_now = recorder.shared.restart_now.load(Ordering::Relaxed);
            if let Some(text) = self.attempts.ended(Instant::now(), restart_now) {
                self.ui.tell(text);
            }
            self.stop(recorder);
        }
        if matches!(self.stage, Stage::Idle) && !self.held.is_empty() && self.attempts.due(Instant::now()) {
            self.start();
        }
        let state = self.describe();
        if state != self.state {
            self.ui.state(&state);
            self.state = state;
        }
    }

    fn describe(&self) -> String {
        match (&self.stage, self.follow.game(), &self.attempts.failure) {
            (Stage::Running(recorder), Some(game), _) => format!("{}: {}", game.name, recorder.status()),
            (_, Some(_), Some(error)) => format!("Cannot record: {error}"),
            (_, Some(game), None) => format!("{}: the recording starts", game.name),
            (_, None, _) => format!("Not recording, {NO_GAME}"),
        }
    }

    fn start(&mut self) {
        self.stage = Stage::Busy;
        let (config, pids, round, notes) = (self.settings.config.clone(), self.pids(), self.round, self.notes.clone());
        std::thread::spawn(move || {
            let teller = notes.clone();
            // The recorder calls this between two frames, so it only leaves a
            // note.
            let tell = Arc::new(move |text: &str| drop(teller.send(Note::Tell(text.to_string()))));
            let result = catch_unwind(AssertUnwindSafe(|| Recorder::start(&config, &pids, tell)));
            let _ = notes.send(Note::Started(round, result.unwrap_or_else(|_| Err("the recorder crashed".to_string()))));
        });
    }

    fn started(&mut self, round: u64, result: Result<Recorder, String>) {
        self.stage = Stage::Idle;
        match result {
            // The game has changed meanwhile.
            Ok(recorder) if round != self.round => self.stop(recorder),
            Ok(recorder) => {
                log!("{}", recorder.status());
                // They may have changed meanwhile too.
                recorder.set_game(&self.pids());
                self.attempts.started();
                self.stage = Stage::Running(recorder);
            }
            Err(error) => {
                log!("cannot record: {error}");
                if round == self.round
                    && let Some(text) = self.attempts.failed(Instant::now(), error)
                {
                    self.ui.tell(&text);
                }
            }
        }
    }

    /// Ends the recording, if one runs. One that is just starting ends when it
    /// has started, because its round is over.
    fn stop_running(&mut self) {
        match std::mem::replace(&mut self.stage, Stage::Idle) {
            Stage::Running(recorder) => self.stop(recorder),
            other => self.stage = other,
        }
    }

    fn stop(&mut self, recorder: Recorder) {
        self.stage = Stage::Busy;
        // Now, and not when the thread gets to it: the ids it records are not
        // held after this.
        recorder.shared.stop.store(true, Ordering::Relaxed);
        let notes = self.notes.clone();
        std::thread::spawn(move || {
            recorder.stop();
            let _ = notes.send(Note::Stopped);
        });
    }

    fn save(&mut self) {
        let (recorder, game) = match (&self.stage, self.follow.game()) {
            (Stage::Running(recorder), Some(game)) => (recorder, game),
            (_, game) => {
                let reason = match (game, &self.attempts.failure) {
                    (None, _) => NO_GAME.to_string(),
                    (_, Some(error)) => format!("cannot record: {error}"),
                    (_, None) => "the recording is not running yet, try again in a few seconds".to_string(),
                };
                log!("not saved: {reason}");
                return self.ui.failed(&reason);
            }
        };
        let (frozen, captured) = (recorder.shared.frozen.load(Ordering::Relaxed), recorder.shared.has_picture.load(Ordering::Relaxed));
        let (ui, saving) = (self.ui.clone(), Saving(self.notes.clone()));
        self.saves += 1;
        recorder.save(&game.name, move |result| {
            // Dropped once the player knows.
            let _saving = saving;
            answer(&*ui, result, frozen, captured);
        });
    }

    fn record_until_closed(&mut self, exe: &str) {
        let (processes, windows) = (processes::list(), processes::windows());
        let Some(game) = self.finding(|find| chosen(exe, &processes, &windows, find)) else {
            log!("{exe} was chosen, but does not run");
            return self.ui.tell(&format!("{} is not running any more.", stem(exe)));
        };
        log!("{} is recorded until it closes", game.exe);
        let pids = self.pids();
        let recorded: Vec<&str> = processes.iter().filter(|process| pids.contains(&process.pid)).map(|process| process.exe.as_str()).collect();
        let step = self.follow.choose(Instant::now(), game, &recorded);
        self.apply(step, &processes, &windows);
    }

    fn always_record(&mut self, exe: &str) {
        match self.settings.always_record(exe) {
            Ok(()) => log!("{exe} was added to games in the config file"),
            Err(error) => {
                log!("{exe} was not added to the config file: {error}");
                self.ui.tell(&format!("{} was not added to the config file. {error}", stem(exe)));
            }
        }
    }

    /// Ends the recording, and waits for it and for clips that are still being
    /// written.
    fn quit(mut self, notes: &Receiver<Note>) {
        let asked = Instant::now();
        // A start that is under way is of no use any more.
        self.round += 1;
        self.stop_running();
        while self.saves > 0 || matches!(self.stage, Stage::Busy) {
            let patience = if self.saves > 0 { SAVE_PATIENCE } else { QUIT_PATIENCE };
            match notes.recv_timeout(patience.saturating_sub(asked.elapsed())) {
                // Too late for anything the player asks for.
                Ok(Note::From(_)) => {}
                Ok(note) => self.take(note),
                Err(_) => {
                    log!("quit without waiting any longer");
                    return;
                }
            }
        }
        log!("quit");
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::{Duration, Instant};

    use super::{Attempts, Event, Follow, Step, Ui, answer, chosen, denied, in_front, members, run_with};
    use crate::games::Game;
    use crate::keys::Combo;
    use crate::processes::Process;
    use crate::window::Window;

    const JAVA: &str = r"C:\Java\bin\javaw.exe";

    fn game(name: &str) -> Game {
        Game { name: name.to_string(), exe: format!(r"C:\{name}\{name}.exe") }
    }

    fn secs(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    #[test]
    fn a_game_starts_the_recording() {
        let (mut follow, now) = (Follow::default(), Instant::now());
        assert_eq!(follow.scan(now, &[]), Step::Keep);
        assert_eq!(follow.scan(now, &[game("a")]), Step::Start(game("a")));
        assert_eq!(follow.scan(now + secs(2), &[game("a")]), Step::Keep);
    }

    #[test]
    fn the_first_of_two_games_keeps_the_recording() {
        let (mut follow, now) = (Follow::default(), Instant::now());
        follow.scan(now, &[game("a")]);
        assert_eq!(follow.scan(now + secs(2), &[game("b"), game("a")]), Step::Keep);
        assert_eq!(follow.scan(now + secs(60), &[game("b"), game("a")]), Step::Keep);
        assert_eq!(follow.game(), Some(&game("a")));
        assert_eq!(follow.scan(now + secs(62), &[game("b")]), Step::Start(game("b")));
    }

    #[test]
    fn a_game_that_is_gone_for_ten_seconds_ends_the_recording() {
        let (mut follow, now) = (Follow::default(), Instant::now());
        follow.scan(now, &[game("a")]);
        assert_eq!(follow.scan(now + secs(9), &[]), Step::Keep);
        assert_eq!(follow.game(), Some(&game("a")));
        assert_eq!(follow.scan(now + secs(10), &[]), Step::Stop);
        assert_eq!(follow.game(), None);
        assert_eq!(follow.scan(now + secs(12), &[]), Step::Keep);
    }

    #[test]
    fn the_same_name_within_ten_seconds_keeps_the_recording() {
        let (mut follow, now) = (Follow::default(), Instant::now());
        follow.scan(now, &[game("a")]);
        follow.scan(now + secs(8), &[]);
        // A launcher handed over to the game.
        let other = Game { exe: r"C:\a\bin\game.exe".to_string(), ..game("a") };
        assert_eq!(follow.scan(now + secs(9), &[other]), Step::Keep);
        // The ten seconds begin again.
        assert_eq!(follow.scan(now + secs(18), &[]), Step::Keep);
        assert_eq!(follow.scan(now + secs(19), &[]), Step::Stop);
    }

    #[test]
    fn another_game_within_ten_seconds_starts_at_once() {
        let (mut follow, now) = (Follow::default(), Instant::now());
        follow.scan(now, &[game("a")]);
        assert_eq!(follow.scan(now + secs(3), &[game("b")]), Step::Start(game("b")));
        assert_eq!(follow.scan(now + secs(5), &[game("b")]), Step::Keep);
    }

    #[test]
    fn a_chosen_program_replaces_the_game_and_wins_over_others() {
        let (mut follow, now) = (Follow::default(), Instant::now());
        follow.scan(now, &[game("a")]);
        assert_eq!(follow.choose(now, game("tool"), &[&game("a").exe]), Step::Start(game("tool")));
        assert!(follow.by_hand());
        assert_eq!(follow.scan(now + secs(2), &[game("a"), game("tool")]), Step::Keep);
        // Not one of the same name either: the program counts.
        let twin = Game { exe: r"D:\tool.exe".to_string(), ..game("tool") };
        assert_eq!(follow.scan(now + secs(11), &[game("a"), twin.clone()]), Step::Keep);
        assert_eq!(follow.scan(now + secs(12), &[twin]).clone(), Step::Start(Game { exe: r"D:\tool.exe".to_string(), ..game("tool") }));
    }

    #[test]
    fn a_chosen_program_ends_after_ten_seconds_and_the_search_goes_on() {
        let (mut follow, now) = (Follow::default(), Instant::now());
        follow.choose(now, game("tool"), &[]);
        follow.scan(now + secs(2), &[game("tool")]);
        assert_eq!(follow.scan(now + secs(11), &[]), Step::Keep);
        assert_eq!(follow.scan(now + secs(12), &[]), Step::Stop);
        assert!(!follow.by_hand());
        assert_eq!(follow.scan(now + secs(14), &[game("a")]), Step::Start(game("a")));
        assert!(!follow.by_hand());
    }

    #[test]
    fn a_second_choice_replaces_the_first() {
        let (mut follow, now) = (Follow::default(), Instant::now());
        follow.choose(now, game("tool"), &[]);
        assert_eq!(follow.choose(now, game("other"), &[&game("tool").exe]), Step::Start(game("other")));
        assert_eq!(follow.scan(now + secs(2), &[game("tool"), game("other")]), Step::Keep);
        assert_eq!(follow.game(), Some(&game("other")));
    }

    #[test]
    fn choosing_what_is_recorded_keeps_the_buffer() {
        let (mut follow, now) = (Follow::default(), Instant::now());
        follow.scan(now, &[game("a")]);
        let same = Game { name: "A".to_string(), exe: r"c:/A/A.EXE".to_string() };
        assert_eq!(follow.choose(now, same, &[]), Step::Keep);
        assert!(follow.by_hand());
        // Its clips stay in one folder.
        assert_eq!(follow.game().unwrap().name, "a");

        // The same for another program of the game that is recorded.
        let mut follow = Follow::default();
        follow.scan(now, &[game("a")]);
        let part = Game { exe: r"C:\a\bin\game.exe".to_string(), ..game("a") };
        assert_eq!(follow.choose(now, part.clone(), &[&game("a").exe, &part.exe]), Step::Keep);
        assert_eq!(follow.scan(now + secs(2), &[part]), Step::Keep);
    }

    fn process(pid: u32, exe: &str) -> Process {
        Process { pid, parent: 0, created: 0, exe: exe.to_string() }
    }

    fn window(pid: u32, class: &str) -> Window {
        Window { id: 1, pid, class: class.to_string(), width: 1, height: 1, fullscreen: false, focused: false }
    }

    /// Games are what is in `C:\Games`, and Java with the right window.
    fn find(exe: &str, class: &str) -> Option<Game> {
        let name = if exe.starts_with(r"C:\Games\") {
            "Celeste"
        } else if exe == JAVA && class == "GLFW30" {
            "Minecraft"
        } else {
            return None;
        };
        Some(Game { name: name.to_string(), exe: exe.to_string() })
    }

    #[test]
    fn games_are_the_programs_that_own_a_window() {
        let processes = [process(1, r"C:\Games\a.exe"), process(2, JAVA), process(3, r"C:\x.exe"), process(4, JAVA)];
        // The console of a game in Java comes first, and says nothing.
        let windows = [window(3, "x"), window(2, "ConsoleWindowClass"), window(2, "GLFW30"), window(4, "SunAwtFrame"), window(9, "gone")];
        let names: Vec<_> = in_front(&processes, &windows, find).into_iter().map(|game| game.name).collect();
        assert_eq!(names, ["Minecraft"]);
    }

    #[test]
    fn all_processes_of_a_game_belong_to_it() {
        let processes = [process(1, r"C:\Games\a.exe"), process(2, r"C:\Games\b.exe"), process(3, r"C:\x.exe")];
        let celeste = find(r"C:\Games\a.exe", "").unwrap();
        // Also those without a window.
        assert_eq!(members(&celeste, false, &processes, &[window(1, "x")], &[], find), [1, 2]);
    }

    #[test]
    fn a_minimised_game_in_java_still_belongs_to_the_recording() {
        let processes = [process(2, JAVA), process(4, JAVA)];
        let minecraft = find(JAVA, "GLFW30").unwrap();
        assert_eq!(members(&minecraft, false, &processes, &[window(2, "GLFW30"), window(4, "SunAwtFrame")], &[], find), [2]);
        assert_eq!(members(&minecraft, false, &processes, &[], &[2], find), [2]);
    }

    #[test]
    fn a_chosen_program_is_all_processes_with_its_path() {
        let processes = [process(1, r"C:\Games\a.exe"), process(2, r"C:\Games\b.exe"), process(3, r"c:\games\A.exe")];
        let celeste = find(r"C:\Games\a.exe", "").unwrap();
        assert_eq!(members(&celeste, true, &processes, &[], &[2], find), [1, 3]);
    }

    #[test]
    fn a_game_that_windows_keeps_closed_is_noticed() {
        let seen = Process { created: 5, ..process(1, "a.exe") };
        let processes = [seen, process(2, "b.exe")];
        assert!(!denied(&[], &processes) && !denied(&[1], &processes));
        assert!(denied(&[2], &processes));
        // One that can be recorded is enough.
        assert!(!denied(&[1, 2], &processes));
    }

    #[test]
    fn a_chosen_program_has_the_name_of_its_game_or_file() {
        let processes = [process(1, r"C:\Games\a.exe"), process(2, JAVA), process(3, r"C:\Tools\Paint.EXE")];
        let windows = [window(2, "ConsoleWindowClass"), window(2, "GLFW30")];
        let name = |exe: &str| chosen(exe, &processes, &windows, find).map(|game| game.name);
        assert_eq!(name(r"C:\Games\a.exe").as_deref(), Some("Celeste"));
        assert_eq!(name(JAVA).as_deref(), Some("Minecraft"));
        assert_eq!(name(r"c:\tools\paint.exe").as_deref(), Some("Paint"));
        assert_eq!(name(r"C:\Tools\closed.exe"), None);
    }

    #[test]
    fn a_failed_start_is_told_once_and_tried_again_after_fifteen_seconds() {
        let (mut attempts, now) = (Attempts::default(), Instant::now());
        assert!(attempts.due(now));
        assert_eq!(attempts.failed(now, "no GPU".to_string()).as_deref(), Some("Cannot record: no GPU"));
        assert!(!attempts.due(now + secs(14)) && attempts.due(now + secs(15)));
        assert_eq!(attempts.failed(now + secs(15), "no GPU".to_string()), None);
        assert!(attempts.failed(now + secs(30), "no memory".to_string()).is_some());
    }

    #[test]
    fn a_lost_graphics_device_starts_the_recording_over_at_once() {
        let (mut attempts, now) = (Attempts::default(), Instant::now());
        assert!(attempts.ended(now, true).unwrap().contains("buffer"));
        assert!(attempts.due(now));
        // One that is lost again and again must not keep the computer busy.
        attempts.started();
        assert_eq!(attempts.ended(now + secs(3), true), None);
        assert!(!attempts.due(now + secs(17)) && attempts.due(now + secs(18)));
        attempts.started();
        assert!(attempts.ended(now + secs(300), true).is_some() && attempts.due(now + secs(300)));
    }

    #[test]
    fn a_recording_that_ended_with_an_error_waits_before_it_starts_again() {
        let (mut attempts, now) = (Attempts::default(), Instant::now());
        assert!(attempts.ended(now, false).is_some());
        assert!(!attempts.due(now + secs(14)) && attempts.due(now + secs(15)));
    }

    /// Notes what the player would be told.
    #[derive(Default)]
    struct Notes(Mutex<Vec<String>>);

    impl Notes {
        fn add(&self, text: String) {
            self.0.lock().unwrap().push(text);
        }

        fn starting(&self, with: &str) -> Vec<String> {
            self.0.lock().unwrap().iter().filter(|note| note.starts_with(with)).cloned().collect()
        }
    }

    impl Ui for Notes {
        fn saved(&self, path: &Path, note: Option<&str>) {
            self.add(format!("saved {} {}", path.display(), note.unwrap_or("-")));
        }

        fn failed(&self, reason: &str) {
            self.add(format!("failed {reason}"));
        }

        fn tell(&self, text: &str) {
            self.add(format!("tell {text}"));
        }

        fn state(&self, text: &str) {
            self.add(format!("state {text}"));
        }

        fn save_key(&self, key: Option<Combo>) {
            self.add(format!("key {}", key.map(|key| key.spaced()).unwrap_or_default()));
        }
    }

    #[test]
    fn a_clip_with_a_still_picture_comes_with_a_note() {
        let notes = Notes::default();
        answer(&notes, Ok(PathBuf::from("a.mp4")), true, true);
        answer(&notes, Ok(PathBuf::from("b.mp4")), false, true);
        let saved = notes.starting("saved");
        assert!(saved[0].contains("stands still") && saved[0].contains("borderless"), "{saved:?}");
        assert_eq!(saved[1], "saved b.mp4 -");
    }

    #[test]
    fn a_game_that_never_gave_a_picture_gets_the_hint_with_the_failure() {
        let notes = Notes::default();
        answer(&notes, Err("nothing yet".to_string()), true, false);
        answer(&notes, Err("nothing yet".to_string()), false, false);
        // Not the reason when the disk is full.
        answer(&notes, Err("disk full".to_string()), true, true);
        let failed = notes.starting("failed");
        assert!(failed[0].starts_with("failed nothing yet. ") && failed[0].contains("borderless") && !failed[0].contains("still"), "{failed:?}");
        assert_eq!(failed[1..], ["failed nothing yet", "failed disk full"]);
    }

    /// What the player is told when `events` have come before the first look.
    fn told(name: &str, config: &str, events: Vec<Event>) -> (Arc<Notes>, String) {
        let dir = std::env::temp_dir().join(format!("renver-session-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, config).unwrap();
        let (sender, receiver) = mpsc::channel();
        events.into_iter().for_each(|event| sender.send(event).unwrap());
        let notes = Arc::new(Notes::default());
        run_with(&path, receiver, notes.clone());
        let config = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        (notes, config)
    }

    #[test]
    fn a_save_without_a_game_fails_once() {
        let (notes, _) = told("save", "save_key = \"CTRL+F8\"\n", vec![Event::Save, Event::Quit]);
        assert_eq!(notes.starting("failed"), ["failed no game is running"]);
        assert_eq!(notes.starting("key"), ["key CTRL + F8"]);
        assert_eq!(notes.starting("tell"), Vec::<String>::new());
    }

    #[test]
    fn a_broken_config_is_told_once_with_the_reason() {
        let (notes, _) = told("broken", "fps = 1000\n", vec![Event::Save, Event::Save, Event::Quit]);
        let told = notes.starting("tell");
        assert!(told.len() == 1 && told[0].contains("fps must be between 1 and 240, not 1000"), "{told:?}");
        assert_eq!(notes.starting("key"), ["key CTRL + F10"]);
    }

    #[test]
    fn a_program_can_be_added_to_the_config() {
        let exe = PathBuf::from(r"C:\Games\osu!\osu!.exe");
        let (notes, config) = told("always", "# mine\n", vec![Event::AlwaysRecord(exe.clone()), Event::Quit]);
        assert!(config.contains("# mine") && config.contains("games = ['C:\\Games\\osu!\\osu!.exe']"), "{config}");
        assert_eq!(notes.starting("tell"), Vec::<String>::new());

        let (notes, config) = told("always-broken", "fps = \n", vec![Event::AlwaysRecord(exe), Event::Quit]);
        assert_eq!(config, "fps = \n");
        // Once for the start, and once for what the player asked for.
        assert_eq!(notes.starting("tell").len(), 2);
    }

    #[test]
    fn a_program_that_is_closed_cannot_be_chosen() {
        let (notes, config) = told("closed", "", vec![Event::RecordUntilClosed(r"C:\Tools\Paint.exe".into()), Event::Save, Event::Quit]);
        assert_eq!(notes.starting("tell"), ["tell Paint is not running any more."]);
        assert_eq!(notes.starting("failed"), ["failed no game is running"]);
        assert_eq!(config, "");
    }
}
