//! nvr: an always-on replay buffer for games, in the style of NVIDIA
//! ShadowPlay Instant Replay.
//!
//! `nvr daemon` records while a game runs. `nvr save` writes the last minutes
//! to a clip. `nvr status` shows what the daemon is doing.

mod audio;
mod config;
mod cuda;
mod detect;
mod ffi;
mod gl;
mod kms;
mod mux;
mod recorder;
mod ring;
mod video;

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use config::Config;
use recorder::Recorder;

const USAGE: &str = "usage: nvr daemon [--always] | nvr save | nvr status | nvr --version

  daemon     record while a game is running
  --always   record all the time, not only during games
  save       write the replay buffer to a clip
  status     show what the daemon is doing";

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
}

fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    dir.join("nvr.sock")
}

/// Shows a desktop notification. Runs on its own thread, because the
/// notification service can take long to answer.
fn notify(text: String) {
    std::thread::spawn(move || {
        let _ = std::process::Command::new("notify-send").args(["--app-name=nvr", "nvr", &text]).status();
    });
}

/// Why the daemon is not recording: the last failure, else no game.
fn idle_reason(failure: &Option<String>) -> String {
    match failure {
        Some(error) => format!("cannot record: {error}"),
        None => "not recording, no game is running".to_string(),
    }
}

fn daemon(always: bool) -> Result<(), String> {
    let config = Config::load()?;
    let path = socket_path();
    if UnixStream::connect(&path).is_ok() {
        return Err("the daemon is already running".to_string());
    }
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).map_err(|e| format!("cannot create {}: {e}", path.display()))?;

    let (events, inbox) = mpsc::channel();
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
    std::thread::spawn(move || loop {
        let _ = events.send(Event::Scan(detect::running_game()));
        std::thread::sleep(SCAN_INTERVAL);
    });

    let mut recorder: Option<Recorder> = None;
    // Why the last attempt to record failed, while that game still runs.
    let mut failure: Option<String> = None;
    // The game that clips are filed under. It outlives the game by
    // `STOP_DELAY`, like the recording does.
    let mut game: Option<String> = None;
    let mut last_game = Instant::now();
    let mut retry_at = Instant::now();
    for event in inbox {
        match event {
            Event::Scan(running) => {
                if recorder.as_ref().is_some_and(|r| !r.is_alive()) {
                    recorder.take().unwrap().stop();
                    retry_at = Instant::now() + RETRY_DELAY;
                }
                if running.is_some() {
                    game = running;
                    last_game = Instant::now();
                } else if last_game.elapsed() >= STOP_DELAY {
                    game = None;
                }
                if always || game.is_some() {
                    if recorder.is_none() && Instant::now() >= retry_at {
                        match Recorder::start(&config) {
                            Ok(started) => {
                                eprintln!("nvr: {}", started.status());
                                recorder = Some(started);
                                failure = None;
                            }
                            Err(error) => {
                                eprintln!("nvr: cannot record: {error}");
                                // Tell the user once, not on every retry.
                                if failure.as_ref() != Some(&error) {
                                    notify(format!("Cannot record: {error}"));
                                }
                                failure = Some(error);
                                retry_at = Instant::now() + RETRY_DELAY;
                            }
                        }
                    }
                } else {
                    failure = None;
                    if let Some(recorder) = recorder.take() {
                        recorder.stop();
                        eprintln!("nvr: game closed, recording stopped");
                    }
                }
            }
            Event::Command(command, mut stream) => match (command.as_str(), &recorder) {
                ("status", Some(recorder)) => {
                    let _ = writeln!(stream, "{}", recorder.status());
                }
                ("status", None) => {
                    let _ = writeln!(stream, "{}", idle_reason(&failure));
                }
                ("save", Some(recorder)) => recorder.save(game.as_deref().unwrap_or(DESKTOP_FOLDER), move |result| match result {
                    Ok(path) => {
                        let _ = writeln!(stream, "saved {}", path.display());
                        notify(format!("Replay saved: {}", path.display()));
                    }
                    Err(error) => {
                        let _ = writeln!(stream, "error: {error}");
                        notify(format!("Replay not saved: {error}"));
                    }
                }),
                ("save", None) => {
                    let _ = writeln!(stream, "error: {}", idle_reason(&failure));
                }
                _ => {
                    let _ = writeln!(stream, "error: unknown command");
                }
            },
        }
    }
    Ok(())
}

/// Sends one command to the daemon and prints its reply.
fn client(command: &str) -> Result<(), String> {
    let mut stream = UnixStream::connect(socket_path()).map_err(|_| "the daemon is not running. Start it with: nvr daemon".to_string())?;
    writeln!(stream, "{command}").map_err(|e| e.to_string())?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).map_err(|e| e.to_string())?;
    let reply = reply.trim();
    match reply.strip_prefix("error: ") {
        Some(error) => Err(error.to_string()),
        None => {
            println!("{reply}");
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["daemon"] => daemon(false),
        ["daemon", "--always"] => daemon(true),
        ["save"] => client("save"),
        ["status"] => client("status"),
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
