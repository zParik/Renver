//! nvr: an always-on replay buffer for games, in the style of NVIDIA
//! ShadowPlay Instant Replay.
//!
//! `nvr daemon` records while a game runs, or all the time when the config
//! or `--always` says so. `nvr save` writes the last minutes to a clip.
//! `nvr status` shows what the daemon is doing. `nvr overlay` opens the
//! settings panel on top of the game. `nvr reload` applies an edited config
//! file to the running daemon. `nvr compress` makes small copies of videos.

mod audio;
mod compress;
mod config;
mod cuda;
mod detect;
mod ffi;
mod gbm;
mod gl;
mod hotkeys;
mod inputs;
mod ipc;
mod keys;
mod kms;
mod mux;
mod overlay;
mod recorder;
mod ring;
mod toplevel;
mod video;
mod window;

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use compress::Compressor;
use config::{COMPRESS_SIZES, Config, Encoder, Track};
use hotkeys::{Action, Hotkeys};
use recorder::Recorder;
use window::Source;

const USAGE: &str = "usage: nvr daemon [--always] | nvr save | nvr status | nvr overlay | nvr reload | nvr compress [--size MB] FILE... | nvr --version

  daemon     record while a game is running, or all the time with
             record = \"always\" in the config
  --always   record all the time for this run, whatever the config says
  save       write the replay buffer to a clip
  status     show what the daemon is doing
  overlay    open the settings panel, or close it when it is open
  reload     apply the config file to the running daemon
  compress   make a copy of each video that fits into 10, 50 or 500 MB, by
             default compress_size_mb of the config. Needs no daemon";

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

/// Write end of the pipe that `on_signal` wakes the daemon through.
static QUIT_PIPE: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_signal(_signal: libc::c_int) {
    // Only `write` here: a signal handler may call very little else.
    unsafe { libc::write(QUIT_PIPE.load(Ordering::Relaxed), [0u8].as_ptr().cast(), 1) };
}

/// Sends `Event::Quit` when the daemon gets SIGTERM, SIGINT or SIGHUP, so
/// that it can take its hotkeys back out of the compositor before it exits.
fn quit_on_signals(events: Sender<Event>) -> Result<(), String> {
    let mut pipe = [0; 2];
    if unsafe { libc::pipe2(pipe.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(format!("cannot create a pipe: {}", std::io::Error::last_os_error()));
    }
    QUIT_PIPE.store(pipe[1], Ordering::Relaxed);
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
        let mut byte = 0u8;
        while unsafe { libc::read(pipe[0], (&mut byte as *mut u8).cast(), 1) } != 1 {}
        let _ = events.send(Event::Quit);
    });
    Ok(())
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
    /// Why the last attempt to record failed, while that game still runs.
    failure: Option<String>,
    /// The game that clips are filed under. It outlives the game by
    /// `STOP_DELAY`, like the recording does.
    game: Option<String>,
    last_game: Instant,
    retry_at: Instant,
    hotkeys: Hotkeys,
    /// The last source the user was told about: the whole screen, recorded
    /// in place of the game's window.
    told: Option<Source>,
    /// Makes the small copies of saved clips.
    compressor: Compressor,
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
    /// or by the config, else while a game runs.
    fn wanted(&self) -> bool {
        self.always || self.config.always() || self.game.is_some()
    }

    /// True when a recording holds the game's window only: whenever it is
    /// the game that decides when to record.
    fn one_window(&self) -> bool {
        !self.always && !self.config.always()
    }

    /// Passes the mode on to a running recording, and tells the
    /// user when the whole screen is recorded in place of the game's window.
    /// The recording is never started over for this.
    fn steer(&mut self) {
        let Some(recorder) = &self.recorder else { return };
        recorder.set_one_window(self.one_window());
        let source = recorder.source();
        let (told, now) = announce(self.told.take(), &source);
        self.told = told;
        if now {
            notify(format!("Recording {}", source.words()));
        }
    }

    /// Starts recording when there is something to record and nothing does yet.
    fn start_if_due(&mut self) {
        if !self.wanted() || self.recorder.is_some() || Instant::now() < self.retry_at {
            return;
        }
        match Recorder::start(&self.config, self.one_window()) {
            Ok(started) => {
                eprintln!("nvr: {}", started.status());
                self.recorder = Some(started);
                self.failure = None;
            }
            Err(error) => {
                eprintln!("nvr: cannot record: {error}");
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
                eprintln!("nvr: {why}, recording stopped");
            }
        }
    }

    /// One line on what the daemon is doing.
    fn status(&self) -> String {
        match &self.recorder {
            Some(recorder) => recorder.status(),
            None => idle_reason(&self.failure),
        }
    }

    /// What a running recording holds: the game's window or the whole
    /// screen.
    fn source(&self) -> Option<Source> {
        self.recorder.as_ref().map(Recorder::source)
    }

    /// Reads the config file again and applies what changed. With `restart`
    /// set, recording starts over when `Config::needs_restart` says so, and
    /// stops when the new `record` leaves nothing to record. Without it a
    /// running recording is never stopped: the settings that would stop it
    /// keep their running values until the next `reload`.
    fn reload(&mut self, restart: bool) -> Result<String, String> {
        let Reload { config, held, kept, stops } = plan(self.always, self.recorder.is_some(), self.game.is_some(), restart, &self.config, Config::load()?);
        let restart = self.config.needs_restart(&config);
        self.config = config;
        self.hotkeys.apply(self.config.save_key(), self.config.overlay_key());
        let restarted = restart && !stops && self.recorder.is_some();
        if restarted {
            self.recorder.take().unwrap().stop();
        }
        if let Some(recorder) = &mut self.recorder {
            recorder.retune(&self.config);
        }
        // New settings are a reason to try now, also after a failure.
        self.retry_at = Instant::now();
        self.follow("record is games and no game is running");
        self.steer();
        match (restarted, &self.failure) {
            _ if stops => Ok("settings applied, recording stopped until a game starts".to_string()),
            (true, None) => Ok("settings applied, recording restarted with an empty buffer".to_string()),
            (true, Some(error)) => Err(format!("settings applied, but recording did not start again: {error}")),
            (false, _) if held && kept => Ok("settings applied, except those that restart or stop recording".to_string()),
            (false, _) if held => Ok("settings applied, except those that restart recording".to_string()),
            (false, _) if kept => Ok("settings applied, except those that stop recording".to_string()),
            (false, _) => Ok("settings applied".to_string()),
        }
    }

    fn command(&mut self, command: &str, mut stream: UnixStream) {
        let reply = match command {
            "status" => {
                let source = self.source().map(|source| format!("\nsource: {}", source.words())).unwrap_or_default();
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
                // Says that this daemon knows the settings for small copies.
                info += &format!("\ncompress=known\ncopies={}", self.compressor.count());
                if let Some(recorder) = &self.recorder {
                    info += &format!("\nbuffered={}", recorder.buffered_secs());
                    if let Some(problem) = recorder.input_problem() {
                        info += &format!("\ninput_problem={problem}");
                    }
                }
                // `source` names what is recorded, `source_detail` says it
                // in words, with the reason when it is not what was asked.
                if let Some(source) = self.source() {
                    info += &format!("\nsource={}\nsource_detail={}", source.key(), source.words());
                }
                info
            }
            // `reload` may start the recording over or stop it. `retune`
            // never does, which is what the panel asks for until the user
            // confirms.
            "reload" | "retune" => match self.reload(command == "reload") {
                Ok(done) => done,
                Err(error) => format!("error: {error}"),
            },
            "cancel-copies" => match self.compressor.drop_all() {
                0 => "no small copies were left to cancel".to_string(),
                1 => "cancelled 1 small copy, the clip is kept".to_string(),
                count => format!("cancelled {count} small copies, the clips are kept"),
            },
            "save" => match &self.recorder {
                Some(recorder) => {
                    let (queue, small) = (self.compressor.queue(), compress::Settings::of(&self.config));
                    recorder.save(self.game.as_deref().unwrap_or(DESKTOP_FOLDER), move |result| match result {
                        Ok(path) => {
                            let _ = writeln!(stream, "saved {}", path.display());
                            notify(format!("Replay saved: {}", path.display()));
                            if let Some(small) = small {
                                queue.add(path, small);
                            }
                        }
                        Err(error) => {
                            let _ = writeln!(stream, "error: {error}");
                            notify(format!("Replay not saved: {error}"));
                        }
                    });
                    return;
                }
                None => format!("error: {}", idle_reason(&self.failure)),
            },
            _ => "error: unknown command".to_string(),
        };
        let _ = writeln!(stream, "{reply}");
    }
}

fn daemon(always: bool) -> Result<(), String> {
    let config = Config::load()?;
    let path = ipc::socket_path();
    if UnixStream::connect(&path).is_ok() {
        return Err("the daemon is already running".to_string());
    }
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).map_err(|e| format!("cannot create {}: {e}", path.display()))?;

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
    std::thread::spawn(move || loop {
        let _ = events.send(Event::Scan(detect::running_game()));
        std::thread::sleep(SCAN_INTERVAL);
    });

    let compressor = Compressor::start(compress::list_path(), config.output_dir(), |text| {
        eprintln!("nvr: {text}");
        notify(text);
    });
    let mut daemon = Daemon { config, always, recorder: None, failure: None, game: None, last_game: Instant::now(), retry_at: Instant::now(), hotkeys, told: None, compressor };
    daemon.hotkeys.apply(daemon.config.save_key(), daemon.config.overlay_key());
    for action in Action::ALL {
        eprintln!("nvr: {}", daemon.hotkeys.line(action));
    }
    for event in inbox {
        match event {
            Event::Scan(running) => daemon.scan(running),
            Event::Command(command, stream) => daemon.command(&command, stream),
            Event::HotkeysDropped => daemon.hotkeys.refresh(),
            Event::Quit => break,
        }
    }
    // First, so that an encoder which got the same signal is no failure.
    daemon.compressor.cancel();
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
    compress::compress_files(&files, size, encoder, &stop, |text| {
        println!("{text}");
        notify_and_wait(text);
    })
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
    // Quitting removes the unfinished copy.
    let stop = Arc::new(AtomicBool::new(false));
    let (events, inbox) = mpsc::channel();
    quit_on_signals(events)?;
    let stopped = stop.clone();
    std::thread::spawn(move || {
        if inbox.recv().is_ok() {
            stopped.store(true, Ordering::Relaxed);
        }
    });
    Ok((files.iter().map(PathBuf::from).collect(), size, config.compress_encoder, stop))
}

fn main() -> ExitCode {
    // File names need not be valid text.
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|command| command == "compress") {
        return finish(compress_command(&args[1..]));
    }
    let args: Vec<String> = args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["daemon"] => daemon(false),
        ["daemon", "--always"] => daemon(true),
        ["save"] => client("save"),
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
            eprintln!("nvr: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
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
