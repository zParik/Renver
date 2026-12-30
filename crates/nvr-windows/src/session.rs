//! When to record: follows the running games, keeps a recording for the one
//! that was found or chosen, saves clips and tells the player.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use crate::child;
use crate::compress::{self, Compressor};
use crate::config::{Config, Scope};
use crate::detectable::{self, List};
use crate::hotkeys::{Action, Clip};
use crate::games::{Game, Libraries, game_of, is_tool, listed, plain};
use crate::keys::Combo;
use crate::processes::{self, Held, NotHeld, Process};
use crate::recorder::Recorder;
use crate::settings::{Settings, one_line};
use crate::video::{BORDERLESS, hint};
use crate::window::{View, Window};
use crate::{front, libraries, log, paths, voice};
use nvr_core::overlay::panel::Status;
use nvr_core::voice::Listening;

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
const NO_SCREENSHOT: &str = "Screenshot not saved";

/// Folder of the clips that are saved while no game runs.
const DESKTOP_FOLDER: &str = "Desktop";

pub enum Event {
    /// Write the buffer, or the end of it, to a clip.
    Save(Clip),
    /// Save the picture that is recorded at the moment.
    Screenshot,
    /// Start recording to a file, or end the recording that runs.
    Film,
    Quit,
    /// Record the program with this path now, whatever the config says.
    RecordUntilClosed(PathBuf),
    /// End what `RecordUntilClosed` started and look for games again. Does
    /// nothing without it.
    StopCapturing,
    /// Record the program with this path whenever it runs, or no longer. Goes
    /// into the config file, and leaves alone what is being recorded.
    Autodetect(PathBuf, bool),
    /// Write these settings into the config file, as far as the scope covers
    /// them, and use them. Only `Scope::All` starts a recording over.
    Change(Box<Config>, Scope, Done),
    /// Make none of the small copies that are left.
    CancelCopies,
    /// The phrase that saves a clip was recorded again.
    NewPhrase,
    /// The panel records the phrase: saying it is no wish for a clip for some
    /// seconds.
    Hush,
}

/// Told on the session's thread what became of a change, so it must not wait.
/// Returns whether somebody is still there to hear it.
pub type Done = Box<dyn FnOnce(Result<String, String>) -> bool + Send>;

/// What Renver does at the moment.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// In one line, for the player.
    pub text: String,
    /// The same without the name of the game.
    pub detail: String,
    /// `detail` as a code, for the panel. `None` until the session has said
    /// how things are.
    pub status: Option<Status>,
    /// Seconds in the buffer, while something is recorded.
    pub buffered: Option<u32>,
    /// Seconds in the file that the player records, if there is one.
    pub filmed: Option<u32>,
    /// The settings of the config file, and those a recording runs with.
    pub config: Config,
    pub applied: Config,
    /// Why the clips have no input overlay although it is on.
    pub input_problem: Option<String>,
    /// Why the phrase that saves a clip is not listened for although it is on.
    pub voice_problem: Option<String>,
    /// Whether a whole display is recorded, and not a window.
    pub whole: bool,
    /// The program that is recorded, or about to be.
    pub program: Option<Recorded>,
    /// `games` of the config file.
    pub games: Vec<String>,
    /// The folder of the clips.
    pub clips: PathBuf,
    /// Whether the programs that make small copies are there.
    pub compress: bool,
    /// How many clips wait for one, with the one that is being made.
    pub copies: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    /// What the player knows it as.
    pub name: String,
    /// Its full path.
    pub exe: String,
    /// Whether the player picked it. `Event::StopCapturing` ends only that.
    pub by_hand: bool,
    /// Whether it is in `games` in the config file.
    pub in_games: bool,
    /// Whether it was found through `games` alone. Taken out of there, it is
    /// still recorded until it closes, but not found the next time.
    pub from_games: bool,
}

/// What the player sees and hears. Called from several threads.
pub trait Ui: Send + Sync {
    /// A clip is complete. `note` is what may be wrong with it.
    fn saved(&self, path: &Path, note: Option<&str>);
    /// A save gave no clip.
    fn failed(&self, reason: &str);
    /// Something else the player should know.
    fn tell(&self, text: &str);
    /// What Renver does at the moment. Called when it changes.
    fn state(&self, state: &State);
    /// The hotkeys in the order of `Action::ALL`, at start and when one of them
    /// changes. A state always comes before them.
    fn keys(&self, keys: [Option<Combo>; Action::COUNT]);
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

    /// The player no longer wants the program they chose.
    pub fn release(&mut self) -> Step {
        match self.current.take_if(|current| current.by_hand) {
            Some(_) => Step::Stop,
            None => Step::Keep,
        }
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
    /// How many looks in a row found the game out of reach.
    refusals: u32,
    /// When a recording last ended by itself.
    ended_at: Option<Instant>,
    /// When the player was last told that one had.
    told_at: Option<Instant>,
}

impl Attempts {
    fn due(&self, now: Instant) -> bool {
        self.retry_at.is_none_or(|at| now >= at)
    }

    /// Another game, or none: earlier failures no longer count.
    fn reset(&mut self) {
        (self.retry_at, self.failure, self.refusals) = (None, None, 0);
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

    /// A look found the game, but Windows does not let Renver hold any of its
    /// processes. Returns what the player is told: at the second look, because
    /// a process that is just starting or ending can refuse as well.
    fn refused(&mut self, now: Instant, game: &str) -> Option<String> {
        self.refusals += 1;
        if self.refusals < 2 {
            return None;
        }
        let text = self.failed(now, format!("Windows gives Renver no access to {game}"))?;
        Some(format!("{text}. If it was started as administrator, start it without that. If its anti-cheat is the reason, Renver cannot record this game."))
    }

    /// A look found the game within reach, or no game.
    fn granted(&mut self) {
        if std::mem::take(&mut self.refusals) >= 2 {
            self.reset();
        }
    }

    /// A recording ended by itself. With `restart_now` a new one is likely to
    /// work at once. Returns what the player is told.
    fn ended(&mut self, now: Instant, restart_now: bool) -> Option<&'static str> {
        let within = |last: Option<Instant>, time: Duration| last.is_some_and(|last| now.saturating_duration_since(last) < time);
        // One that breaks off at once again must not keep the computer busy.
        let again = within(self.ended_at.replace(now), RETRY_DELAY);
        self.retry_at = (!restart_now || again).then(|| now + RETRY_DELAY);
        let tell = !within(self.told_at, REPORT_EVERY);
        if tell {
            self.told_at = Some(now);
        }
        tell.then_some(match restart_now {
            true => "The recording had to start over, so the buffer is empty again.",
            false => "The recording broke off and starts again in a moment. The buffer is empty again. The log says why.",
        })
    }
}

/// Tells the player how a save went. `frozen` and `captured` are how the
/// recording was at that time: the picture stood still, and there was one.
fn answer(ui: &dyn Ui, result: Result<PathBuf, String>, frozen: bool, captured: bool, fullscreen: bool) {
    match result {
        Ok(path) => {
            log!("saved {}", path.display());
            ui.saved(&path, frozen.then(|| hint(true, fullscreen)).flatten());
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

/// The games that show a window, the one in front first. Suspended apps have
/// cloaked windows, and a minimised one has no picture to record yet.
fn in_front(processes: &[Process], windows: &[Window], mut find: impl FnMut(&str, &str) -> Option<Game>) -> Vec<Game> {
    let owner = |window: &Window| processes.iter().find(|process| process.pid == window.pid);
    windows.iter().filter(|window| window.view == View::Shown).filter_map(|window| find(&owner(window)?.exe, &window.class)).collect()
}

/// The processes of `game`. `held` are those it had before: while a game in
/// Java opens its window again, nothing else tells what it is.
fn members(game: &Game, by_hand: bool, processes: &[Process], windows: &[Window], held: &[u32], mut find: impl FnMut(&str, &str) -> Option<Game>) -> Vec<u32> {
    let belongs = |process: &&Process| match by_hand {
        true => same_program(&process.exe, &game.exe),
        false => held.contains(&process.pid) || game_in(process, windows, &mut find).is_some_and(|found| found.name == game.name),
    };
    processes.iter().filter(belongs).map(|process| process.pid).collect()
}

/// The programs that run now, for `Follow::scan`. `own` are the processes of
/// what is followed. A game goes on as long as one of them has a window: what
/// it leaves behind, such as a crash handler or a launcher in the tray, must
/// not keep the recording. A program that the player chose goes on until its
/// last process is gone.
fn running(follow: &Follow, own: &[u32], processes: &[Process], windows: &[Window], find: impl FnMut(&str, &str) -> Option<Game>) -> Vec<Game> {
    let mut running = in_front(processes, windows, find);
    let goes_on = if follow.by_hand() { !own.is_empty() } else { windows.iter().any(|window| own.contains(&window.pid)) };
    if goes_on {
        running.extend(follow.game().cloned());
    }
    running
}

/// The program with the path `exe` as a game, if it runs.
fn chosen(exe: &str, processes: &[Process], windows: &[Window], mut find: impl FnMut(&str, &str) -> Option<Game>) -> Option<Game> {
    let own: Vec<_> = processes.iter().filter(|process| same_program(&process.exe, exe)).collect();
    let first = own.first()?;
    let known = own.iter().find_map(|process| game_in(process, windows, &mut find));
    Some(known.unwrap_or_else(|| Game { name: front::name(Path::new(&first.exe)), exe: first.exe.clone(), from_games: false }))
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
    /// Discord's list, stored or new.
    Listed(List),
    /// The microphone heard the phrase that saves a clip.
    Heard,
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

/// Whether the player records to a file. `whole` says that this alone is why
/// anything is recorded, and then it is the whole display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filming {
    No,
    /// It starts as soon as the recording runs.
    Due { whole: bool },
    Runs { whole: bool },
}

struct Session {
    ui: Arc<dyn Ui>,
    notes: Sender<Note>,
    settings: Settings,
    libraries: Libraries,
    libraries_at: Option<Instant>,
    /// Discord's list, as soon as there is one.
    list: Option<List>,
    /// A newer one, kept aside while a game is followed: under another name, or
    /// without its entry, the game would seem to have ended.
    next_list: Option<List>,
    /// What `game_of` said about a program and a window class, until the
    /// libraries, the list or the config change.
    known: HashMap<(String, String), Option<Game>>,
    follow: Follow,
    attempts: Attempts,
    stage: Stage,
    film: Filming,
    /// Counts the games, to tell a start that nobody waits for any more.
    round: u64,
    /// The processes that are recorded.
    held: Vec<(u32, Held)>,
    /// More of its processes, which Windows does not let Renver hold.
    refused: Vec<u32>,
    saves: usize,
    /// What the player was last told.
    state: State,
    keys: Option<[Option<Combo>; Action::COUNT]>,
    /// The settings of the last recording that was started.
    recorded_with: Config,
    /// Whether a game is followed. Read by the thread that keeps the list.
    busy: Arc<AtomicBool>,
    /// Makes the small copies. There is none until the settings say where the
    /// clips are.
    compressor: Option<Compressor>,
    /// Listens for the phrase that saves a clip, while that is on and a
    /// recording runs.
    listening: Listening,
}

/// Records until `Event::Quit`, or until nobody can send one.
pub fn run(events: Receiver<Event>, ui: Arc<dyn Ui>) {
    run_with(&Config::path(), log::path().parent().map(Path::to_path_buf), events, ui);
}

/// The same with a config file of the caller's choice. Discord's list is kept
/// in the folder `lists`, and not used without one.
pub fn run_with(config: &Path, lists: Option<PathBuf>, events: Receiver<Event>, ui: Arc<dyn Ui>) {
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

    let waiting = lists.as_deref().or(config.parent()).unwrap_or(Path::new("")).join("small-copies");
    let mut session = Session::new(config, sender, ui);
    if let Some(dir) = lists {
        let notes = session.notes.clone();
        detectable::keep_fresh(dir, session.busy.clone(), move |list| drop(notes.send(Note::Listed(list))));
    }
    session.read_settings();
    let notes_of = session.notes.clone();
    session.compressor = Some(Compressor::start(waiting, paths::clips(&session.settings.config), move |text| {
        log!("{text}");
        let _ = notes_of.send(Note::Tell(text));
    }));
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
    fn new(config: &Path, notes: Sender<Note>, ui: Arc<dyn Ui>) -> Self {
        let listening = {
            let notes = notes.clone();
            Listening::new(nvr_core::voice::beside(config), voice::capture, move || drop(notes.send(Note::Heard)))
        };
        Self {
            ui,
            notes,
            settings: Settings::new(config.to_path_buf()),
            libraries: Libraries::default(),
            libraries_at: None,
            list: None,
            next_list: None,
            known: HashMap::new(),
            follow: Follow::default(),
            attempts: Attempts::default(),
            stage: Stage::Idle,
            round: 0,
            held: Vec::new(),
            refused: Vec::new(),
            saves: 0,
            film: Filming::No,
            state: State::default(),
            keys: None,
            recorded_with: Config::default(),
            busy: Arc::new(AtomicBool::new(true)),
            compressor: None,
            listening,
        }
    }

    fn take(&mut self, note: Note) {
        match note {
            Note::From(Event::Save(clip)) => self.save(clip),
            Note::From(Event::Screenshot) => self.screenshot(),
            Note::From(Event::Film) => self.film(),
            Note::From(Event::RecordUntilClosed(exe)) => self.record_until_closed(&exe.to_string_lossy()),
            Note::From(Event::StopCapturing) => self.stop_capturing(),
            Note::From(Event::Autodetect(exe, on)) => self.autodetect(&exe.to_string_lossy(), on),
            Note::From(Event::Change(config, scope, done)) => {
                let result = self.change(&config, scope);
                // The panel says it itself while it is open.
                if !done(result.clone())
                    && let Err(error) = result
                {
                    self.ui.tell(&format!("Renver could not save the settings. {error}"));
                }
            }
            Note::From(Event::CancelCopies) => self.cancel_copies(),
            Note::From(Event::NewPhrase) => self.listening.renew(),
            Note::From(Event::Hush) => self.listening.hush(),
            Note::From(Event::Quit) => {}
            Note::Started(round, result) => self.started(round, result),
            Note::Stopped => self.stage = Stage::Idle,
            Note::SaveEnded => self.saves -= 1,
            Note::Tell(text) => self.ui.tell(&text),
            Note::Listed(list) => {
                self.next_list = Some(list);
                self.use_next_list();
            }
            Note::Heard => {
                log!("heard the phrase that saves a clip");
                self.save(Clip::Whole);
            }
        }
    }

    fn use_next_list(&mut self) {
        if self.follow.game().is_none()
            && let Some(list) = self.next_list.take()
        {
            self.list = Some(list);
            self.known.clear();
        }
    }

    fn read_settings(&mut self) {
        match self.settings.refresh() {
            Some(Ok(())) => {
                log!("the config file was read");
                self.known.clear();
                self.fit_buffer();
            }
            Some(Err(error)) => {
                log!("the config file is not used: {error}");
                self.ui.tell(&format!("Renver cannot use the config file and keeps the settings it has. Please correct it. {}", one_line(&error)));
            }
            None => {}
        }
        self.report();
        // `Config` has checked the keys.
        let keys = self.settings.config.keys();
        if self.keys.as_ref() != Some(&keys) {
            self.ui.keys(keys.clone());
            self.keys = Some(keys);
        }
    }

    /// Whether something is recorded whether or not a game runs.
    fn all_the_time(&self) -> bool {
        self.settings.config.always() || matches!(self.film, Filming::Due { whole: true } | Filming::Runs { whole: true })
    }

    /// Whether to record a whole display: all the time, except while the player
    /// has chosen a program.
    fn whole(&self) -> bool {
        self.all_the_time() && !self.follow.by_hand()
    }

    /// Whether there is something to record.
    fn wanted(&self) -> bool {
        self.all_the_time() || self.follow.game().is_some()
    }

    /// Tells a running recording what to record.
    fn aim(&self) {
        if let Stage::Running(recorder) = &self.stage {
            recorder.set_game(&self.pids());
            recorder.set_whole(self.whole());
        }
    }

    /// Gives a running recording the buffer length and the input overlay of the
    /// config file.
    fn fit_buffer(&mut self) {
        if let Stage::Running(recorder) = &mut self.stage {
            recorder.set_window(self.settings.config.duration_secs);
            recorder.set_input_overlay(&self.settings.config);
        }
    }

    /// Calls `with` with a `game_of` that remembers.
    fn finding<T>(&mut self, with: impl FnOnce(&mut dyn FnMut(&str, &str) -> Option<Game>) -> T) -> T {
        let (known, libraries, list, config) = (&mut self.known, &self.libraries, self.list.as_ref(), &self.settings.config);
        with(&mut |exe, class| known.entry((exe.to_string(), class.to_string())).or_insert_with(|| game_of(exe, class, libraries, list, config)).clone())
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
        let (processes, windows) = (processes::list(), processes::open_windows());
        self.hold(&processes, &windows);
        let own = [self.pids(), self.refused.clone()].concat();
        let follow = std::mem::take(&mut self.follow);
        let running = self.finding(|find| running(&follow, &own, &processes, &windows, find));
        self.follow = follow;
        let step = self.follow.scan(Instant::now(), &running);
        self.apply(step, &processes, &windows);
        self.reach(&windows);
    }

    /// Tells the player when Windows does not let Renver record the game. What
    /// a closed game leaves behind may be guarded too, but has no window.
    fn reach(&mut self, windows: &[Window]) {
        match self.follow.game() {
            Some(game) if self.held.is_empty() && !self.refused.is_empty() && !self.whole() => {
                if windows.iter().any(|window| self.refused.contains(&window.pid))
                    && let Some(text) = self.attempts.refused(Instant::now(), &game.name)
                {
                    log!("{text}");
                    self.ui.tell(&text);
                }
            }
            _ => self.attempts.granted(),
        }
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
        self.refused.clear();
        for process in processes.iter().filter(|process| pids.contains(&process.pid)) {
            // The one that is held stays held, unless it ended and another
            // process has its id.
            let kept = old.iter().position(|(pid, held)| *pid == process.pid && held.runs()).map(|at| old.swap_remove(at).1);
            match kept.map_or_else(|| Held::open(process), Ok) {
                Ok(held) => self.held.push((process.pid, held)),
                Err(NotHeld::Refused) => self.refused.push(process.pid),
                Err(NotHeld::Gone) => {}
            }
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
    }

    fn pids(&self) -> Vec<u32> {
        self.held.iter().map(|(pid, _)| *pid).collect()
    }

    fn apply(&mut self, step: Step, processes: &[Process], windows: &[Window]) {
        match step {
            Step::Keep => return,
            Step::Start(game) => log!("the game is {}, {}", game.name, game.exe),
            Step::Stop => log!("the game is over"),
        }
        self.attempts.reset();
        // One that goes on all the time holds what was before the game too.
        if !self.all_the_time() {
            self.round += 1;
            self.stop_running();
        }
        let old = std::mem::take(&mut self.held);
        self.refused.clear();
        self.hold(processes, windows);
        self.aim();
        // Only now: until here a recording that goes on had their ids.
        drop(old);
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
        self.follow_film();
        // The config file can go back to games while none runs.
        if !self.wanted() && matches!(self.stage, Stage::Running(_)) {
            self.stop_running();
        }
        self.aim();
        let ready = self.whole() || !self.held.is_empty();
        if matches!(self.stage, Stage::Idle) && ready && self.attempts.due(Instant::now()) && self.settings.ready(Instant::now()) {
            self.start();
        }
        self.use_next_list();
        // Before the first look nobody knows whether a game runs.
        let busy = self.libraries_at.is_none() || self.follow.game().is_some();
        self.busy.store(busy, Ordering::Relaxed);
        if let Some(compressor) = &self.compressor {
            compressor.set_game(busy);
        }
        self.listen();
        self.report();
    }

    /// Listens for the phrase that saves a clip while it is on and a recording
    /// runs. The microphone is left alone at any other time.
    fn listen(&mut self) {
        let config = &self.settings.config;
        let on = config.voice_clip && matches!(self.stage, Stage::Running(_));
        self.listening.follow(on.then(|| config.voice_clip_strictness.tolerance()), |line| log!("{line}"));
    }

    /// Says how things are, if that is news.
    fn report(&mut self) {
        let state = self.state();
        if state != self.state {
            self.ui.state(&state);
            self.state = state;
        }
    }

    fn state(&self) -> State {
        let config = &self.settings.config;
        let recorder = if let Stage::Running(recorder) = &self.stage { Some(recorder) } else { None };
        let program = self.follow.game().map(|game| Recorded {
            name: game.name.clone(),
            exe: game.exe.clone(),
            by_hand: self.follow.by_hand(),
            in_games: listed(&config.games, &plain(&game.exe)),
            from_games: game.from_games,
        });
        State {
            text: self.describe(),
            detail: self.detail(),
            status: Some(self.status()),
            buffered: recorder.map(Recorder::buffered),
            filmed: recorder.and_then(Recorder::filmed),
            config: config.clone(),
            applied: recorder.map_or(config, |_| &self.recorded_with).clone(),
            input_problem: recorder.and_then(Recorder::input_problem),
            voice_problem: self.listening.problem(),
            whole: self.whole(),
            program,
            games: config.games.clone(),
            clips: paths::clips(config),
            compress: child::installed(),
            copies: self.compressor.as_ref().map_or(0, Compressor::count),
        }
    }

    /// `detail` with the name of the game, unless it is about a failure.
    fn describe(&self) -> String {
        match (&self.stage, self.follow.game(), &self.attempts.failure) {
            (Stage::Running(_), Some(game), _) | (_, Some(game), None) => format!("{}: {}", game.name, self.detail()),
            _ => self.detail(),
        }
    }

    fn detail(&self) -> String {
        match (&self.stage, self.status()) {
            (Stage::Running(recorder), _) => recorder.status(),
            (_, Status::Starting) => "Starting".to_string(),
            (_, Status::Cannot(error)) => format!("Cannot record: {error}"),
            (_, Status::Begins) => "the recording starts".to_string(),
            (_, Status::Idle | Status::Recording { .. }) => format!("Not recording, {NO_GAME}"),
        }
    }

    fn status(&self) -> Status {
        match (&self.stage, self.follow.game(), &self.attempts.failure) {
            (Stage::Running(recorder), ..) => recorder.state(),
            // Before the first look nobody knows whether a game runs.
            (_, None, _) if self.libraries_at.is_none() => Status::Starting,
            (_, _, Some(error)) if self.wanted() => Status::Cannot(error.clone()),
            (_, _, None) if self.wanted() => Status::Begins,
            (..) => Status::Idle,
        }
    }

    fn start(&mut self) {
        self.stage = Stage::Busy;
        self.recorded_with = self.settings.config.clone();
        let (config, pids, whole, round, notes) = (self.settings.config.clone(), self.pids(), self.whole(), self.round, self.notes.clone());
        std::thread::spawn(move || {
            let teller = notes.clone();
            // The recorder calls this between two frames, so it only leaves a
            // note.
            let tell = Arc::new(move |text: &str| drop(teller.send(Note::Tell(text.to_string()))));
            let result = catch_unwind(AssertUnwindSafe(|| Recorder::start(&config, &pids, whole, tell)));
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
                self.attempts.started();
                // What to record may have changed meanwhile too.
                self.stage = Stage::Running(recorder);
                self.aim();
                self.fit_buffer();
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

    /// Starts recording to a file, or ends the recording that runs. It holds
    /// what clips hold at the moment, and the whole display without a game.
    fn film(&mut self) {
        if self.film != Filming::No {
            if let Stage::Running(recorder) = &mut self.stage {
                recorder.end_film();
            }
            self.film = Filming::No;
            return;
        }
        self.film = Filming::Due { whole: !self.wanted() };
        // A reason to try now, also after a failure.
        self.attempts.reset();
    }

    /// Starts the file that is due once the recording runs, and notices one
    /// that ended with its recording or by itself.
    fn follow_film(&mut self) {
        match (self.film, &mut self.stage) {
            (Filming::Due { whole }, Stage::Running(recorder)) => {
                let (ui, saving) = (self.ui.clone(), Saving(self.notes.clone()));
                self.saves += 1;
                let folder = self.follow.game().map_or(DESKTOP_FOLDER, |game| game.name.as_str());
                let started = recorder.film(folder, move |result| {
                    // Dropped once the player knows.
                    let _saving = saving;
                    match result {
                        Ok(path) => {
                            log!("recorded {}", path.display());
                            ui.saved(&path, None);
                        }
                        Err(error) => {
                            log!("a problem with the recording: {error}");
                            ui.tell(&format!("There is a problem with the recording: {error}."));
                        }
                    }
                });
                match started {
                    Ok(path) => {
                        log!("recording to {}", path.display());
                        self.film = Filming::Runs { whole };
                        self.ui.tell("Recording started");
                    }
                    Err(error) => {
                        self.film = Filming::No;
                        self.ui.tell(&format!("Cannot record to a file: {error}"));
                    }
                }
            }
            // The player was told why nothing is recorded.
            (Filming::Due { .. }, Stage::Idle) if self.attempts.failure.is_some() => self.film = Filming::No,
            // The game closed before its recording ran.
            (Filming::Due { whole: false }, Stage::Idle) if !self.settings.config.always() && self.follow.game().is_none() => {
                self.film = Filming::No;
            }
            (Filming::Runs { .. }, Stage::Running(recorder)) if recorder.filmed().is_some() => {}
            (Filming::Runs { .. }, _) => self.film = Filming::No,
            _ => {}
        }
    }

    /// The recording that runs, or why there is none.
    fn recorder(&self) -> Result<&Recorder, String> {
        match (&self.stage, self.wanted(), &self.attempts.failure) {
            (Stage::Running(recorder), true, _) => Ok(recorder),
            (_, false, _) => Err(NO_GAME.to_string()),
            (_, _, Some(error)) => Err(format!("cannot record: {error}")),
            (_, _, None) => Err("the recording is not running yet, try again in a few seconds".to_string()),
        }
    }

    /// The folder for what is saved now.
    fn folder(&self) -> &str {
        self.follow.game().map_or(DESKTOP_FOLDER, |game| game.name.as_str())
    }

    fn screenshot(&mut self) {
        let (ui, saving) = (self.ui.clone(), Saving(self.notes.clone()));
        let still = self.recorder().ok().map(|recorder| &recorder.shared).filter(|shared| shared.frozen.load(Ordering::Relaxed));
        let note = still.and_then(|shared| hint(true, shared.fullscreen.load(Ordering::Relaxed)));
        self.saves += 1;
        let done = move |result: Result<PathBuf, String>| {
            // Dropped once the player knows.
            let _saving = saving;
            match result {
                Ok(path) => {
                    log!("saved {}", path.display());
                    ui.saved(&path, note);
                }
                Err(error) => {
                    log!("no screenshot: {error}");
                    ui.tell(&format!("{NO_SCREENSHOT}: {error}."));
                }
            }
        };
        match self.recorder() {
            Ok(recorder) => recorder.screenshot(self.folder(), done),
            Err(reason) => done(Err(reason)),
        }
    }

    fn save(&mut self, clip: Clip) {
        let recorder = match self.recorder() {
            Ok(recorder) => recorder,
            Err(reason) => {
                log!("not saved: {reason}");
                return self.ui.failed(&reason);
            }
        };
        let (frozen, captured) = (recorder.shared.frozen.load(Ordering::Relaxed), recorder.shared.has_picture.load(Ordering::Relaxed));
        let fullscreen = recorder.shared.fullscreen.load(Ordering::Relaxed);
        let (ui, saving) = (self.ui.clone(), Saving(self.notes.clone()));
        let small = compress::Settings::of(&self.settings.config).zip(self.compressor.as_ref().map(Compressor::queue));
        let config = &self.settings.config;
        recorder.save(self.folder(), config.clip_secs(clip), config.clears_buffer(clip), move |result| {
            // Dropped once the player knows.
            let _saving = saving;
            let clip = result.as_ref().ok().cloned();
            answer(&*ui, result, frozen, captured, fullscreen);
            if let Some((clip, (settings, queue))) = clip.zip(small) {
                queue.add(clip, settings);
            }
        });
        self.saves += 1;
    }

    fn cancel_copies(&mut self) {
        let text = match self.compressor.as_ref().map_or(0, Compressor::drop_all) {
            0 => "No small copies were left to cancel.".to_string(),
            1 => "Cancelled 1 small copy, the clip is kept.".to_string(),
            count => format!("Cancelled {count} small copies, the clips are kept."),
        };
        log!("{text}");
        self.ui.tell(&text);
    }

    fn record_until_closed(&mut self, exe: &str) {
        let (processes, windows) = (processes::list(), processes::open_windows());
        let Some(game) = self.finding(|find| chosen(exe, &processes, &windows, find)) else {
            log!("{exe} was chosen, but does not run");
            return self.ui.tell(&format!("{} is not running any more.", front::name(Path::new(exe))));
        };
        log!("{} is recorded until it closes", game.exe);
        let pids = self.pids();
        let recorded: Vec<&str> = processes.iter().filter(|process| pids.contains(&process.pid)).map(|process| process.exe.as_str()).collect();
        let step = self.follow.choose(Instant::now(), game, &recorded);
        self.apply(step, &processes, &windows);
    }

    fn stop_capturing(&mut self) {
        let step = self.follow.release();
        if step != Step::Keep {
            log!("the player ended the recording of the chosen program");
            self.apply(step, &[], &[]);
            self.look();
        }
    }

    fn autodetect(&mut self, exe: &str, on: bool) {
        if on && is_tool(exe) {
            log!("{exe} is a tool and was not added to the config file");
            return self.ui.tell(&format!("{} is a tool and not a game, so it is never captured by itself. You can capture it until it closes.", front::name(Path::new(exe))));
        }
        match self.settings.autodetect(exe, on) {
            Ok(()) => {
                log!("{exe} was {} games in the config file", if on { "added to" } else { "taken out of" });
                // So that the menu shows it without waiting for the next look.
                self.read_settings();
            }
            Err(error) => {
                log!("games was not changed for {exe}: {error}");
                self.ui.tell(&format!("Renver could not remember that for {}. {}", front::name(Path::new(exe)), one_line(&error)));
            }
        }
    }

    fn change(&mut self, config: &Config, scope: Scope) -> Result<String, String> {
        self.settings.change(config, scope).map_err(|error| {
            log!("the settings were not written: {error}");
            one_line(&error)
        })?;
        self.read_settings();
        let restarts = self.wanted() && !matches!(self.stage, Stage::Idle) && self.recorded_with.needs_restart(&self.settings.config);
        if scope != Scope::All {
            return Ok(if restarts { "settings applied, except those that restart recording" } else { "settings applied" }.to_string());
        }
        // New settings are a reason to try now, also after a failure.
        self.attempts.reset();
        if !restarts {
            return Ok("settings applied".to_string());
        }
        log!("the recording starts over with new settings");
        // One that is just starting has the old settings.
        self.round += 1;
        self.stop_running();
        Ok("settings applied, recording restarted with an empty buffer".to_string())
    }

    /// Ends the recording, and waits for it and for clips that are still being
    /// written.
    fn quit(mut self, notes: &Receiver<Note>) {
        let asked = Instant::now();
        // The clips that wait get their copies at the next start.
        if let Some(compressor) = &self.compressor {
            compressor.cancel();
        }
        // A start that is under way is of no use any more.
        self.round += 1;
        self.stop_running();
        self.listening.renew();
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
        if let Some(compressor) = self.compressor.take() {
            compressor.stop();
        }
        log!("quit");
    }
}

#[cfg(test)]
mod tests {
    use crate::hotkeys::{Action, Clip};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::{Duration, Instant};

    use super::{Attempts, Event, Follow, Note, Recorded, Session, State, Status, Step, Ui, answer, chosen, in_front, members, run_with, running};
    use crate::compress::{self, Compressor};
    use crate::config::{Config, Scope};
    use crate::detectable::List;
    use crate::games::Game;
    use crate::keys::Combo;
    use crate::processes::Process;
    use crate::window::{View, Window};

    const JAVA: &str = r"C:\Java\bin\javaw.exe";

    fn game(name: &str) -> Game {
        Game { name: name.to_string(), exe: format!(r"C:\{name}\{name}.exe"), from_games: false }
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
        let same = Game { name: "A".to_string(), exe: r"c:/A/A.EXE".to_string(), from_games: false };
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
        Window { id: 1, pid, class: class.to_string(), width: 1, height: 1, fullscreen: false, focused: false, view: View::Shown }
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
        Some(Game { name: name.to_string(), exe: exe.to_string(), from_games: false })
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
    fn a_game_ends_with_its_last_window_and_not_with_its_last_process() {
        let playing = [process(1, r"C:\Games\a.exe"), process(2, r"C:\Games\crash.exe"), process(3, JAVA)];
        let (mut follow, now) = (Follow::default(), Instant::now());
        let found = running(&follow, &[], &playing, &[window(1, "x")], find);
        assert_eq!(follow.scan(now, &found), Step::Start(find(r"C:\Games\a.exe", "").unwrap()));

        // The crash handler of the game stays.
        let left = &playing[1..];
        let found = running(&follow, &[2], left, &[], find);
        assert_eq!(follow.scan(now + secs(9), &found), Step::Keep);
        assert_eq!(follow.scan(now + secs(10), &found), Step::Stop);

        // The next game need not wait for it.
        let mut follow = Follow::default();
        follow.scan(now, &[find(r"C:\Games\a.exe", "").unwrap()]);
        let found = running(&follow, &[2], left, &[window(3, "GLFW30")], find);
        assert!(matches!(follow.scan(now + secs(2), &found), Step::Start(game) if game.name == "Minecraft"));
    }

    #[test]
    fn a_game_that_is_no_longer_in_the_config_is_recorded_to_its_end() {
        let (processes, windows) = ([process(1, r"C:\Games\a.exe")], [window(1, "x")]);
        let (mut follow, now) = (Follow::default(), Instant::now());
        let found = find(r"C:\Games\a.exe", "").unwrap();
        follow.scan(now, std::slice::from_ref(&found));

        // Nothing says any more that it is a game.
        let unknown = |_: &str, _: &str| None;
        assert_eq!(follow.scan(now + secs(60), &running(&follow, &[1], &processes, &windows, unknown)), Step::Keep);
        assert_eq!(members(&found, false, &processes, &windows, &[1], unknown), [1]);
        assert_eq!(follow.scan(now + secs(70), &running(&follow, &[1], &[], &[], unknown)), Step::Stop);
    }

    #[test]
    fn a_game_goes_on_while_it_is_out_of_sight() {
        let processes = [process(1, r"C:\Games\a.exe"), process(2, r"C:\Games\b.exe")];
        for view in [View::Minimised, View::Cloaked] {
            let (mut follow, now) = (Follow::default(), Instant::now());
            follow.scan(now, &[find(r"C:\Games\a.exe", "").unwrap()]);
            let windows = [Window { view, ..window(2, "x") }];
            assert_eq!(follow.scan(now + secs(60), &running(&follow, &[1, 2], &processes, &windows, find)), Step::Keep, "{view:?}");
        }
        // Suspended apps have such windows without anybody playing.
        assert_eq!(running(&Follow::default(), &[], &processes, &[Window { view: View::Cloaked, ..window(1, "x") }], find), []);
        // A recording that starts with a minimised window has nothing to show.
        assert_eq!(running(&Follow::default(), &[], &processes, &[Window { view: View::Minimised, ..window(1, "x") }], find), []);
    }

    #[test]
    fn a_chosen_program_goes_on_without_a_window() {
        let processes = [process(1, r"C:\Tools\paint.exe")];
        let (mut follow, now) = (Follow::default(), Instant::now());
        follow.choose(now, Game { name: "paint".to_string(), exe: processes[0].exe.clone(), from_games: false }, &[]);
        assert_eq!(follow.scan(now + secs(60), &running(&follow, &[1], &processes, &[], find)), Step::Keep);
        assert_eq!(follow.scan(now + secs(70), &running(&follow, &[], &[], &[], find)), Step::Stop);
    }

    #[test]
    fn a_game_that_windows_guards_is_told_at_the_second_look() {
        let (mut attempts, now) = (Attempts::default(), Instant::now());
        assert_eq!(attempts.refused(now, "Celeste"), None);
        assert_eq!(attempts.failure, None);
        let text = attempts.refused(now + secs(2), "Celeste").unwrap();
        assert!(text.contains("no access to Celeste") && text.contains("administrator") && text.contains("anti-cheat"), "{text}");
        assert!(attempts.failure.is_some());
        assert_eq!(attempts.refused(now + secs(4), "Celeste"), None);

        // Access came after all, so nothing speaks against a start.
        attempts.granted();
        assert!(attempts.failure.is_none() && attempts.due(now + secs(4)));
        assert_eq!(attempts.refused(now + secs(6), "Celeste"), None);
        // Other failures are not undone by it.
        attempts.failed(now + secs(8), "no GPU".to_string());
        attempts.granted();
        assert!(attempts.failure.is_some() && !attempts.due(now + secs(9)));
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
    fn a_chosen_program_that_is_no_game_has_the_name_of_the_menu() {
        let exe = format!(r"{}\System32\kernel32.dll", std::env::var("SystemRoot").unwrap());
        let game = chosen(&exe, &[process(1, &exe)], &[], |_: &str, _: &str| None).unwrap();
        assert_ne!(game.name, "kernel32.dll");
        assert_eq!(game.name, crate::front::name(Path::new(&exe)));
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

    #[test]
    fn a_recording_that_keeps_breaking_off_is_told_again_once_a_minute() {
        for restart_now in [false, true] {
            let (mut attempts, now) = (Attempts::default(), Instant::now());
            let told: Vec<u64> = (0..=130).step_by(10).filter(|&at| attempts.ended(now + secs(at), restart_now).is_some()).collect();
            assert_eq!(told, [0, 60, 120], "{restart_now}");
            assert!(!attempts.due(now + secs(144)) && attempts.due(now + secs(145)));
        }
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

        fn state(&self, state: &State) {
            self.add(format!("state {}", state.text));
        }

        fn keys(&self, keys: [Option<Combo>; Action::COUNT]) {
            self.add(format!("keys {}", keys.map(|key| key.map(|key| key.to_string()).unwrap_or_default()).join(" ")));
        }
    }

    #[test]
    fn a_window_that_is_idle_is_no_reason_for_a_note() {
        let notes = Notes::default();
        answer(&notes, Ok(PathBuf::from("a.mp4")), true, true, false);
        assert_eq!(notes.starting("saved"), ["saved a.mp4 -"]);
        // Without any picture the size of the window says nothing.
        answer(&notes, Err("nothing yet".to_string()), true, false, false);
        assert!(notes.starting("failed")[0].contains("borderless"));
    }

    #[test]
    fn a_clip_with_a_still_picture_comes_with_a_note() {
        let notes = Notes::default();
        answer(&notes, Ok(PathBuf::from("a.mp4")), true, true, true);
        answer(&notes, Ok(PathBuf::from("b.mp4")), false, true, true);
        let saved = notes.starting("saved");
        assert!(saved[0].contains("stands still") && saved[0].contains("borderless"), "{saved:?}");
        assert_eq!(saved[1], "saved b.mp4 -");
    }

    #[test]
    fn a_game_that_never_gave_a_picture_gets_the_hint_with_the_failure() {
        let notes = Notes::default();
        answer(&notes, Err("nothing yet".to_string()), true, false, true);
        answer(&notes, Err("nothing yet".to_string()), false, false, true);
        // Not the reason when the disk is full.
        answer(&notes, Err("disk full".to_string()), true, true, true);
        let failed = notes.starting("failed");
        assert!(failed[0].starts_with("failed nothing yet. ") && failed[0].contains("borderless") && !failed[0].contains("still"), "{failed:?}");
        assert_eq!(failed[1..], ["failed nothing yet", "failed disk full"]);
    }

    /// What the player is told when `events` have come before the first look.
    fn told(name: &str, config: &str, events: Vec<Event>) -> (Arc<Notes>, String) {
        let dir = std::env::temp_dir().join(format!("renver-told-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, config).unwrap();
        let (sender, receiver) = mpsc::channel();
        events.into_iter().for_each(|event| sender.send(event).unwrap());
        let notes = Arc::new(Notes::default());
        run_with(&path, None, receiver, notes.clone());
        let config = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        (notes, config)
    }

    #[test]
    fn a_save_without_a_game_fails_once() {
        let (notes, _) = told("save", "save_key = \"CTRL+F8\"\n", vec![Event::Save(Clip::Whole), Event::Quit]);
        assert_eq!(notes.starting("failed"), ["failed no game is running"]);
        assert_eq!(notes.starting("keys"), ["keys CTRL+F8 CTRL+F9 CTRL+F11   "]);
        assert_eq!(notes.starting("tell"), Vec::<String>::new());
    }

    #[test]
    fn a_screenshot_without_a_game_says_why_there_is_none() {
        let (notes, _) = told("screenshot", "", vec![Event::Screenshot, Event::Quit]);
        assert_eq!(notes.starting("tell"), ["tell Screenshot not saved: no game is running."]);
        assert_eq!(notes.starting("failed"), Vec::<String>::new());
    }

    #[test]
    fn a_broken_config_is_told_once_with_the_reason() {
        let (notes, _) = told("broken", "fps = 1000\n", vec![Event::Save(Clip::Whole), Event::Save(Clip::Whole), Event::Quit]);
        let told = notes.starting("tell");
        assert!(told.len() == 1 && told[0].contains("fps must be between 1 and 240, not 1000"), "{told:?}");
        assert_eq!(notes.starting("keys"), ["keys CTRL+F10 CTRL+F9 CTRL+F11   CTRL+F8"]);
    }

    #[test]
    fn a_program_can_be_added_to_the_config() {
        let exe = PathBuf::from(r"C:\Games\osu!\osu!.exe");
        let (notes, config) = told("always", "# mine\n", vec![Event::Autodetect(exe.clone(), true), Event::Quit]);
        assert!(config.contains("# mine") && config.contains("games = ['C:\\Games\\osu!\\osu!.exe']"), "{config}");
        assert_eq!(notes.starting("tell"), Vec::<String>::new());

        let (notes, config) = told("always-broken", "fps = \n", vec![Event::Autodetect(exe, true), Event::Quit]);
        assert_eq!(config, "fps = \n");
        // Once for the start, and once for what the player asked for.
        assert_eq!(notes.starting("tell").len(), 2);
    }

    #[test]
    fn a_program_can_be_taken_out_of_the_config() {
        let config = "# mine\ngames = [\"osu!.exe\", \"b.exe\"]\nnot_games = [\"c.exe\"]\n";
        let (notes, config) = told("no-longer", config, vec![Event::Autodetect(r"C:\Games\osu!\osu!.exe".into(), false), Event::Quit]);
        assert_eq!(config, "# mine\ngames = [\"b.exe\"]\nnot_games = [\"c.exe\"]\n");
        assert_eq!(notes.starting("tell"), Vec::<String>::new());

        // A tool may be in the list by hand, and must get out of it.
        let (notes, config) = told("no-tool", "games = [\"wallpaper64.exe\"]\n", vec![Event::Autodetect(r"D:\wallpaper64.exe".into(), false), Event::Quit]);
        assert_eq!((config.as_str(), notes.starting("tell").len()), ("games = []\n", 0));
    }

    #[test]
    fn the_state_says_how_the_program_came_to_be_recorded() {
        let (mut session, _) = idle();
        assert_eq!(session.state().program, None);
        assert_eq!(session.state().text, session.describe());
        assert!(session.state().clips.ends_with(r"Videos\clips"), "{:?}", session.state().clips);

        let program = |by_hand, in_games| Some(Recorded { name: "a".to_string(), exe: game("a").exe, by_hand, in_games, from_games: false });
        session.follow.scan(Instant::now(), &[game("a")]);
        assert_eq!(session.state().program, program(false, false));
        session.settings.config.games = vec!["A.EXE".to_string()];
        assert_eq!(session.state().program, program(false, true));
        session.follow.choose(Instant::now(), game("a"), &[]);
        assert_eq!(session.state().program, program(true, true));
        session.settings.config.games.clear();
        assert_eq!(session.state().program, program(true, false));
    }

    #[test]
    fn autodetect_shows_at_once_and_leaves_the_recording_alone() {
        let dir = std::env::temp_dir().join(format!("renver-session-switch-{}", std::process::id()));
        let notes = Arc::new(Notes::default());
        let (sender, _receiver) = mpsc::channel();
        let mut session = Session::new(&dir.join("config.toml"), sender, notes.clone());
        session.follow.choose(Instant::now(), game("b"), &[]);
        let round = session.round;
        for on in [true, false] {
            session.take(Note::From(Event::Autodetect(game("b").exe.into(), on)));
            assert_eq!(session.state().program, Some(Recorded { name: "b".to_string(), exe: game("b").exe, by_hand: true, in_games: on, from_games: false }));
        }
        assert_eq!((session.round, notes.starting("tell").len()), (round, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_config_that_is_no_toml_is_told_in_one_line() {
        let (notes, _) = told("no-toml", "# mine\nfps = \n", vec![Event::Autodetect(r"C:\a.exe".into(), true), Event::Quit]);
        let told = notes.starting("tell");
        assert_eq!(told.len(), 2);
        assert!(told.iter().all(|text| text.contains("config.toml: line 2: ") && !text.contains('\n')), "{told:?}");
    }

    /// Sends the session a change as the panel does. What it answered, and the
    /// session after it.
    fn change(session: &mut Session, config: Config, scope: Scope) -> Result<String, String> {
        let (sender, answer) = mpsc::channel();
        session.take(Note::From(Event::Change(Box::new(config), scope, Box::new(move |result| sender.send(result).is_ok()))));
        answer.try_recv().unwrap()
    }

    /// A folder for a config file, removed when dropped.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            Self(std::env::temp_dir().join(format!("renver-session-{name}-{}", std::process::id())))
        }

        fn session(&self) -> (Session, Arc<Notes>) {
            let notes = Arc::new(Notes::default());
            let (sender, _) = mpsc::channel();
            (Session::new(&self.0.join("config.toml"), sender, notes.clone()), notes)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_change_in_place_is_written_and_leaves_the_recording_alone() {
        let folder = Folder::new("in-place");
        let (mut session, notes) = folder.session();
        session.read_settings();
        session.follow.scan(Instant::now(), &[game("a")]);
        let round = session.round;
        let wanted = Config { duration_secs: 45, fps: 30, overlay_key: "ALT+Z".to_string(), ..Config::default() };
        assert_eq!(change(&mut session, wanted, Scope::InPlace).unwrap(), "settings applied");
        let state = session.state();
        assert_eq!((state.config.duration_secs, state.config.fps), (45, Config::default().fps));
        assert_eq!(session.round, round, "the recording started over");
        assert_eq!(notes.starting("keys"), ["keys CTRL+F10 CTRL+F9 CTRL+F11   CTRL+F8", "keys CTRL+F10 ALT+Z CTRL+F11   CTRL+F8"]);
    }

    #[test]
    fn a_change_of_the_picture_starts_the_recording_over() {
        let folder = Folder::new("over");
        let (mut session, _) = folder.session();
        session.follow.scan(Instant::now(), &[game("a")]);
        // As while a recording starts, which is then of no use any more.
        session.stage = super::Stage::Busy;
        session.attempts.failed(Instant::now(), "no encoder".to_string());
        let round = session.round;
        let wanted = Config { fps: 30, ..Config::default() };
        assert!(change(&mut session, wanted.clone(), Scope::All).unwrap().contains("empty buffer"));
        assert_eq!(session.state().config, wanted);
        assert!(session.round > round);
        assert!(session.attempts.due(Instant::now()), "it waits after a failure that the change may have ended");

        // Nothing that a recording depends on.
        let round = session.round;
        session.recorded_with = wanted.clone();
        assert_eq!(change(&mut session, Config { duration_secs: 45, ..wanted }, Scope::All).unwrap(), "settings applied");
        assert_eq!(session.round, round);
    }

    #[test]
    fn a_change_that_cannot_be_written_is_answered_in_one_line() {
        let folder = Folder::new("broken");
        std::fs::create_dir_all(&folder.0).unwrap();
        std::fs::write(folder.0.join("config.toml"), "fps = \n").unwrap();
        let (mut session, notes) = folder.session();
        let error = change(&mut session, Config { fps: 30, ..Config::default() }, Scope::All).unwrap_err();
        assert!(error.contains("line 1") && !error.contains('\n'), "{error}");
        assert_eq!(std::fs::read_to_string(folder.0.join("config.toml")).unwrap(), "fps = \n");
        assert_eq!(notes.starting("tell"), Vec::<String>::new(), "the panel says it already");
    }

    #[test]
    fn a_change_that_nobody_waits_for_any_more_is_told_only_if_it_failed() {
        let folder = Folder::new("gone");
        let (mut session, notes) = folder.session();
        let unheard = || Event::Change(Box::new(Config { duration_secs: 45, ..Config::default() }), Scope::InPlace, Box::new(|_| false));
        session.take(Note::From(unheard()));
        assert_eq!(notes.starting("tell"), Vec::<String>::new());
        std::fs::write(folder.0.join("config.toml"), "fps = \n").unwrap();
        session.take(Note::From(unheard()));
        let told = notes.starting("tell");
        assert!(told.len() == 1 && told[0].contains("could not save the settings") && told[0].contains("line 1"), "{told:?}");
    }

    #[test]
    fn a_program_that_is_not_detected_any_more_can_be_again_while_it_is_recorded() {
        let folder = Folder::new("undo");
        let (mut session, _) = folder.session();
        let exe = game("a").exe;
        session.take(Note::From(Event::Autodetect(exe.clone().into(), true)));
        let found = session.finding(|find| find(&exe, "")).unwrap();
        session.follow.scan(Instant::now(), &[found]);
        for on in [true, false, true] {
            session.take(Note::From(Event::Autodetect(exe.clone().into(), on)));
            let program = session.state().program.unwrap();
            assert_eq!((program.by_hand, program.in_games, program.from_games), (false, on, true));
        }
    }

    #[test]
    fn the_state_says_what_the_panel_shows() {
        let (mut session, _) = idle();
        let state = session.state();
        assert_eq!((state.detail.as_str(), state.status), ("Starting", Some(Status::Starting)));
        session.libraries_at = Some(Instant::now());
        let state = session.state();
        assert_eq!((state.detail.as_str(), state.buffered), ("Not recording, no game is running", None));
        assert_eq!(state.status, Some(Status::Idle));
        assert_eq!((state.text.as_str(), state.config, state.applied), (state.detail.as_str(), Config::default(), Config::default()));
        session.follow.scan(Instant::now(), &[game("a")]);
        let state = session.state();
        assert_eq!((state.text.as_str(), state.detail.as_str()), ("a: the recording starts", "the recording starts"));
        assert_eq!((state.status, state.program.unwrap().name.as_str()), (Some(Status::Begins), "a"));
        session.attempts.failure = Some("no card".to_string());
        let state = session.state();
        assert_eq!((state.detail.as_str(), state.status), ("Cannot record: no card", Some(Status::Cannot("no card".to_string()))));
    }

    #[test]
    fn all_the_time_there_is_something_to_record_without_a_game() {
        let (mut session, notes) = idle();
        session.libraries_at = Some(Instant::now());
        assert!(!session.wanted() && !session.whole());
        session.settings.config.record = "always".to_string();
        assert!(session.wanted() && session.whole());
        assert_eq!(session.state().text, "the recording starts");
        session.take(Note::From(Event::Save(Clip::Whole)));
        assert_eq!(notes.starting("failed"), ["failed the recording is not running yet, try again in a few seconds"]);
        session.follow.scan(Instant::now(), &[game("a")]);
        assert!(session.whole(), "a game that was found is recorded with all around it");
        session.follow.choose(Instant::now(), game("b"), &[]);
        assert!(session.wanted() && !session.whole(), "the player asked for this program only");
        session.follow.release();
        assert!(session.whole());
    }

    #[test]
    fn copies_wait_for_the_first_look_and_the_end_of_a_game_and_can_be_cancelled() {
        let dir = std::env::temp_dir().join(format!("renver-copies-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("Replay 1.mp4");
        std::fs::write(&clip, "no video").unwrap();
        let (reports, inbox) = mpsc::channel();
        let (mut session, notes) = idle();
        session.compressor = Some(Compressor::start(dir.join("small-copies"), dir.clone(), move |text| drop(reports.send(text))));
        let add = |session: &Session| {
            let config = Config { compress: true, ..Config::default() };
            session.compressor.as_ref().unwrap().queue().add(clip.clone(), compress::Settings::of(&config).unwrap());
        };
        add(&session);
        session.advance();
        assert!(inbox.recv_timeout(Duration::from_millis(200)).is_err(), "nobody has looked for a game");
        session.libraries_at = Some(Instant::now());
        session.follow.scan(Instant::now(), &[game("a")]);
        session.advance();
        assert!(inbox.recv_timeout(Duration::from_millis(200)).is_err(), "a game runs");
        assert_eq!(session.state().copies, 1);
        session.take(Note::From(Event::CancelCopies));
        assert_eq!(notes.starting("tell"), ["tell Cancelled 1 small copy, the clip is kept."]);
        assert_eq!(session.state().copies, 0);

        add(&session);
        session.follow = Follow::default();
        session.advance();
        assert!(inbox.recv_timeout(secs(30)).unwrap().contains("The original is kept"));
        session.compressor.take().unwrap().stop();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_settings_are_known_before_the_keys() {
        let (notes, _) = told("order", "fps = 30\n", vec![Event::Quit]);
        let kinds: Vec<String> = notes.0.lock().unwrap().iter().map(|note| note.split(' ').next().unwrap().to_string()).collect();
        assert_eq!(kinds, ["state", "keys"]);
        assert_eq!(notes.starting("state"), ["state Starting"]);
    }

    #[test]
    fn a_tool_is_not_added_to_the_config() {
        let (notes, config) = told("tool", "# mine\n", vec![Event::Autodetect(r"D:\wallpaper_engine\wallpaper64.exe".into(), true), Event::Quit]);
        assert_eq!(config, "# mine\n");
        let told = notes.starting("tell");
        assert!(told.len() == 1 && told[0].contains("wallpaper64") && told[0].contains("never"), "{told:?}");
    }

    #[test]
    fn a_program_that_is_closed_cannot_be_chosen() {
        let (notes, config) = told("closed", "", vec![Event::RecordUntilClosed(r"C:\Tools\Paint.exe".into()), Event::Save(Clip::Whole), Event::Quit]);
        assert_eq!(notes.starting("tell"), ["tell Paint is not running any more."]);
        assert_eq!(notes.starting("failed"), ["failed no game is running"]);
        assert_eq!(config, "");
    }

    /// A session that is not running, with the defaults for a config.
    fn idle() -> (Session, Arc<Notes>) {
        let notes = Arc::new(Notes::default());
        let (sender, _) = mpsc::channel();
        (Session::new(Path::new(r"C:\renver-no-such-folder\config.toml"), sender, notes.clone()), notes)
    }

    #[test]
    fn what_a_guarded_game_leaves_behind_is_not_told() {
        let (mut session, notes) = idle();
        session.follow.scan(Instant::now(), &[game("a")]);
        session.refused = vec![2];
        // The game has closed its window, or it belongs to another program.
        (0..5).for_each(|_| session.reach(&[window(3, "x")]));
        assert_eq!(notes.starting("tell"), Vec::<String>::new());
        assert_eq!(session.describe(), "a: the recording starts");

        let minimised = Window { view: View::Minimised, ..window(2, "x") };
        (0..5).for_each(|_| session.reach(std::slice::from_ref(&minimised)));
        assert_eq!(notes.starting("tell Cannot record").len(), 1);
        // It closes, which is no news about the access.
        session.reach(&[]);
        assert!(session.describe().starts_with("Cannot record"), "{}", session.describe());
        assert_eq!(notes.starting("tell").len(), 1);
    }

    #[test]
    fn only_a_choice_can_be_released() {
        let (mut follow, now) = (Follow::default(), Instant::now());
        assert_eq!(follow.release(), Step::Keep);
        follow.scan(now, &[game("a")]);
        assert_eq!(follow.release(), Step::Keep);
        assert_eq!(follow.game(), Some(&game("a")));
        follow.choose(now, game("b"), &[]);
        assert_eq!(follow.release(), Step::Stop);
        assert_eq!(follow.game(), None);
        // The game that ran all the time need not wait.
        assert_eq!(follow.scan(now, &[game("a")]), Step::Start(game("a")));
    }

    #[test]
    fn stop_capturing_goes_back_to_the_search_at_once() {
        let (mut session, notes) = idle();
        session.follow.scan(Instant::now(), &[game("a")]);
        session.take(Note::From(Event::StopCapturing));
        assert_eq!(session.follow.game(), Some(&game("a")));
        assert!(session.libraries_at.is_none(), "there was nothing to look for");

        session.follow.choose(Instant::now(), game("b"), &[]);
        let round = session.round;
        session.take(Note::From(Event::StopCapturing));
        // Not that nothing is followed: a game may run on this computer.
        assert_ne!(session.follow.game(), Some(&game("b")));
        assert!(!session.follow.by_hand());
        assert!(session.round > round, "a start that is under way would go on");
        assert!(session.libraries_at.is_some(), "it did not look");
        assert_eq!(notes.starting("tell"), Vec::<String>::new());
    }

    #[test]
    fn a_list_that_comes_later_is_used_from_then_on() {
        let (mut session, _) = idle();
        let exe = r"C:\Games\game\bin\win64\cs2.exe";
        let ask = |session: &mut Session| session.finding(|find| find(exe, "SDL_app")).map(|game| game.name);
        assert_eq!(ask(&mut session), None);
        let list = List::parse(br#"[{"name": "Counter-Strike 2", "executables": [{"name": "win64/cs2.exe", "os": "win32"}]}]"#).unwrap();
        session.take(Note::Listed(list));
        assert_eq!(ask(&mut session).as_deref(), Some("Counter-Strike 2"));
    }

    #[test]
    fn a_list_that_comes_during_a_game_waits_for_its_end() {
        let (mut session, _) = idle();
        let exe = r"C:\Games\game\bin\win64\cs2.exe";
        let list = |name: &str| List::parse(format!(r#"[{{"name": "{name}", "executables": [{{"name": "win64/cs2.exe", "os": "win32"}}]}}]"#).as_bytes()).unwrap();
        let ask = |session: &mut Session| session.finding(|find| find(exe, "SDL_app")).map(|game| game.name);
        session.take(Note::Listed(list("Old name")));
        let found = Game { name: "Old name".to_string(), exe: exe.to_string(), from_games: false };
        session.follow.scan(Instant::now(), std::slice::from_ref(&found));

        session.take(Note::Listed(list("New name")));
        session.advance();
        // With the new name this would be another game.
        assert_eq!(ask(&mut session).as_deref(), Some("Old name"));
        assert_eq!(session.follow.scan(Instant::now(), &[found]), Step::Keep);

        session.follow = Follow::default();
        session.advance();
        assert_eq!(ask(&mut session).as_deref(), Some("New name"));
    }

    #[test]
    fn a_download_waits_for_the_first_look_and_for_the_end_of_a_game() {
        let (mut session, _) = idle();
        let busy = session.busy.clone();
        session.advance();
        assert!(busy.load(Ordering::Relaxed));
        session.libraries_at = Some(Instant::now());
        session.advance();
        assert!(!busy.load(Ordering::Relaxed));
        session.follow.scan(Instant::now(), &[game("a")]);
        session.advance();
        assert!(busy.load(Ordering::Relaxed));
    }
}
