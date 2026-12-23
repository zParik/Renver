//! One recording session: the threads that fill the replay buffer, and saving
//! the buffer to a clip.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Instant;

use crate::config::Config;
use crate::ring::Ring;
use crate::video::VideoInfo;
use crate::{ffi, log, mux, video};

pub const AUDIO_SAMPLE_RATE: u32 = 48_000;

/// Longest folder name made from a game name, in characters.
const MAX_FOLDER_NAME: usize = 80;

/// Names Windows keeps for devices. Windows 10 looks only at the part before the
/// first dot, in any case and without the spaces that end it.
const RESERVED_NAMES: [&str; 28] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4",
    "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    "COM¹", "COM²", "COM³", "LPT¹", "LPT²", "LPT³",
];

/// State shared by the capture threads.
pub struct Shared {
    pub ring: Mutex<Ring>,
    pub stop: AtomicBool,
    /// Time zero of every timestamp in the ring.
    pub start: Instant,
    /// The game's processes, whose windows are recorded.
    pub target: Mutex<Vec<u32>>,
    /// The window that is captured at the moment, 0 for none.
    pub window: AtomicIsize,
    /// A window has delivered a picture. Until then all frames are black.
    pub has_picture: AtomicBool,
    /// The game has the focus, but its picture stands still.
    pub frozen: AtomicBool,
    /// The recording ended for a reason that a new one does not have.
    pub restart_now: AtomicBool,
}

impl Shared {
    fn new(window_secs: u32, game: &[u32]) -> Self {
        Self {
            ring: Mutex::new(Ring::new(window_secs, 0)),
            stop: AtomicBool::new(false),
            start: Instant::now(),
            target: Mutex::new(game.to_vec()),
            window: AtomicIsize::new(0),
            has_picture: AtomicBool::new(false),
            frozen: AtomicBool::new(false),
            restart_now: AtomicBool::new(false),
        }
    }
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

pub struct Recorder {
    pub(crate) shared: Arc<Shared>,
    /// Shared with the threads that write clips.
    video: Arc<VideoInfo>,
    threads: Vec<JoinHandle<()>>,
    output_dir: PathBuf,
    window_secs: u32,
}

impl Recorder {
    /// Starts recording the windows of the processes in `game`. Returns once
    /// the encoder runs, or with the reason it does not. `tell` gets what the
    /// player should know while it runs.
    pub fn start(config: &Config, game: &[u32], tell: Arc<dyn Fn(&str) + Send + Sync>) -> Result<Self, String> {
        let shared = Arc::new(Shared::new(config.duration_secs, game));
        let mut threads = Vec::new();
        let video = {
            let (config, shared) = (config.clone(), shared.clone());
            spawn(&mut threads, move |ready| video::run(config, shared, tell, ready))
        };
        match video {
            Ok(video) => Ok(Self {
                shared,
                video: Arc::new(video),
                threads,
                output_dir: config.output_dir(),
                window_secs: config.duration_secs,
            }),
            Err(error) => {
                shared.stop.store(true, Ordering::Relaxed);
                for thread in threads {
                    let _ = thread.join();
                }
                Err(error)
            }
        }
    }

    /// Changes which processes are the game, when it starts or ends some.
    pub fn set_game(&self, game: &[u32]) {
        *self.shared.target.lock().unwrap() = game.to_vec();
    }

    /// False once the recording has ended and the session should be discarded.
    pub fn is_alive(&self) -> bool {
        // A thread that crashed did not set `stop`.
        !self.shared.stop.load(Ordering::Relaxed) && !self.threads.iter().any(JoinHandle::is_finished)
    }

    /// One line for the tray menu.
    pub fn status(&self) -> String {
        let (width, height) = self.video.size;
        let held = self.shared.ring.lock().unwrap().buffered_secs().min(f64::from(self.window_secs)).round();
        format!("Recording {width}x{height} at {} FPS, {held} of {} s", self.video.fps, self.window_secs)
    }

    /// Writes the current buffer to a new clip in the folder of `game`, on a
    /// background thread, and passes the outcome to `done`. Missing folders
    /// are created.
    pub fn save(&self, game: &str, done: impl FnOnce(Result<PathBuf, String>) + Send + 'static) {
        // One at a time, also across recordings: a clip takes its name only
        // once it is complete, and until then another would choose the same.
        static SAVING: Mutex<()> = Mutex::new(());
        let snapshot = if self.shared.has_picture.load(Ordering::Relaxed) {
            Ok(self.shared.ring.lock().unwrap().snapshot())
        } else {
            Err("the game's window has not been captured yet".to_string())
        };
        let video = self.video.clone();
        let dir = self.output_dir.join(folder_name(game));
        std::thread::spawn(move || {
            let result = snapshot.and_then(|snapshot| {
                let _saving = SAVING.lock().unwrap_or_else(PoisonError::into_inner);
                std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
                let path = clip_path(&dir);
                mux::write(&snapshot, &video.params, video.fps, &[], &path).map(|()| path)
            });
            done(result);
        });
    }

    /// Ends the recording and waits until its threads are done.
    pub fn stop(mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

impl Drop for Recorder {
    /// Does not wait for the threads, which end by themselves.
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

/// Starts a capture thread and waits until it reports that it works, or why
/// it does not.
fn spawn<T: Send + 'static>(threads: &mut Vec<JoinHandle<()>>, run: impl FnOnce(Sender<Result<T, String>>) + Send + 'static) -> Result<T, String> {
    let (ready, started) = mpsc::channel();
    threads.push(std::thread::spawn(move || run(ready)));
    started.recv().unwrap_or_else(|_| Err("a capture thread crashed".to_string()))
}

/// Turns a game name into a folder name that Windows accepts. The name can come
/// from another process, so it must never be able to point outside the clip
/// folder.
pub fn folder_name(game: &str) -> String {
    let kept: String = game.chars().filter(|c| !c.is_control() && !r#"/\:*?"<>|"#.contains(*c)).collect();
    let words: Vec<&str> = kept.split_whitespace().collect();
    let name: String = words.join(" ").trim_matches('.').trim().chars().take(MAX_FOLDER_NAME).collect();
    // Windows drops these from the end of a folder name.
    let name = name.trim_end_matches([' ', '.']);
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    if name.is_empty() {
        "Unknown".to_string()
    } else if RESERVED_NAMES.iter().any(|reserved| stem.eq_ignore_ascii_case(reserved)) {
        let (stem, rest) = name.split_at(stem.len());
        let changed: String = format!("{stem}_{rest}").chars().take(MAX_FOLDER_NAME).collect();
        // The cut can leave a dot or space at the end again.
        changed.trim_end_matches([' ', '.']).to_string()
    } else {
        name.to_string()
    }
}

/// `Replay_2026-01-31_18-04-59.mp4` in `dir`, by local time.
pub fn clip_path(dir: &Path) -> PathBuf {
    let now = log::local_time();
    let stem = format!(
        "Replay_{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
    );
    free_path(dir, &stem)
}

/// `stem.mp4` in `dir`, numbered if a clip of that name is already there.
fn free_path(dir: &Path, stem: &str) -> PathBuf {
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
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    use super::{CodecParams, Recorder, Shared, clip_path, folder_name, free_path};
    use crate::ffi;
    use crate::ring::Packet;
    use crate::video::VideoInfo;

    /// A folder of its own for one test, removed with it.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("renver-recorder-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A recorder without a video thread, whose buffer holds one packet.
    fn recorder(folder: &Folder) -> Recorder {
        // SAFETY: the context is only described, never opened, and freed once.
        let params = unsafe {
            let mut context = ffi::avcodec_alloc_context3(std::ptr::null());
            (*context).codec_type = ffi::AVMEDIA_TYPE_VIDEO;
            (*context).codec_id = ffi::AV_CODEC_ID_MPEG4;
            (*context).width = 320;
            (*context).height = 240;
            let params = CodecParams::from_context(context);
            ffi::avcodec_free_context(&mut context);
            params.unwrap()
        };
        let shared = Shared::new(300, &[]);
        shared.ring.lock().unwrap().push_video(Packet { time_us: 0, pts: 0, duration: 1, key: true, data: Arc::from([0u8; 64]) });
        Recorder {
            shared: Arc::new(shared),
            video: Arc::new(VideoInfo { params, fps: 30, size: (320, 240) }),
            threads: Vec::new(),
            output_dir: folder.0.clone(),
            window_secs: 300,
        }
    }

    #[test]
    fn a_dropped_recorder_stops_recording() {
        let folder = Folder::new("dropped");
        let recorder = recorder(&folder);
        let shared = recorder.shared.clone();
        assert!(!shared.stop.load(Ordering::Relaxed));
        drop(recorder);
        assert!(shared.stop.load(Ordering::Relaxed));
    }

    #[test]
    fn nothing_is_saved_before_the_first_picture() {
        let folder = Folder::new("early");
        let (sender, results) = mpsc::channel();
        recorder(&folder).save("Game", move |result| sender.send(result).unwrap());
        let result = results.recv_timeout(Duration::from_secs(30)).unwrap();
        assert_eq!(result.unwrap_err(), "the game's window has not been captured yet");
        assert!(!folder.0.exists());
    }

    #[test]
    fn saves_at_the_same_time_become_clips_of_their_own() {
        let folder = Folder::new("three");
        let recorder = recorder(&folder);
        recorder.shared.has_picture.store(true, Ordering::Relaxed);
        let (sender, results) = mpsc::channel();
        for _ in 0..3 {
            let sender = sender.clone();
            recorder.save("Game", move |result| sender.send(result).unwrap());
        }
        let mut clips: Vec<_> = (0..3).map(|_| results.recv_timeout(Duration::from_secs(30)).unwrap().unwrap()).collect();
        clips.sort();
        clips.dedup();
        assert_eq!(clips.len(), 3);
        assert!(clips.iter().all(|clip| clip.starts_with(folder.0.join("Game")) && clip.is_file()));
    }

    #[test]
    fn the_status_says_what_is_recorded_and_how_much_of_it() {
        let folder = Folder::new("status");
        let recorder = recorder(&folder);
        recorder.shared.ring.lock().unwrap().push_video(Packet { time_us: 12_000_000, pts: 360, duration: 1, key: true, data: Arc::from([0u8; 64]) });
        assert_eq!(recorder.status(), "Recording 320x240 at 30 FPS, 12 of 300 s");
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

    #[test]
    fn names_windows_reserves_are_changed() {
        for (name, folder) in [("CON", "CON_"), ("nul", "nul_"), ("COM1", "COM1_"), ("Aux.Game", "Aux_.Game"), ("Control", "Control")] {
            assert_eq!(folder_name(name), folder);
        }
        for (name, folder) in [("PRN", "PRN_"), ("LPT9", "LPT9_"), ("lpt9.a.b", "lpt9_.a.b"), ("CON .x", "CON_ .x")] {
            assert_eq!(folder_name(name), folder);
        }
        for name in ["COM¹", "com²", "COM³", "LPT¹", "LPT²", "lpt³"] {
            assert_eq!(folder_name(name), format!("{name}_"));
        }
        for name in ["COM0", "LPT10", "My CON", "Game.CON"] {
            assert_eq!(folder_name(name), name);
        }
        let long = format!("con.{}", "x".repeat(500));
        assert_eq!(folder_name(&long), format!("con_.{}", "x".repeat(75)));
        // The underscore pushes the last letter out and leaves a dot at the end.
        let long = format!("con.{}.tail", "x".repeat(74));
        assert_eq!(folder_name(&long), format!("con_.{}", "x".repeat(74)));
    }

    #[test]
    fn folder_names_never_end_in_a_dot_or_space() {
        assert_eq!(folder_name("Game . . ."), "Game");
        for end in [".", " "] {
            let name = format!("{}{end}tail", "x".repeat(79));
            assert_eq!(folder_name(&name), "x".repeat(79));
        }
    }

    #[test]
    fn a_clip_never_replaces_an_earlier_one() {
        let dir = std::env::temp_dir().join(format!("renver-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["a.mp4", "a_2.mp4", "a_3.mp4"] {
            assert_eq!(free_path(&dir, "a"), dir.join(name));
            std::fs::write(dir.join(name), b"").unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clips_are_named_after_the_local_time() {
        let path = clip_path(&std::env::temp_dir().join("renver-no-such-folder"));
        let name = path.file_name().unwrap().to_str().unwrap();
        let name = name.strip_suffix(".mp4").unwrap();
        let shape: String = name.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
        assert_eq!(shape, "Replay_0000-00-00_00-00-00");
    }
}
