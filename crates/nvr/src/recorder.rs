//! One recording session: the threads that fill the replay buffer, and saving
//! the buffer to a clip.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

use crate::audio;
use crate::config::{Config, Theme, Track};
use crate::ffi;
use crate::mux;
use crate::ring::Ring;
use crate::video;
use crate::window::Source;

pub const AUDIO_SAMPLE_RATE: u32 = 48_000;

/// State shared by the capture threads.
pub struct Shared {
    pub ring: Mutex<Ring>,
    pub stop: AtomicBool,
    /// Time zero of every timestamp in the ring.
    pub start: Instant,
    /// The mode asks for the game's window only, not for the whole screen.
    pub one_window: AtomicBool,
    /// Where the input overlay goes and its colours, as in
    /// `Config::input_overlay`. `None` while it is off.
    pub input_overlay: Mutex<Option<([u8; 2], Theme)>>,
    /// Why the input overlay is missing although it is on.
    pub input_problem: Mutex<Option<String>>,
    /// What the video thread records at the moment.
    pub source: Mutex<Source>,
}

/// Owned codec parameters of one encoded stream.
pub struct CodecParams(*mut ffi::AVCodecParameters);

// SAFETY: the parameters are immutable after creation and only ever read.
unsafe impl Send for CodecParams {}
unsafe impl Sync for CodecParams {}

impl CodecParams {
    pub fn from_context(context: *const ffi::AVCodecContext) -> Result<Self, String> {
        // SAFETY: `context` is an opened codec context.
        unsafe {
            let params = Self(ffi::avcodec_parameters_alloc());
            if params.0.is_null() {
                return Err("out of memory".to_string());
            }
            ffi::check(ffi::avcodec_parameters_from_context(params.0, context), "cannot read stream parameters")?;
            Ok(params)
        }
    }

    pub fn as_ptr(&self) -> *const ffi::AVCodecParameters {
        self.0
    }
}

impl Drop for CodecParams {
    fn drop(&mut self) {
        // SAFETY: allocated by `avcodec_parameters_alloc` and freed once.
        unsafe { ffi::avcodec_parameters_free(&mut self.0) }
    }
}

/// The streams of a session, shared with clip writer threads.
struct Streams {
    video: video::VideoInfo,
    audio: Vec<(Track, CodecParams)>,
}

pub struct Recorder {
    shared: Arc<Shared>,
    streams: Arc<Streams>,
    threads: Vec<JoinHandle<()>>,
    output_dir: PathBuf,
    window_secs: u32,
}

impl Recorder {
    /// Starts recording. Returns once frames are flowing, or with the reason
    /// they are not. With `one_window` set the game's window is recorded,
    /// else the whole screen.
    pub fn start(config: &Config, one_window: bool) -> Result<Self, String> {
        let tracks = config.audio_tracks.clone();
        let shared = Arc::new(Shared {
            ring: Mutex::new(Ring::new(config.duration_secs, tracks.len())),
            stop: AtomicBool::new(false),
            start: Instant::now(),
            one_window: AtomicBool::new(one_window),
            input_overlay: Mutex::new(config.input_overlay()),
            input_problem: Mutex::new(None),
            source: Mutex::new(Source::Screen),
        });
        let mut threads = Vec::new();
        let streams = (|| {
            let video = {
                let (config, shared) = (config.clone(), shared.clone());
                spawn(&mut threads, shared, "recording", move |shared, ready| video::run(&config, shared, ready))?
            };
            let params = if tracks.is_empty() {
                Vec::new()
            } else {
                let (tracks, shared) = (tracks.clone(), shared.clone());
                spawn(&mut threads, shared, "audio capture", move |shared, ready| audio::run(&tracks, shared, ready)).map_err(|error| format!("cannot capture audio: {error}"))?
            };
            Ok(Streams { video, audio: tracks.iter().copied().zip(params).collect() })
        })();
        match streams {
            Ok(streams) => Ok(Self { shared, streams: Arc::new(streams), threads, output_dir: config.output_dir(), window_secs: config.duration_secs }),
            Err(error) => {
                shared.stop.store(true, Ordering::Relaxed);
                for thread in threads {
                    let _ = thread.join();
                }
                Err(error)
            }
        }
    }

    /// Applies the settings that do not need a new session: the buffer
    /// length, the output folder and the input overlay.
    pub fn retune(&mut self, config: &Config) {
        *self.shared.input_overlay.lock().unwrap() = config.input_overlay();
        self.shared.ring.lock().unwrap().set_window(config.duration_secs);
        self.window_secs = config.duration_secs;
        self.output_dir = config.output_dir();
    }

    /// Switches between the game's window and the whole screen. The encoder
    /// and the buffer are not touched.
    pub fn set_one_window(&self, one_window: bool) {
        self.shared.one_window.store(one_window, Ordering::Relaxed);
    }

    /// Why the input overlay is missing although it is on.
    pub fn input_problem(&self) -> Option<String> {
        self.shared.input_problem.lock().unwrap().clone()
    }

    /// What is recorded at the moment.
    pub fn source(&self) -> Source {
        self.shared.source.lock().unwrap().clone()
    }

    /// False once capture has failed and the session should be discarded.
    pub fn is_alive(&self) -> bool {
        !self.shared.stop.load(Ordering::Relaxed)
    }

    pub fn status(&self) -> String {
        let buffered = self.buffered_secs();
        let megabytes = self.shared.ring.lock().unwrap().bytes() / (1024 * 1024);
        format!("recording {}, buffered {buffered} of {} s, {megabytes} MiB", self.streams.video.description, self.window_secs)
    }

    /// Seconds of video that a clip saved now would hold: what is lost when
    /// the recording starts over.
    pub fn buffered_secs(&self) -> u32 {
        let held = self.shared.ring.lock().unwrap().buffered_secs();
        held.min(self.window_secs as f64).round() as u32
    }

    /// Writes the current buffer to a new clip in the folder of `game`, on a
    /// background thread, and passes the outcome to `done`. Missing folders
    /// are created.
    pub fn save(&self, game: &str, done: impl FnOnce(Result<PathBuf, String>) + Send + 'static) {
        let snapshot = self.shared.ring.lock().unwrap().snapshot();
        let streams = self.streams.clone();
        let dir = self.output_dir.join(folder_name(game));
        std::thread::spawn(move || {
            let result = std::fs::create_dir_all(&dir)
                .map_err(|e| format!("cannot create {}: {e}", dir.display()))
                .and_then(|()| {
                    let path = clip_path(&dir);
                    let audio: Vec<_> = streams.audio.iter().map(|(track, params)| mux::AudioTrack { title: track.title(), params }).collect();
                    mux::write(&snapshot, &streams.video.params, streams.video.fps, &audio, &path).map(|()| path)
                });
            done(result);
        });
    }

    pub fn stop(self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        for thread in self.threads {
            let _ = thread.join();
        }
    }
}

/// Starts a capture thread and waits until it reports that it works, or why
/// it does not. `run` takes the sender out to report that it works. A later
/// failure goes to the log, with `what` for the thing that stopped, and ends
/// the whole session.
fn spawn<T: Send + 'static>(
    threads: &mut Vec<JoinHandle<()>>,
    shared: Arc<Shared>,
    what: &'static str,
    run: impl FnOnce(&Arc<Shared>, &mut Option<Sender<Result<T, String>>>) -> Result<(), String> + Send + 'static,
) -> Result<T, String> {
    let (ready, started) = mpsc::channel();
    threads.push(std::thread::spawn(move || {
        let mut ready = Some(ready);
        if let Err(error) = run(&shared, &mut ready) {
            match ready {
                Some(ready) => {
                    let _ = ready.send(Err(error));
                }
                None => eprintln!("nvr: {what} stopped: {error}"),
            }
            shared.stop.store(true, Ordering::Relaxed);
        }
    }));
    started.recv().unwrap_or_else(|_| Err("a capture thread crashed".to_string()))
}

/// Longest folder name that `folder_name` returns, in characters.
const MAX_FOLDER_NAME: usize = 80;

/// Turns a game name into a folder name that works on Linux and on drives
/// formatted for Windows. The name can come from another process, so it must
/// never be able to point outside the clip folder.
pub fn folder_name(game: &str) -> String {
    let kept: String = game.chars().filter(|c| !c.is_control() && !r#"/\:*?"<>|"#.contains(*c)).collect();
    let words: Vec<&str> = kept.split_whitespace().collect();
    let name: String = words.join(" ").trim_matches('.').trim().chars().take(MAX_FOLDER_NAME).collect();
    let name = name.trim_end_matches([' ', '.']);
    if name.is_empty() { "Unknown".to_string() } else { name.to_string() }
}

/// `Replay_2026-01-31_18-04-59.mp4` in `dir`, by local time.
fn clip_path(dir: &Path) -> PathBuf {
    let mut text = [0u8; 64];
    // SAFETY: `tm` is filled by `localtime_r` before use, and `strftime`
    // writes at most `text.len()` bytes.
    let len = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        libc::strftime(text.as_mut_ptr().cast(), text.len(), c"Replay_%Y-%m-%d_%H-%M-%S".as_ptr(), &tm)
    };
    let stem = String::from_utf8_lossy(&text[..len]).into_owned();
    free_path(dir, &stem)
}

/// `stem.mp4` in `dir`, or with a number after `stem` when that is taken.
pub fn free_path(dir: &Path, stem: &str) -> PathBuf {
    let mut path = dir.join(format!("{stem}.mp4"));
    let mut copy = 2;
    while path.exists() {
        path = dir.join(format!("{stem}_{copy}.mp4"));
        copy += 1;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::folder_name;

    #[test]
    fn game_names_become_plain_folder_names() {
        assert_eq!(folder_name("Hollow Knight: Silksong"), "Hollow Knight Silksong");
        assert_eq!(folder_name("Age of Empires II: Definitive Edition"), "Age of Empires II Definitive Edition");
        assert_eq!(folder_name("  War   Thunder  "), "War Thunder");
        assert_eq!(folder_name("Desktop"), "Desktop");
    }

    #[test]
    fn folder_names_cannot_leave_the_clip_folder() {
        assert_eq!(folder_name("../../etc"), "etc");
        assert_eq!(folder_name(".."), "Unknown");
        assert_eq!(folder_name("a/b\\c"), "abc");
        assert_eq!(folder_name(""), "Unknown");
        assert_eq!(folder_name("\u{0}\n"), "Unknown");
        assert!(!folder_name(".hidden.").starts_with('.'));
    }

    #[test]
    fn long_names_are_cut() {
        assert_eq!(folder_name(&"x".repeat(500)).chars().count(), 80);
    }
}
