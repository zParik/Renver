//! One recording session: the threads that fill the replay buffer, and saving
//! the buffer to a clip.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::audio;
use crate::config::{Config, InputOverlay, Track};
use crate::mux::{self, CodecParams};
use crate::ring::{Packet, Ring};
use nvr_core::film::Film;
use nvr_core::files::free_path;
use nvr_core::inputs::track;
use nvr_core::log;
use nvr_core::overlay::panel::Status;
use nvr_core::png::{self, Picture};
use crate::video;
use crate::window::{Aim, Source};

/// Where the video thread puts a picture that somebody asked for, or why there
/// is none.
pub type Wanted = Sender<Result<Arc<Picture>, String>>;

/// Held while a file is written, for clips and for screenshots. Two of the same
/// second would take the same name.
static SAVING: Mutex<()> = Mutex::new(());
static DRAWING: Mutex<()> = Mutex::new(());

/// How long a screenshot may wait for its picture. It comes with the next
/// frame, unless the game shows none.
const PICTURE_WITHIN: Duration = Duration::from_secs(3);

/// State shared by the capture threads.
pub struct Shared {
    pub ring: Mutex<Ring>,
    pub stop: AtomicBool,
    /// Time zero of every timestamp in the ring.
    pub start: Instant,
    /// One window or the whole screen, and which window.
    pub aim: Mutex<Aim>,
    /// Where the input overlay goes and its colours, as in
    /// `Config::input_overlay`. `None` while it is off.
    pub input_overlay: Mutex<Option<InputOverlay>>,
    /// Why the input overlay is missing although it is on.
    pub input_problem: Mutex<Option<String>>,
    /// What the video thread records at the moment.
    pub source: Mutex<Source>,
    /// Screenshots that wait for the next frame.
    pub wanted: Mutex<Vec<Wanted>>,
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
    /// The recording to a file, and those that are being completed.
    film: Option<Film>,
    ending: Vec<Film>,
}

impl Recorder {
    /// Starts recording. Returns once frames are flowing, or with the reason
    /// they are not. `aim` says what is recorded.
    pub fn start(config: &Config, aim: Aim) -> Result<Self, String> {
        let tracks = config.audio_tracks.clone();
        let shared = Arc::new(Shared {
            ring: Mutex::new(Ring::new(config.duration_secs, tracks.len())),
            stop: AtomicBool::new(false),
            start: Instant::now(),
            aim: Mutex::new(aim),
            input_overlay: Mutex::new(config.input_overlay()),
            input_problem: Mutex::new(None),
            source: Mutex::new(Source::Screen),
            wanted: Mutex::default(),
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
            Ok(streams) => Ok(Self { shared, streams: Arc::new(streams), threads, output_dir: config.output_dir(), window_secs: config.duration_secs, film: None, ending: Vec::new() }),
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

    /// Switches between one window and the whole screen, or to another
    /// window. The encoder and the buffer are not touched.
    pub fn set_aim(&self, aim: Aim) {
        *self.shared.aim.lock().unwrap() = aim;
    }

    /// Why the input overlay is missing although it is on.
    pub fn input_problem(&self) -> Option<String> {
        self.shared.input_problem.lock().unwrap().clone()
    }

    /// The connector of the monitor whose size the frame has.
    pub fn output(&self) -> &str {
        &self.streams.video.output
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
        let video::VideoInfo { output, size: (width, height), fps, codec, .. } = &self.streams.video;
        let (buffered, megabytes) = (self.buffered_secs(), self.megabytes());
        format!("recording {output} {width}x{height} at {fps} fps, {codec}, buffered {buffered} of {} s, {megabytes} MiB", self.window_secs)
    }

    /// The same as a code, without the seconds in the buffer.
    pub fn state(&self) -> Status {
        let video = &self.streams.video;
        Status::Recording { output: Some(video.output.clone()), size: video.size, fps: video.fps, codec: Some(video.codec.clone()), of: self.window_secs, mib: Some(self.megabytes()) }
    }

    /// The memory that the buffer takes.
    fn megabytes(&self) -> u32 {
        (self.shared.ring.lock().unwrap().bytes() / (1024 * 1024)) as u32
    }

    /// Seconds of video that a clip saved now would hold: what is lost when
    /// the recording starts over.
    pub fn buffered_secs(&self) -> u32 {
        let held = self.shared.ring.lock().unwrap().buffered_secs();
        held.min(self.window_secs as f64).round() as u32
    }

    /// Writes the current buffer, or its last `secs` seconds, to a new clip in
    /// the folder of `game`, on a background thread, and passes the outcome to
    /// `done`. Missing folders are created. With `clear`, the buffer lets go of
    /// what the clip holds once that is written.
    pub fn save(&self, game: &str, secs: Option<u32>, clear: bool, done: impl FnOnce(Result<PathBuf, String>) + Send + 'static) {
        let mut snapshot = {
            let ring = self.shared.ring.lock().unwrap();
            secs.map_or_else(|| ring.snapshot(), |secs| ring.snapshot_last(secs))
        };
        let (shared, streams) = (self.shared.clone(), self.streams.clone());
        let dir = self.output_dir.join(folder_name(game));
        let (layout, colors) = InputOverlay::look(self.shared.input_overlay.lock().unwrap().as_ref());
        std::thread::spawn(move || {
            let writing = SAVING.lock().unwrap_or_else(PoisonError::into_inner);
            if clear {
                shared.ring.lock().unwrap().catch_up(&mut snapshot);
            }
            let result = std::fs::create_dir_all(&dir)
                .map_err(|e| format!("cannot create {}: {e}", dir.display()))
                .and_then(|()| {
                    let path = file_path(&dir, c"Replay_%Y-%m-%d_%H-%M-%S", "mp4");
                    let audio: Vec<_> = streams.audio.iter().map(|(track, params)| mux::AudioTrack { title: track.title(), params }).collect();
                    mux::write(&snapshot, &streams.video.params, streams.video.fps, &audio, &path)?;
                    // The clip is worth more than this file.
                    if let Err(error) = track::save(&snapshot, streams.video.fps, streams.video.size.1, &layout, colors, &path) {
                        log!("the clip has no file with the keys: {error}");
                    }
                    Ok(path)
                });
            if let (true, Ok(_), Some(last)) = (clear, &result, snapshot.video.last()) {
                shared.ring.lock().unwrap().forget(last.time_us);
            }
            drop(writing);
            done(result);
            // A clip that takes longer than its session holds the last of the
            // buffer.
            let ended = shared.stop.load(Ordering::Relaxed);
            drop((snapshot, shared));
            if ended {
                give_back_memory();
            }
        });
    }

    /// Writes the picture that is recorded next to a new file in the folder of
    /// `game`, on a background thread, and passes the outcome to `done`.
    pub fn screenshot(&self, game: &str, done: impl FnOnce(Result<PathBuf, String>) + Send + 'static) {
        let (sender, picture) = mpsc::channel();
        self.shared.wanted.lock().unwrap().push(sender);
        let dir = self.output_dir.join(folder_name(game));
        std::thread::spawn(move || {
            let picture = picture.recv_timeout(PICTURE_WITHIN).unwrap_or_else(|_| Err("the recording has no picture".to_string()));
            done(picture.and_then(|picture| {
                let _writing = DRAWING.lock().unwrap_or_else(PoisonError::into_inner);
                std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
                let path = file_path(&dir, c"Screenshot_%Y-%m-%d_%H-%M-%S", "png");
                png::write(&picture, &path)?;
                Ok(path)
            }));
        });
    }

    /// Starts to write everything from now on to a new file in the folder of
    /// `game`, until `end_film` or `stop`. Returns the file. `done` gets the
    /// outcome once it is complete.
    pub fn film(&mut self, game: &str, done: impl FnOnce(Result<PathBuf, String>) + Send + 'static) -> Result<PathBuf, String> {
        self.end_film();
        let dir = self.output_dir.join(folder_name(game));
        std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let path = file_path(&dir, c"Recording_%Y-%m-%d_%H-%M-%S", "mp4");
        let fps = self.streams.video.fps;
        let streams = self.streams.clone();
        let open = move |first: &Packet, path: &Path| {
            let audio: Vec<_> = streams.audio.iter().map(|(track, params)| mux::AudioTrack { title: track.title(), params }).collect();
            mux::Writer::open(first, &streams.video.params, fps, &audio, path, true)
        };
        self.film = Some(Film::start(&mut self.shared.ring.lock().unwrap(), path.clone(), open, done)?);
        Ok(path)
    }

    /// Seconds in the file that is being recorded, if there is one.
    pub fn filmed(&self) -> Option<u32> {
        self.film.as_ref().filter(|film| film.runs()).map(Film::secs)
    }

    /// Ends the recording to a file, which is completed in the background.
    pub fn end_film(&mut self) {
        self.ending.retain(Film::runs);
        if let Some(film) = self.film.take() {
            self.shared.ring.lock().unwrap().untap();
            self.ending.push(film);
        }
    }

    /// Ends the session, and waits for a recording to a file to be complete.
    pub fn stop(mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        for thread in std::mem::take(&mut self.threads) {
            let _ = thread.join();
        }
        self.end_film();
        for film in std::mem::take(&mut self.ending) {
            film.wait();
        }
        drop(self);
        give_back_memory();
    }
}

/// Gives the memory of a buffer that nothing holds any more back to the
/// system. The C library keeps most of it otherwise, for as long as something
/// small that was made between the packets is in use: a minute after a session
/// with 717 MB in the buffer the daemon still had 747 MB, and 25 MB with this.
fn give_back_memory() {
    // SAFETY: the call has no conditions.
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::malloc_trim(0);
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
                None => log!("{what} stopped: {error}"),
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

/// A new file in `dir` that `name` gives the local time, like
/// `Replay_2026-01-31_18-04-59.mp4` for the `kind` `mp4`.
fn file_path(dir: &Path, name: &std::ffi::CStr, kind: &str) -> PathBuf {
    let mut text = [0u8; 64];
    // SAFETY: `tm` is filled by `localtime_r` before use, and `strftime`
    // writes at most `text.len()` bytes.
    let len = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        libc::strftime(text.as_mut_ptr().cast(), text.len(), name.as_ptr(), &tm)
    };
    let stem = String::from_utf8_lossy(&text[..len]).into_owned();
    free_path(dir, &stem, kind)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use super::{Recorder, Shared, Status, Streams, folder_name, give_back_memory};
    use crate::mux::CodecParams;
    use crate::ring::{Packet, Ring};
    use crate::video::VideoInfo;
    use crate::window::{Aim, Source};

    #[test]
    fn the_state_holds_the_values_of_the_status_line() {
        let mut ring = Ring::new(300, 0);
        for secs in [0, 42] {
            ring.push_video(Packet { time_us: secs * 1_000_000, pts: secs * 60, duration: 1, key: true, data: Arc::from(vec![0; 3 << 19]) });
        }
        let size = (2560, 1440);
        let video = VideoInfo { params: CodecParams::of("hevc", size, 0, &[]).unwrap(), fps: 60, codec: "hevc".to_string(), output: "test pattern".to_string(), size };
        let recorder = Recorder {
            shared: Arc::new(Shared {
                ring: Mutex::new(ring),
                stop: AtomicBool::new(false),
                start: Instant::now(),
                aim: Mutex::new(Aim { one_window: false, picked: None, notifications: false }),
                input_overlay: Mutex::new(None),
                input_problem: Mutex::new(None),
                source: Mutex::new(Source::Screen),
                wanted: Mutex::default(),
            }),
            streams: Arc::new(Streams { video, audio: Vec::new() }),
            threads: Vec::new(),
            output_dir: Default::default(),
            window_secs: 300,
            film: None,
            ending: Vec::new(),
        };
        assert_eq!(recorder.status(), "recording test pattern 2560x1440 at 60 fps, hevc, buffered 42 of 300 s, 3 MiB");
        let said = |text: &str| Some(text.to_string());
        assert_eq!(recorder.state(), Status::Recording { output: said("test pattern"), size, fps: 60, codec: said("hevc"), of: 300, mib: Some(3) });
    }

    /// Says what memory a buffer leaves behind, with `cargo test -- --ignored`.
    #[test]
    #[ignore = "measures"]
    fn the_memory_of_a_buffer_is_measured() {
        let megabytes = || {
            let status = std::fs::read_to_string("/proc/self/status").unwrap();
            status.lines().find_map(|line| line.strip_prefix("RssAnon:")?.trim().strip_suffix(" kB")?.trim().parse::<u64>().ok()).unwrap() / 1024
        };
        let before = megabytes();
        // Packets of 2 to 82 KB, 500 MB of them, made on a thread as the video
        // thread makes them, of which the oldest go as new ones come. Between
        // them comes something small that stays, as a graphics driver leaves it.
        let (packets, staying) = std::thread::spawn(|| {
            let (mut packets, mut staying) = (std::collections::VecDeque::new(), Vec::new());
            for number in 0..30_000usize {
                packets.push_back(std::sync::Arc::<[u8]>::from(vec![1u8; 2000 + number * 7919 % 80_000]));
                if packets.len() > 12_000 {
                    packets.pop_front();
                }
                if number % 500 == 0 {
                    staying.push(Box::new([1u8; 64]));
                }
            }
            (packets, staying)
        }).join().unwrap();
        let full = megabytes();
        drop(packets);
        let kept = megabytes();
        give_back_memory();
        eprintln!("{before} MB before, {full} MB with the buffer, {kept} MB after it, {} MB once given back", megabytes());
        drop(staying);
    }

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
