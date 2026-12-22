//! nvr: an always-on replay buffer for games, in the style of NVIDIA
//! ShadowPlay Instant Replay.
//!
//! `nvr daemon` records while a game runs. `nvr save` writes the last minutes
//! to a clip. `nvr status` shows what the daemon is doing. `nvr overlay`
//! opens the settings panel on top of the game. `nvr reload` applies an
//! edited config file to the running daemon.

mod audio;
mod config;
mod cuda;
mod detect;
mod ffi;
mod gl;
mod hotkeys;
mod ipc;
mod keys;
mod kms;
mod mux;
mod overlay;
mod recorder;
mod ring;
mod video;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::ExitCode;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use config::Config;
use hotkeys::{Action, Hotkeys};
use recorder::Recorder;

const USAGE: &str = "usage: nvr daemon [--always] | nvr save | nvr status | nvr overlay | nvr reload | nvr --version

  daemon     record while a game is running
  --always   record all the time, not only during games
  save       write the replay buffer to a clip
  status     show what the daemon is doing
  overlay    open the settings panel, or close it when it is open
  reload     apply the config file to the running daemon";

/// Folder for clips saved while no game runs (`nvr daemon --always`).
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

/// What the daemon knows between two events.
struct Daemon {
    config: Config,
    /// Record all the time, not only during games.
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
}

impl Daemon {
    /// Starts recording when there is something to record and nothing does yet.
    fn start_if_due(&mut self) {
        if !(self.always || self.game.is_some()) || self.recorder.is_some() || Instant::now() < self.retry_at {
            return;
        }
        match Recorder::start(&self.config) {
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
        if self.always || self.game.is_some() {
            self.start_if_due();
        } else {
            self.failure = None;
            if let Some(recorder) = self.recorder.take() {
                recorder.stop();
                eprintln!("nvr: game closed, recording stopped");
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

    /// Reads the config file again and applies what changed. With `restart`
    /// set, recording starts over when `Config::needs_restart` says so.
    /// Without it a running recording is never stopped: the settings that
    /// would stop it keep their running values until the next `reload`.
    fn reload(&mut self, restart: bool) -> Result<String, String> {
        let file = Config::load()?;
        let held = !restart && self.recorder.is_some() && self.config.needs_restart(&file);
        let new = if held { file.with_recording_of(&self.config) } else { file };
        let restart = self.config.needs_restart(&new);
        self.config = new;
        self.hotkeys.apply(self.config.save_key(), self.config.overlay_key());
        let restarted = restart && self.recorder.is_some();
        if restarted {
            self.recorder.take().unwrap().stop();
        }
        if let Some(recorder) = &mut self.recorder {
            recorder.retune(&self.config);
        }
        // New settings are a reason to try now, also after a failure.
        self.retry_at = Instant::now();
        self.start_if_due();
        match (restarted, &self.failure) {
            (true, None) => Ok("settings applied, recording restarted with an empty buffer".to_string()),
            (true, Some(error)) => Err(format!("settings applied, but recording did not start again: {error}")),
            (false, _) if held => Ok("settings applied, except those that restart recording".to_string()),
            (false, _) => Ok("settings applied".to_string()),
        }
    }

    fn command(&mut self, command: &str, mut stream: UnixStream) {
        let reply = match command {
            "status" => {
                let hotkeys: Vec<String> = Action::ALL.into_iter().map(|action| self.hotkeys.line(action)).collect();
                format!("{}\n{}", self.status(), hotkeys.join("\n"))
            }
            // The same as `status`, in a form for the settings panel, with
            // the settings a recording runs with and what its buffer holds.
            "info" => {
                let state = if self.recorder.is_some() { "recording" } else { "idle" };
                let game = self.game.as_deref().unwrap_or_default();
                let mut info = format!("state={state}\ngame={game}\nstatus={}\nsave={}\noverlay={}", self.status(), self.hotkeys.line(Action::Save), self.hotkeys.line(Action::Overlay));
                let tracks: Vec<&str> = self.config.audio_tracks.iter().map(|track| track.key()).collect();
                info += &format!("\nfps={}\nbitrate_mbps={}\ncodec={}\naudio_tracks={}", self.config.fps, self.config.bitrate_mbps, self.config.codec, tracks.join(","));
                if let Some(recorder) = &self.recorder {
                    info += &format!("\nbuffered={}", recorder.buffered_secs());
                }
                info
            }
            // `reload` may start the recording over. `retune` never does,
            // which is what the panel asks for until the user confirms.
            "reload" | "retune" => match self.reload(command == "reload") {
                Ok(done) => done,
                Err(error) => format!("error: {error}"),
            },
            "save" => match &self.recorder {
                Some(recorder) => {
                    recorder.save(self.game.as_deref().unwrap_or(DESKTOP_FOLDER), move |result| match result {
                        Ok(path) => {
                            let _ = writeln!(stream, "saved {}", path.display());
                            notify(format!("Replay saved: {}", path.display()));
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

    let mut daemon = Daemon { config, always, recorder: None, failure: None, game: None, last_game: Instant::now(), retry_at: Instant::now(), hotkeys };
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
    daemon.hotkeys.clear();
    let _ = std::fs::remove_file(&path);
    if let Some(recorder) = daemon.recorder.take() {
        recorder.stop();
    }
    Ok(())
}

/// Sends one command to the daemon and prints its reply.
fn client(command: &str) -> Result<(), String> {
    println!("{}", ipc::request(command)?);
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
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
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("nvr: {error}");
            ExitCode::FAILURE
        }
    }
}
