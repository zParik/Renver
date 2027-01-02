//! nvr: an always-on replay buffer for games, in the style of NVIDIA
//! ShadowPlay Instant Replay.
//!
//! `nvr daemon` records while a game runs, or all the time when the config
//! or `--always` says so. `nvr save` writes the last minutes to a clip.
//! `nvr status` shows what the daemon is doing. `nvr overlay` opens the
//! settings panel on top of the game. `nvr reload` applies an edited config
//! file to the running daemon. `nvr compress` makes small copies of videos, and
//! `nvr copy` asks which audio tracks and which size a copy is to have.

mod audio;
mod card;
mod cuda;
mod detect;
mod encoder;
mod gbm;
mod gl;
mod displays;
mod hotkeys;
mod inputs;
mod ipc;
mod kms;
mod nvenc;
mod overlay;
mod recorder;
mod toplevel;
mod video;
mod voice;
mod window;

use nvr_core::{compress, config, ffi, keys, log, mux, ring, size};

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::IntoRawFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use compress::Compressor;
use compress::copy::{self, Request};
use config::{COMPRESS_SIZES, Config, Encoder, Track};
use nvr_core::hotkeys::Clip;
use nvr_core::inputs::layout::Layout;
use nvr_core::overlay::panel::{KeyState, Status};
use nvr_core::said::{Rest, Said};
use nvr_core::voice::Listening;
use hotkeys::{Action, Hotkeys};
use recorder::Recorder;
use window::remembered::{self, Remembered};
use window::{Aim, Picked, Source, Window};

const USAGE: &str = "usage: nvr daemon [--always] | nvr save | nvr save-short | nvr save-medium | nvr screenshot | nvr record | nvr status | nvr overlay | nvr reload | nvr compress [--size MB] FILE... | nvr copy [--track NAME] FILE... | nvr layout [FILE] | nvr --version

  daemon     record while a game is running, or all the time with
             record = \"always\" in the config
  --always   record all the time for this run, whatever the config says
  save       write the replay buffer to a clip, and start it afresh unless
             clip_clears_buffer = false in the config
  save-short, save-medium
             write the last short_clip_secs or medium_clip_secs seconds to a
             clip, and leave the buffer as it is
  screenshot save the picture that is recorded at the moment
  record     start recording to a file, or stop and save it
  status     show what the daemon is doing
  overlay    open the settings panel, or close it when it is open
  reload     apply the config file to the running daemon
  compress   make a copy of each video that fits into 10, 50 or 500 MB, by
             default compress_size_mb of the config. Needs no daemon
  copy       open a window to choose the audio tracks and the size of a copy
             of the video, and make it. With --track game, background, mic or
             discord, keep that track alone and ask nothing. Needs no daemon
  layout     print the keys of the input overlay as a layout file to edit:
             the usual ones, or those of a layout or NohBoard file";

/// Folder for clips saved while no game runs, when recording all the time.
const DESKTOP_FOLDER: &str = "Desktop";
/// How often to look for game processes.
const SCAN_INTERVAL: Duration = Duration::from_secs(2);
/// How long recording continues after the last game process is gone.
const STOP_DELAY: Duration = Duration::from_secs(10);
/// How long to wait before retrying after recording failed to start.
const RETRY_DELAY: Duration = Duration::from_secs(15);

enum Event {
    /// A client sent a command line and waits for the reply on the stream.
    Command(String, UnixStream),
    /// Result of a periodic scan: the name of a running game, if any.
    Scan(Option<String>),
    /// The compositor may have dropped the hotkeys.
    HotkeysDropped,
    /// The microphone heard the phrase that saves a clip.
    Heard,
    /// The daemon was told to stop.
    Quit,
}

/// Shows a desktop notification. Runs on its own thread, because the
/// notification service can take long to answer.
fn notify(text: String) {
    std::thread::spawn(move || notify_and_wait(&text));
}

/// Shows a desktop notification and returns once it has been handed over.
fn notify_and_wait(text: &str) {
    let _ = std::process::Command::new("notify-send").args(["--app-name=nvr", "nvr", text]).status();
}

/// Why the daemon is not recording: the last failure, else no game.
fn idle_reason(failure: &Option<String>) -> String {
    match failure {
        Some(error) => format!("cannot record: {error}"),
        None => "not recording, no game is running".to_string(),
    }
}

/// The same as a code.
fn idle_state(failure: &Option<String>) -> Status {
    failure.clone().map_or(Status::Idle, Status::Cannot)
}

/// `text` without line breaks and tabs. A line break would end the line of the
/// reply that it is in, and what follows would be read as another line.
fn one_line(text: &str) -> String {
    let parts: Vec<&str> = text.split(char::is_control).filter(|part| !part.is_empty()).collect();
    parts.join(" ")
}

/// The lines of `info` that say as codes what its lines in English say, each
/// after a line break. `Info::parse` reads them.
fn codes(status: &Status, keys: &[KeyState; Action::COUNT]) -> String {
    let mut lines = String::new();
    // The keys go first: `ipc::request` cuts blanks off the end of a reply,
    // and a refusal without a reason ends in a tab that has to stay.
    for (name, key) in ["save", "overlay", "record_key", "short_clip_key", "medium_clip_key", "screenshot_key"].into_iter().zip(keys) {
        let value = match key {
            KeyState::Unset => "unset".to_string(),
            KeyState::Registered => "registered".to_string(),
            KeyState::Used => "used".to_string(),
            KeyState::Taken(desktop) => format!("taken {}", one_line(desktop)),
            KeyState::Refused(desktop, reason) => format!("refused {}\t{}", one_line(desktop), one_line(reason)),
            KeyState::Sway(line) => format!("sway {}", one_line(line)),
            KeyState::Manual(command) => format!("manual {}", one_line(command)),
        };
        lines += &format!("\n{name}_state={value}");
    }
    lines += "\nstatus_code=";
    match status {
        Status::Idle => lines += "idle",
        Status::Starting => lines += "starting",
        Status::Begins => lines += "begins",
        Status::Cannot(why) => lines += &format!("cannot\nstatus_why={}", one_line(why)),
        Status::Recording { output, size: (width, height), fps, codec, of, mib } => {
            lines += &format!("recording\nstatus_size={width}x{height}\nstatus_fps={fps}\nstatus_of={of}");
            for (name, value) in [("output", output.clone()), ("codec", codec.clone()), ("mib", mib.map(|mib| mib.to_string()))] {
                if let Some(value) = value {
                    lines += &format!("\nstatus_{name}={}", one_line(&value));
                }
            }
        }
    }
    lines
}

/// Write end of the pipe that `on_signal` wakes the daemon through.
static QUIT_PIPE: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_signal(_signal: libc::c_int) {
    // Only `write` here: a signal handler may call very little else.
    unsafe { libc::write(QUIT_PIPE.load(Ordering::Relaxed), [0u8].as_ptr().cast(), 1) };
}

/// Sends `Event::Quit` when the daemon gets SIGTERM, SIGINT or SIGHUP, so
/// that it can take its hotkeys back out of the compositor before it exits.
fn quit_on_signals(events: Sender<Event>) -> Result<(), String> {
    let (mut woken, waker) = std::io::pipe().map_err(|e| format!("cannot create a pipe: {e}"))?;
    QUIT_PIPE.store(waker.into_raw_fd(), Ordering::Relaxed);
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            libc::sigaction(signal, std::ptr::null(), &mut action);
            // A signal that the parent process had ignored stays ignored.
            if action.sa_sigaction != libc::SIG_IGN {
                action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
                action.sa_flags = libc::SA_RESTART;
                libc::sigaction(signal, &action, std::ptr::null_mut());
            }
        }
    }
    std::thread::spawn(move || {
        if woken.read_exact(&mut [0]).is_ok() {
            let _ = events.send(Event::Quit);
        }
    });
    Ok(())
}

/// Ends the process when the main thread panics. Without it the process stays,
/// records nothing and answers nothing: the libraries of the graphics card wait
/// at the exit for threads that still encode.
fn end_on_panic() {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        usual(panic);
        if std::thread::current().name() == Some("main") {
            // SAFETY: ends the process without the exit handlers.
            unsafe { libc::_exit(101) };
        }
    }));
}

/// What reading the config file again leads to.
#[derive(Debug, PartialEq)]
struct Reload {
    /// The settings to run with from now on.
    config: Config,
    /// Settings that restart recording kept their running values.
    held: bool,
    /// `record` kept its running value, because taking the new one stops
    /// the recording.
    kept: bool,
    /// The recording stops: `record` is "games" now and no game runs.
    stops: bool,
}

/// Decides what a daemon that runs with `old` does with the config `file`.
/// Only with `restart` set may a running recording start over or stop.
/// Without it, the settings that would do either keep their running values.
///
/// A recording stops when `record` goes from "always" to "games" while no
/// `game` runs. With `--always` (`flag`) the config does not decide when to
/// record, so nothing stops.
fn plan(flag: bool, recording: bool, game: bool, restart: bool, old: &Config, file: Config) -> Reload {
    let held = !restart && recording && old.needs_restart(&file);
    let ends = recording && !flag && !game && old.always() && !file.always();
    let (kept, stops) = (ends && !restart, ends && restart);
    let mut config = if held { file.with_recording_of(old) } else { file };
    if kept {
        config.record = old.record.clone();
    }
    Reload { config, held, kept, stops }
}

/// What the daemon knows between two events.
struct Daemon {
    config: Config,
    /// Started with `--always`: record all the time for this run, whatever
    /// the config says.
    always: bool,
    recorder: Option<Recorder>,
    /// The user records the whole screen to a file, which no game started.
    filming: bool,
    /// Why the last attempt to record failed, while that game still runs.
    failure: Option<String>,
    /// The game that clips are filed under. It outlives the game by
    /// `STOP_DELAY`, like the recording does.
    game: Option<String>,
    /// The window the user picked, until it closes.
    picked: Option<Window>,
    /// `picked` was not picked just now, but is a remembered window that
    /// opened. It counts like a detected game.
    by_itself: bool,
    /// The windows that are picked by themselves when they open.
    remembered: Remembered,
    last_game: Instant,
    retry_at: Instant,
    hotkeys: Hotkeys,
    /// The last source the user was told about: the whole screen, recorded
    /// in place of the game's window.
    told: Option<Source>,
    /// Makes the small copies of saved clips.
    compressor: Compressor,
    /// Listens for the phrase that saves a clip, while that is on and a
    /// recording runs.
    listening: Listening,
}

/// What `told` becomes when a recording holds `source`, and whether the user
/// is told now. A game that shows no window is announced each time it
/// happens. A desktop that cannot record one window is announced once, not
/// with every game.
fn announce(told: Option<Source>, source: &Source) -> (Option<Source>, bool) {
    match source.is_fallback() {
        true if told.as_ref() == Some(source) => (told, false),
        true => (Some(source.clone()), true),
        false if told == Some(Source::NoWindow) => (None, false),
        false => (told, false),
    }
}

impl Daemon {
    /// True when there is something to record: all the time by `--always`
    /// or by the config, while the user records to a file, else while a game
    /// runs.
    fn wanted(&self) -> bool {
        self.all_the_time() || self.game.is_some()
    }

    /// The whole screen is recorded, and not when a game says so.
    fn all_the_time(&self) -> bool {
        self.always || self.config.always() || self.filming
    }

    /// Starts recording to a file, or ends the recording that runs. It holds
    /// what clips hold at the moment, and the whole screen without a game.
    fn record(&mut self) -> String {
        if self.recorder.as_ref().is_some_and(|recorder| recorder.filmed().is_some()) {
            self.recorder.as_mut().unwrap().end_film();
            self.filming = false;
            self.follow("recording to a file ended");
            self.steer();
            return Said::FilmStopped.english();
        }
        self.filming = !self.wanted();
        self.retry_at = Instant::now();
        self.start_if_due();
        let game = self.game.clone();
        let started = match &mut self.recorder {
            Some(recorder) => recorder.film(game.as_deref().unwrap_or(DESKTOP_FOLDER), |result| match result {
                Ok(path) => notify(format!("Recording saved: {}", path.display())),
                Err(error) => {
                    log!("a problem with the recording: {error}");
                    notify(format!("Recording problem: {error}"));
                }
            }),
            None => Err(idle_reason(&self.failure)),
        };
        match started {
            Ok(path) => {
                notify("Recording started".to_string());
                Said::FilmTo(path.display().to_string()).english()
            }
            Err(error) => {
                // `start_if_due` has told the user why nothing records.
                if self.recorder.is_some() {
                    notify(format!("Cannot record to a file: {error}"));
                }
                self.filming = false;
                self.follow("nothing is recorded to a file");
                format!("error: {error}")
            }
        }
    }

    /// What a recording holds: the picked window while there is one, else
    /// the game's window whenever it is the game that decides when to record.
    fn aim(&self) -> Aim {
        let always = self.all_the_time();
        let picked = self.picked.as_ref().filter(|_| !(always && self.by_itself)).map(Picked::of);
        Aim { one_window: picked.is_some() || !always, picked, notifications: self.config.notifications_in_clips }
    }

    /// The window the user was in last, unless it is recorded already.
    fn pickable(&self) -> Result<Option<Window>, String> {
        let windows = window::desktop()?.windows()?;
        let aim = self.aim();
        let recorded = window::target(&windows, aim.picked).filter(|_| aim.one_window);
        Ok(windows.iter().find(|window| window.focused).filter(|window| Some(*window) != recorded).cloned())
    }

    /// Records the window with the desktop's number `id` until it closes.
    fn capture(&mut self, id: &str) -> Result<String, String> {
        let id = u64::from_str_radix(id, 16).map_err(|_| "capture needs the number of a window")?;
        let window = window::desktop()?.windows()?.into_iter().find(|window| window.id == id && window.pid != 0).ok_or("that window is closed")?;
        let name = window.name.clone();
        log!("capturing the window of {name} until it closes");
        (self.picked, self.by_itself) = (Some(window), false);
        self.game = Some(name.clone());
        self.last_game = Instant::now();
        // The user asked, so try now, also after a failure.
        self.retry_at = Instant::now();
        self.compressor.set_game(true);
        self.follow("no window to record");
        self.steer();
        match &self.failure {
            Some(error) if self.recorder.is_none() => Err(format!("cannot record: {error}")),
            _ => Ok(Said::Capturing(name).english()),
        }
    }

    /// Lets go of the picked window. A game that runs is recorded again.
    fn release(&mut self) -> String {
        let Some(window) = self.picked.take() else { return Said::NoWindow.english() };
        // Else a remembered window would be captured again at once.
        if let Ok(windows) = window::desktop().and_then(|mut desktop| desktop.windows()) {
            self.remembered.pass(&window.name, &windows);
        }
        self.game = detect::running_game();
        self.compressor.set_game(self.game.is_some());
        self.follow("capture stopped");
        self.steer();
        Said::Released(window.name).english()
    }

    /// Captures windows called `name` by themselves, from the next one on.
    fn remember(&mut self, name: &str) -> Result<String, String> {
        self.remembered.add(name, &window::desktop()?.windows()?)?;
        Ok(Said::Remembered(name.to_string()).english())
    }

    fn forget(&mut self, name: &str) -> Result<String, String> {
        self.remembered.remove(name)?;
        Ok(Said::Forgotten(name.to_string()).english())
    }

    /// Lets go of a picked window that closed, and picks a remembered one
    /// that opened. A game that is detected goes before a remembered window.
    fn look_at_windows(&mut self, game_runs: bool) {
        if self.picked.is_none() && self.remembered.is_empty() {
            return;
        }
        // A list that cannot be read says nothing about the windows.
        let Ok(windows) = window::desktop().and_then(|mut desktop| desktop.windows()) else { return };
        if let Some(window) = self.picked.take_if(|window| Picked::of(window).find(&windows).is_none()) {
            log!("the captured window of {} closed", window.name);
        }
        if game_runs && self.by_itself {
            self.picked = None;
        }
        if !game_runs && self.picked.is_none() {
            self.picked = self.remembered.due(&windows);
            self.by_itself = self.picked.is_some();
            if let Some(window) = &self.picked {
                log!("{} opened, capturing its window until it closes", window.name);
            }
        }
    }

    /// Passes the mode on to a running recording, and tells the
    /// user when the whole screen is recorded in place of the game's window.
    /// The recording is never started over for this.
    fn steer(&mut self) {
        let Some(recorder) = &self.recorder else { return };
        recorder.set_aim(self.aim());
        let source = recorder.source();
        let (told, now) = announce(self.told.take(), &source);
        self.told = told;
        if now {
            notify(format!("Recording {}", source.words()));
        }
    }

    /// Starts recording unless it runs already or failed a moment ago.
    fn start_if_due(&mut self) {
        if self.recorder.is_some() || Instant::now() < self.retry_at {
            return;
        }
        match Recorder::start(&self.config, self.aim()) {
            Ok(started) => {
                log!("{}", started.status());
                self.recorder = Some(started);
                self.failure = None;
            }
            Err(error) => {
                log!("cannot record: {error}");
                // Tell the user once, not on every retry.
                if self.failure.as_ref() != Some(&error) {
                    notify(format!("Cannot record: {error}"));
                }
                self.failure = Some(error);
                self.retry_at = Instant::now() + RETRY_DELAY;
            }
        }
    }

    fn scan(&mut self, running: Option<String>) {
        if self.recorder.as_ref().is_some_and(|r| !r.is_alive()) {
            self.recorder.take().unwrap().stop();
            self.retry_at = Instant::now() + RETRY_DELAY;
        }
        // A recording to a file can end by itself, for one on a full disk.
        self.filming &= self.recorder.as_ref().is_some_and(|recorder| recorder.filmed().is_some());
        self.look_at_windows(running.is_some());
        let running = self.picked.as_ref().map(|window| window.name.clone()).or(running);
        if running.is_some() {
            self.game = running;
            self.last_game = Instant::now();
        } else if self.last_game.elapsed() >= STOP_DELAY {
            self.game = None;
        }
        self.compressor.set_game(self.game.is_some());
        self.follow("game closed");
        self.steer();
    }

    /// Starts or stops recording to match what is wanted. `why` goes into
    /// the log when a recording stops.
    fn follow(&mut self, why: &str) {
        if self.wanted() {
            self.start_if_due();
        } else {
            self.failure = None;
            if let Some(recorder) = self.recorder.take() {
                recorder.stop();
                log!("{why}, recording stopped");
            }
        }
        self.listen();
    }

    /// Listens for the phrase that saves a clip while it is on and a
    /// recording runs. The microphone is left alone at any other time.
    fn listen(&mut self) {
        let on = self.config.voice_clip && self.recorder.is_some();
        self.listening.follow(on.then(|| self.config.voice_clip_strictness.tolerance()), |line| log!("{line}"));
    }

    /// Writes the replay buffer, or the end of it, to a clip and tells the user
    /// what came of it. A client that waits on `stream` is told too. Does
    /// nothing while nothing records.
    fn save(&self, clip: Clip, mut stream: Option<UnixStream>) {
        let Some(recorder) = &self.recorder else { return };
        let (queue, small) = (self.compressor.queue(), compress::Settings::of(&self.config));
        recorder.save(self.game.as_deref().unwrap_or(DESKTOP_FOLDER), self.config.clip_secs(clip), self.config.clears_buffer(clip), move |result| match result {
            Ok(path) => {
                if let Some(stream) = &mut stream {
                    let _ = writeln!(stream, "{}", Said::Saved(path.display().to_string()).english());
                }
                notify(format!("Replay saved: {}", path.display()));
                if let Some(small) = small {
                    queue.add(path, small);
                }
            }
            Err(error) => {
                if let Some(stream) = &mut stream {
                    let _ = writeln!(stream, "error: {error}");
                }
                notify(format!("Replay not saved: {error}"));
            }
        });
    }

    /// Saves the picture that is recorded at the moment, and tells the user
    /// and `stream` what came of it, also when nothing records.
    fn screenshot(&self, mut stream: UnixStream) {
        let mut tell = move |result: Result<PathBuf, String>| {
            let (reply, text) = match result {
                Ok(path) => (Said::Saved(path.display().to_string()).english(), format!("Screenshot saved: {}", path.display())),
                Err(error) => (format!("error: {error}"), format!("Screenshot not saved: {error}")),
            };
            let _ = writeln!(stream, "{reply}");
            notify(text);
        };
        match &self.recorder {
            Some(recorder) => recorder.screenshot(self.game.as_deref().unwrap_or(DESKTOP_FOLDER), tell),
            None => tell(Err(idle_reason(&self.failure))),
        }
    }

    /// One line on what the daemon is doing.
    fn status(&self) -> String {
        match &self.recorder {
            Some(recorder) => recorder.status(),
            None => idle_reason(&self.failure),
        }
    }

    /// The same as a code.
    fn state(&self) -> Status {
        self.recorder.as_ref().map_or_else(|| idle_state(&self.failure), Recorder::state)
    }

    /// What a running recording holds: the game's window or the whole
    /// screen.
    fn source(&self) -> Option<Source> {
        self.recorder.as_ref().map(Recorder::source)
    }

    /// `source` in words.
    fn source_words(&self) -> Option<String> {
        self.source().map(|source| match source {
            Source::Window if self.aim().picked.is_some() => "the window you picked only".to_string(),
            source => source.words(),
        })
    }

    /// Reads the config file again and applies what changed. With `restart`
    /// set, recording starts over when `Config::needs_restart` says so, and
    /// stops when the new `record` leaves nothing to record. Without it a
    /// running recording is never stopped: the settings that would stop it
    /// keep their running values until the next `reload`.
    fn reload(&mut self, restart: bool) -> Result<String, String> {
        let Reload { config, held, kept, stops } = plan(self.always || self.filming, self.recorder.is_some(), self.game.is_some(), restart, &self.config, Config::load()?);
        let restart = self.config.needs_restart(&config);
        self.config = config;
        self.hotkeys.apply(self.config.keys());
        // The phrase may be another one now.
        self.listening.renew();
        let restarted = restart && !stops && self.recorder.is_some();
        if restarted {
            self.recorder.take().unwrap().stop();
            self.filming = false;
        }
        if let Some(recorder) = &mut self.recorder {
            recorder.retune(&self.config);
        }
        // New settings are a reason to try now, also after a failure.
        self.retry_at = Instant::now();
        self.follow("record is games and no game is running");
        self.steer();
        let rest = match (restarted, &self.failure) {
            _ if stops => Rest::Stopped,
            (true, None) => Rest::Restarted,
            (true, Some(error)) => return Err(format!("settings applied, but recording did not start again: {error}")),
            (false, _) if held && kept => Rest::ExceptRestartOrStop,
            (false, _) if held => Rest::ExceptRestart,
            (false, _) if kept => Rest::ExceptStop,
            (false, _) => Rest::All,
        };
        Ok(Said::Applied(rest).english())
    }

    fn command(&mut self, command: &str, mut stream: UnixStream) {
        let reply = match command {
            "status" => {
                let source = self.source_words().map(|words| format!("\nsource: {words}")).unwrap_or_default();
                let hotkeys: Vec<String> = Action::ALL.into_iter().map(|action| self.hotkeys.line(action)).collect();
                let problem = self.recorder.as_ref().and_then(Recorder::input_problem).map(|problem| format!("\nno input overlay: {problem}")).unwrap_or_default();
                format!("{}{source}{problem}\n{}", self.status(), hotkeys.join("\n"))
            }
            // The same as `status`, in a form for the settings panel, with
            // the settings a recording runs with and what its buffer holds.
            "info" => {
                let state = if self.recorder.is_some() { "recording" } else { "idle" };
                let game = self.game.as_deref().unwrap_or_default();
                let mut info = format!("state={state}\ngame={game}\nstatus={}\nsave={}\noverlay={}", self.status(), self.hotkeys.line(Action::Save), self.hotkeys.line(Action::Overlay));
                let tracks: Vec<&str> = self.config.audio_tracks.iter().map(|track| track.key()).collect();
                info += &format!("\nfps={}\nbitrate_mbps={}\ncodec={}\naudio_tracks={}", self.config.fps, self.config.bitrate_mbps, self.config.codec, tracks.join(","));
                // `known_tracks` lists every track this daemon can record.
                // The panel offers no track that is missing here, because
                // this daemon would reject a config that names it.
                let known: Vec<&str> = Track::ALL.iter().map(|track| track.key()).collect();
                info += &format!("\nknown_tracks={}", known.join(","));
                // `record` is the mode from the config; `always` says that
                // `--always` overrides it for this run.
                info += &format!("\nrecord={}\nalways={}", self.config.record, self.always);
                // Says that this daemon knows the setting, and whether the
                // helper it needs is installed. The panel does not write the
                // setting for a daemon that would reject it.
                info += &format!("\ninput_overlay={}", if inputs::installed() { "known" } else { "missing" });
                // `monitor` is the display that the config names, and each
                // `display` line one that it could name.
                info += &format!("\nmonitor={}", self.config.monitor.as_deref().unwrap_or_default());
                let mut displays = displays::list();
                // The first is the one that is recorded while none is named,
                // and a running recording knows that better than their sizes.
                if let Some(recorder) = self.recorder.as_ref().filter(|_| self.config.monitor.is_none() && !self.aim().one_window) {
                    displays.sort_by_key(|display| display.name != recorder.output());
                }
                for display in displays {
                    info += &format!("\ndisplay={} {}", display.name, display.label);
                }
                // The seconds in the file that is being recorded. The empty
                // line says that this daemon can.
                let filmed = self.recorder.as_ref().and_then(Recorder::filmed).map(|secs| secs.to_string()).unwrap_or_default();
                info += &format!("\nrecord_key={}\nfilm={filmed}", self.hotkeys.line(Action::Record));
                // Says that this daemon knows the settings for small copies.
                info += &format!("\ncolors=known\ncompress=known\ncopies={}", self.compressor.count());
                // Says that this daemon knows the phrase that saves a clip,
                // and why it does not listen for it although it is on.
                info += "\nvoice=known";
                // Says that this daemon knows the shorter clips, screenshots
                // and whether a clip empties the buffer.
                info += "\nclips=known";
                // Says that this daemon reads a config file that names the
                // language of the panel, and one that names its colours.
                info += "\nlanguage=known\nsystem_theme=known";
                for (name, action) in [("short_clip_key", Action::SaveShort), ("medium_clip_key", Action::SaveMedium), ("screenshot_key", Action::Screenshot)] {
                    info += &format!("\n{name}={}", self.hotkeys.line(action));
                }
                // Says that notifications can be let into clips here: only
                // Hyprland keeps them out while it shows the game.
                if self.config.fullscreen_from_screen && ipc::hyprland_dir().is_some() {
                    info += "\nnotifications=known";
                }
                if let Some(problem) = self.listening.problem() {
                    info += &format!("\nvoice_problem={problem}");
                }
                if let Some(recorder) = &self.recorder {
                    info += &format!("\nbuffered={}", recorder.buffered_secs());
                    if let Some(problem) = recorder.input_problem() {
                        info += &format!("\ninput_problem={problem}");
                    }
                }
                // `source` names what is recorded, `source_detail` says it
                // in words, with the reason when it is not what was asked.
                if let (Some(source), Some(words)) = (self.source(), self.source_words()) {
                    info += &format!("\nsource={}\nsource_detail={words}", source.key());
                }
                // `picked` is the window that is captured until it closes,
                // `window` the one that `capture` can be asked for.
                let pickable = self.pickable();
                info += &format!("\ncapture={}", if pickable.is_ok() { "known" } else { "missing" });
                let picked = self.picked.as_ref().filter(|_| self.aim().picked.is_some());
                let window = picked.cloned().or(pickable.ok().flatten());
                if let Some(window) = window {
                    info += &match picked {
                        Some(_) => format!("\npicked={}", window.name),
                        None => format!("\nwindow={:x} {}", window.id, window.name),
                    };
                    // Whether that window is captured by itself from now on.
                    if window.name != window::UNNAMED {
                        info += &format!("\nremembered={}", self.remembered.has(&window.name));
                    }
                }
                // The status and the hotkeys once more, for a panel that says
                // them in its own language. It takes the keys themselves from
                // the lines above, and the seconds from `buffered`.
                info + &codes(&self.state(), &Action::ALL.map(|action| self.hotkeys.state(action)))
            }
            // `reload` may start the recording over or stop it. `retune`
            // never does, which is what the panel asks for until the user
            // confirms.
            "reload" | "retune" => match self.reload(command == "reload") {
                Ok(done) => done,
                Err(error) => format!("error: {error}"),
            },
            "cancel-copies" => match self.compressor.drop_all() {
                0 => Said::CopiesNone.english(),
                count => Said::CopiesCancelled(count as u32).english(),
            },
            "save" | "save-short" | "save-medium" => {
                let clip = Action::ALL.into_iter().filter(|action| action.subcommand() == command).find_map(Action::clip);
                match (clip, &self.recorder) {
                    // The reply follows when the clip is written.
                    (Some(clip), Some(_)) => return self.save(clip, Some(stream)),
                    _ => format!("error: {}", idle_reason(&self.failure)),
                }
            }
            "screenshot" => return self.screenshot(stream),
            "record" => self.record(),
            "release" => self.release(),
            // The panel records the phrase: saying it there is no wish for a clip.
            "hush" => {
                self.listening.hush();
                "not listening for the phrase for a moment".to_string()
            }
            _ => {
                let done = match command.split_once(' ') {
                    Some(("capture", id)) => self.capture(id),
                    Some(("remember", name)) => self.remember(name),
                    Some(("forget", name)) => self.forget(name),
                    _ => Err("unknown command".to_string()),
                };
                done.unwrap_or_else(|error| format!("error: {error}"))
            }
        };
        let _ = writeln!(stream, "{reply}");
    }
}

fn daemon(always: bool) -> Result<(), String> {
    end_on_panic();
    let config = Config::load()?;
    let path = ipc::socket_path();
    let listener = ipc::claim(&path)?.ok_or("the daemon is already running")?;

    let (events, inbox) = mpsc::channel();
    quit_on_signals(events.clone())?;
    {
        let events = events.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                if BufReader::new(&stream).read_line(&mut line).is_ok() {
                    let _ = events.send(Event::Command(line.trim().to_string(), stream));
                }
            }
        });
    }
    let hotkeys = {
        let events = events.clone();
        Hotkeys::new(move || {
            let _ = events.send(Event::HotkeysDropped);
        })
    };
    {
        let events = events.clone();
        std::thread::spawn(move || loop {
            let _ = events.send(Event::Scan(detect::running_game()));
            std::thread::sleep(SCAN_INTERVAL);
        });
    }

    let compressor = Compressor::start(compress::list_path(), config.output_dir(), |text| {
        log!("{text}");
        notify(text);
    });
    let listening = {
        let events = events.clone();
        Listening::new(nvr_core::voice::path(), voice::capture, move || drop(events.send(Event::Heard)))
    };
    let mut daemon = Daemon { config, always, recorder: None, filming: false, failure: None, game: None, picked: None, by_itself: false, remembered: Remembered::load(remembered::path()), last_game: Instant::now(), retry_at: Instant::now(), hotkeys, told: None, compressor, listening };
    daemon.hotkeys.apply(daemon.config.keys());
    for action in Action::ALL {
        log!("{}", daemon.hotkeys.line(action));
    }
    for event in inbox {
        match event {
            Event::Scan(running) => daemon.scan(running),
            Event::Command(command, stream) => daemon.command(&command, stream),
            Event::HotkeysDropped => daemon.hotkeys.refresh(),
            Event::Heard => {
                log!("heard the phrase that saves a clip");
                daemon.save(Clip::Whole, None);
            }
            Event::Quit => break,
        }
    }
    // First, so that an encoder which got the same signal is no failure.
    daemon.compressor.cancel();
    daemon.listening.renew();
    daemon.hotkeys.clear();
    let _ = std::fs::remove_file(&path);
    if let Some(recorder) = daemon.recorder.take() {
        recorder.stop();
    }
    daemon.compressor.stop();
    Ok(())
}

/// Sends one command to the daemon and prints its reply.
fn client(command: &str) -> Result<(), String> {
    println!("{}", ipc::request(command)?);
    Ok(())
}

/// `nvr compress`: makes small copies of any videos. File managers start it,
/// where nobody reads its output, so it also shows notifications.
fn compress_command(args: &[OsString]) -> Result<(), String> {
    let (files, size, encoder, stop) = compress_request(args).inspect_err(|error| notify_and_wait(&format!("No video was compressed: {error}")))?;
    compress::compress_files(&files, size, encoder, || detect::running_game().is_some(), &stop, |text| {
        println!("{text}");
        notify_and_wait(text);
    })
}

/// `nvr copy`: asks what a copy of a video is to hold, or keeps the track that
/// is named, and makes it. File managers start it, so it tells the outcome in a
/// notification.
fn copy_command(args: &[OsString]) -> Result<(), String> {
    let game = || detect::running_game().is_some();
    let tell = |text: &str| {
        println!("{text}");
        notify_and_wait(text);
    };
    let ask = |video: &Path| {
        let config = Config::load()?;
        let Some((source, wish)) = overlay::copy::ask(video, &config)? else { return Ok(()) };
        let copy = source.save(&wish, config.compress_encoder, game(), &*stop_on_signals()?)?;
        tell(&format!("Copy saved: {}", copy.display()));
        Ok(())
    };
    let done = Request::read(args).and_then(|request| match request {
        Request::Ask(video) => ask(video),
        Request::Keep(track, videos) => {
            let stop = stop_on_signals()?;
            let mut failed = 0;
            for video in &videos {
                match copy::save_track(video, track, game(), &stop) {
                    Ok(text) => tell(&text),
                    Err(_) if stop.load(Ordering::Relaxed) => return Ok(()),
                    Err(error) => {
                        failed += 1;
                        tell(&format!("No copy of {}: {error}", video.file_name().unwrap_or(video.as_os_str()).to_string_lossy()));
                    }
                }
            }
            // Each was told already.
            if failed > 0 { std::process::exit(1) } else { Ok(()) }
        }
    });
    done.inspect_err(|error: &String| notify_and_wait(&format!("No copy was made: {error}")))
}

/// Prints a layout of the input overlay as a file to edit.
fn layout_command(args: &[OsString]) -> Result<(), String> {
    let layout = match args {
        [] => Layout::built_in(),
        [file] => Layout::read(Path::new(file))?,
        _ => return Err("more than one file given".to_string()),
    };
    print!("{}", layout.to_file());
    Ok(())
}

/// What `nvr compress` has to do, and the flag that a signal sets to end it.
fn compress_request(args: &[OsString]) -> Result<(Vec<PathBuf>, u32, Encoder, Arc<AtomicBool>), String> {
    let config = Config::load()?;
    let (size, files) = match args {
        [flag, size, files @ ..] if flag == "--size" => {
            let size = size.to_str().and_then(|size| size.parse().ok()).filter(|size| COMPRESS_SIZES.contains(size));
            (size.ok_or("--size must be 10, 50 or 500")?, files)
        }
        files => (config.compress_size_mb, files),
    };
    if files.is_empty() {
        return Err("no video given".to_string());
    }
    Ok((files.iter().map(PathBuf::from).collect(), size, config.compress_encoder, stop_on_signals()?))
}

/// A flag that a signal sets, so that quitting removes the unfinished copy.
fn stop_on_signals() -> Result<Arc<AtomicBool>, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let (events, inbox) = mpsc::channel();
    quit_on_signals(events)?;
    let stopped = stop.clone();
    std::thread::spawn(move || {
        if inbox.recv().is_ok() {
            stopped.store(true, Ordering::Relaxed);
        }
    });
    Ok(stop)
}

fn main() -> ExitCode {
    // File names need not be valid text.
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    // The daemon is what records. The panel opens a browser, which would get
    // the setting too.
    if args.first().is_some_and(|command| command == "daemon") {
        // SAFETY: this is the only thread so far.
        unsafe { cuda::keep_performance_state() };
    }
    if args.first().is_some_and(|command| command == "compress") {
        return finish(compress_command(&args[1..]));
    }
    if args.first().is_some_and(|command| command == "copy") {
        return finish(copy_command(&args[1..]));
    }
    if args.first().is_some_and(|command| command == "layout") {
        return finish(layout_command(&args[1..]));
    }
    let args: Vec<String> = args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["daemon"] => daemon(false),
        ["daemon", "--always"] => daemon(true),
        [command @ ("save" | "save-short" | "save-medium" | "screenshot" | "record")] => client(command),
        ["status"] => client("status"),
        // A hotkey starts the panel, and then nobody reads its error output.
        ["overlay"] => overlay::run().inspect_err(|error| notify_and_wait(&format!("The settings panel did not open: {error}"))),
        ["reload"] => client("reload"),
        ["--version"] => {
            println!("nvr {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    finish(result)
}

fn finish(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use nvr_core::overlay::panel::Info;

    use super::*;

    fn mode(record: &str) -> Config {
        Config { record: record.to_string(), ..Config::default() }
    }

    /// `plan` for a daemon without `--always`, as (record, held, kept, stops).
    fn planned(recording: bool, game: bool, restart: bool, old: &Config, file: &Config) -> (String, bool, bool, bool) {
        let Reload { config, held, kept, stops } = plan(false, recording, game, restart, old, file.clone());
        (config.record, held, kept, stops)
    }

    #[test]
    fn the_state_without_a_recording_is_idle_or_why_there_is_none() {
        assert_eq!((idle_reason(&None).as_str(), idle_state(&None)), ("not recording, no game is running", Status::Idle));
        let why = "no screen: HDMI A 1 is off".to_string();
        let failure = Some(why.clone());
        assert_eq!((idle_reason(&failure).as_str(), idle_state(&failure)), ("cannot record: no screen: HDMI A 1 is off", Status::Cannot(why)));
    }

    /// What the panel reads in a reply that ends with these codes.
    fn read_back(status: &Status, keys: [KeyState; Action::COUNT]) -> Info {
        // As it comes out of `ipc::request`.
        Info::parse(format!("state=idle\nstatus=in English\nsave=save key: not set{}\n", codes(status, &keys)).trim())
    }

    #[test]
    fn the_panel_reads_the_codes_as_they_were_meant() {
        let said = |text: &str| text.to_string();
        let states = [
            Status::Idle,
            Status::Cannot(said("no card: a = b, and no \"c d\"")),
            Status::Cannot(String::new()),
            Status::Recording { output: Some(said("test pattern")), size: (2560, 1440), fps: 60, codec: Some(said("h264")), of: 300, mib: Some(0) },
        ];
        let keys = [
            KeyState::Unset,
            KeyState::Registered,
            KeyState::Taken(said("KDE Plasma")),
            KeyState::Refused(said("KDE Plasma"), said("no: such = key")),
            KeyState::Sway(said("bindsym Mod1+F10 exec nvr save")),
            KeyState::Manual(said("nvr save-short")),
        ];
        for state in states {
            // Each key is in each state once.
            for turn in 0..keys.len() {
                let mut keys = keys.clone();
                keys.rotate_left(turn);
                let info = read_back(&state, keys.clone());
                assert_eq!((info.state.as_ref(), info.key_states), (Some(&state), keys.map(Some)));
                assert_eq!((info.status.as_str(), info.keys[0].as_str()), ("in English", "save key: not set"));
            }
        }
        // A compositor that gives no reason has still refused.
        let silent = std::array::from_fn(|_| KeyState::Refused(said("Hyprland"), String::new()));
        assert_eq!(read_back(&Status::Idle, silent.clone()).key_states, silent.map(Some));
    }

    #[test]
    fn a_reason_over_several_lines_stays_in_its_own_line_of_the_reply() {
        let reason = "bad argument\r\n\tstatus_code=idle\n\nstate=recording\n";
        let refused = |reason: &str| std::array::from_fn(|_| KeyState::Refused("Hyprland".to_string(), reason.to_string()));
        let info = read_back(&Status::Cannot(reason.to_string()), refused(reason));
        let line = "bad argument status_code=idle state=recording";
        assert_eq!((info.state, info.key_states), (Some(Status::Cannot(line.to_string())), refused(line).map(Some)));
        assert!(!info.recording);
    }

    #[test]
    fn a_game_without_a_window_is_announced_each_time_and_a_missing_protocol_once() {
        let missing = Source::Unsupported("the compositor lacks ext_image_copy_capture_manager_v1".into());
        // Nothing to say while the window or the wanted screen is recorded.
        for source in [Source::Window, Source::Waiting, Source::Screen] {
            assert_eq!(announce(None, &source), (None, false));
        }
        // Told once per time the game shows no window.
        assert_eq!(announce(None, &Source::NoWindow), (Some(Source::NoWindow), true));
        assert_eq!(announce(Some(Source::NoWindow), &Source::NoWindow), (Some(Source::NoWindow), false));
        assert_eq!(announce(Some(Source::NoWindow), &Source::Window), (None, false));
        assert_eq!(announce(None, &Source::NoWindow), (Some(Source::NoWindow), true));
        // Told once per reason, also across recordings.
        assert_eq!(announce(None, &missing), (Some(missing.clone()), true));
        assert_eq!(announce(Some(missing.clone()), &missing), (Some(missing.clone()), false));
        assert_eq!(announce(Some(missing.clone()), &Source::Screen), (Some(missing.clone()), false));
        assert_eq!(announce(Some(missing.clone()), &Source::NoWindow), (Some(Source::NoWindow), true));
    }

    #[test]
    fn recording_all_the_time_is_taken_at_once_and_stops_nothing() {
        for (recording, game, restart) in [(false, false, false), (true, true, false), (true, true, true), (false, false, true)] {
            assert_eq!(planned(recording, game, restart, &mode("games"), &mode("always")), ("always".to_string(), false, false, false));
        }
    }

    #[test]
    fn leaving_always_with_no_game_is_held_by_retune_and_stops_on_reload() {
        let (always, games) = (mode("always"), mode("games"));
        assert_eq!(planned(true, false, false, &always, &games), ("always".to_string(), false, true, false));
        assert_eq!(planned(true, false, true, &always, &games), ("games".to_string(), false, false, true));
        // The rest of the file is taken while the mode is held.
        let shorter = Config { duration_secs: 30, ..games.clone() };
        let taken = plan(false, true, false, false, &always, shorter);
        assert_eq!((taken.config.duration_secs, taken.config.record.as_str(), taken.kept), (30, "always", true));
    }

    #[test]
    fn leaving_always_loses_nothing_while_a_game_runs_or_nothing_records() {
        let (always, games) = (mode("always"), mode("games"));
        for restart in [false, true] {
            // A game runs, so the recording goes on.
            assert_eq!(planned(true, true, restart, &always, &games), ("games".to_string(), false, false, false));
            // Nothing records, so there is no buffer to lose.
            assert_eq!(planned(false, false, restart, &always, &games), ("games".to_string(), false, false, false));
            // The mode did not change.
            assert_eq!(planned(true, false, restart, &always, &always), ("always".to_string(), false, false, false));
            assert_eq!(planned(true, true, restart, &games, &games), ("games".to_string(), false, false, false));
        }
    }

    #[test]
    fn always_on_the_command_line_takes_any_mode_and_stops_nothing() {
        for restart in [false, true] {
            let taken = plan(true, true, false, restart, &mode("always"), mode("games"));
            assert_eq!((taken.config.record.as_str(), taken.held, taken.kept, taken.stops), ("games", false, false, false));
        }
    }

    #[test]
    fn a_retune_holds_the_mode_and_the_restart_settings_apart() {
        let old = mode("always");
        let file = Config { fps: 144, ..mode("games") };
        let taken = plan(false, true, false, false, &old, file.clone());
        assert_eq!((taken.config.fps, taken.config.record.as_str(), taken.held, taken.kept, taken.stops), (60, "always", true, true, false));
        // A game runs: only the frame rate is held.
        let taken = plan(false, true, true, false, &old, file.clone());
        assert_eq!((taken.config.fps, taken.config.record.as_str(), taken.held, taken.kept, taken.stops), (60, "games", true, false, false));
        // `reload` takes all of it.
        assert_eq!(plan(false, true, false, true, &old, file.clone()), Reload { config: file, held: false, kept: false, stops: true });
    }
}
