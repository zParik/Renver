//! One recording session: the threads that fill the replay buffer, and saving
//! the buffer to a clip.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::config::{Config, InputOverlay, Track};
use crate::ring::{Packet, Ring};
use crate::mux::CodecParams;
use crate::video::VideoInfo;
use nvr_core::files::free_path;
use nvr_core::png::{self, Picture};
use nvr_core::film::Film;
use nvr_core::overlay::panel::Status;
use nvr_core::inputs::track;
use crate::{audio, log, mux, paths, video};


/// Longest folder name made from a game name, in characters.
const MAX_FOLDER_NAME: usize = 80;

/// Names Windows keeps for devices. Windows 10 looks only at the part before the
/// first dot, in any case and without the spaces that end it.
const RESERVED_NAMES: [&str; 28] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4",
    "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    "COM¹", "COM²", "COM³", "LPT¹", "LPT²", "LPT³",
];

/// Where the video thread puts a picture that somebody asked for, or why there
/// is none.
pub type Wanted = Sender<Result<Arc<Picture>, String>>;

/// How long a screenshot may wait for its picture, which comes with the next
/// frame.
const PICTURE_WITHIN: Duration = Duration::from_secs(3);

/// State shared by the capture threads.
pub struct Shared {
    pub ring: Mutex<Ring>,
    pub stop: AtomicBool,
    /// Time zero of every timestamp in the ring.
    pub start: Instant,
    /// The game's processes, whose windows are recorded. What reads the keys
    /// has it too.
    pub target: Arc<Mutex<Vec<u32>>>,
    /// Record a whole display, whatever it shows, and not a window.
    pub whole: AtomicBool,
    /// `Config::input_overlay`. `None` while it is off.
    pub input_overlay: Mutex<Option<InputOverlay>>,
    /// Why there is no input overlay although it is on.
    pub input_problem: Mutex<Option<String>>,
    /// The window that is captured at the moment, 0 for none.
    pub window: AtomicIsize,
    /// A window has delivered a picture. Until then all frames are black.
    pub has_picture: AtomicBool,
    /// The window that is captured covers its monitor.
    pub fullscreen: AtomicBool,
    /// The game has the focus, but its picture stands still.
    pub frozen: AtomicBool,
    /// Screenshots that wait for the next frame.
    pub wanted: Mutex<Vec<Wanted>>,
    /// The recording ended for a reason that a new one does not have.
    pub restart_now: AtomicBool,
}

impl Shared {
    pub(crate) fn new(window_secs: u32, audio_tracks: usize, game: &[u32]) -> Self {
        Self {
            ring: Mutex::new(Ring::new(window_secs, audio_tracks)),
            stop: AtomicBool::new(false),
            start: Instant::now(),
            target: Arc::new(Mutex::new(game.to_vec())),
            whole: AtomicBool::new(false),
            input_overlay: Mutex::new(None),
            input_problem: Mutex::new(None),
            window: AtomicIsize::new(0),
            has_picture: AtomicBool::new(false),
            fullscreen: AtomicBool::new(false),
            frozen: AtomicBool::new(false),
            wanted: Mutex::default(),
            restart_now: AtomicBool::new(false),
        }
    }
}

pub struct Recorder {
    pub(crate) shared: Arc<Shared>,
    /// Shared with the threads that write clips.
    video: Arc<VideoInfo>,
    /// The audio tracks in the order of the config, shared like the video.
    audio: Arc<Vec<(Track, CodecParams)>>,
    threads: Vec<JoinHandle<()>>,
    output_dir: PathBuf,
    window_secs: u32,
    /// The recording to a file, and those that are being completed.
    film: Option<Film>,
    ending: Vec<Film>,
}

impl Recorder {
    /// Starts recording the windows of the processes in `game`, or with `whole`
    /// a display, where those are only what the game track holds. Returns once
    /// the encoder runs, or with the reason it does not. `tell` gets what the
    /// player should know while it runs.
    pub fn start(config: &Config, game: &[u32], whole: bool, tell: Arc<dyn Fn(&str) + Send + Sync>) -> Result<Self, String> {
        let tracks = config.audio_tracks.clone();
        let shared = Arc::new(Shared::new(config.duration_secs, tracks.len(), game));
        shared.whole.store(whole, Ordering::Relaxed);
        *shared.input_overlay.lock().unwrap() = config.input_overlay();
        let mut threads = Vec::new();
        let streams = (|| {
            let video = {
                let (config, shared, tell) = (config.clone(), shared.clone(), tell.clone());
                spawn(&mut threads, move |ready| video::run(config, shared, tell, ready))?
            };
            let params = if tracks.is_empty() {
                Vec::new()
            } else {
                let (tracks, shared) = (tracks.clone(), shared.clone());
                spawn(&mut threads, move |ready| audio::run(tracks, shared, tell, ready))?
            };
            Ok((video, tracks.into_iter().zip(params).collect()))
        })();
        match streams {
            Ok((video, audio)) => Ok(Self {
                shared,
                video: Arc::new(video),
                audio: Arc::new(audio),
                threads,
                output_dir: paths::clips(config),
                window_secs: config.duration_secs,
                film: None,
                ending: Vec::new(),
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

    /// Goes over to a whole display, or back to the game's window.
    pub fn set_whole(&self, whole: bool) {
        self.shared.whole.store(whole, Ordering::Relaxed);
    }

    /// Turns the input overlay on or off, moves it or changes its theme.
    pub fn set_input_overlay(&self, config: &Config) {
        *self.shared.input_overlay.lock().unwrap() = config.input_overlay();
    }

    pub fn input_problem(&self) -> Option<String> {
        self.shared.input_problem.lock().unwrap().clone()
    }

    /// False once the recording has ended and the session should be discarded.
    pub fn is_alive(&self) -> bool {
        // A thread that crashed did not set `stop`. Only that of the video, the
        // first, ends the recording: a clip without sound beats none.
        !self.shared.stop.load(Ordering::Relaxed) && !self.threads.first().is_some_and(JoinHandle::is_finished)
    }

    /// One line for the tray menu.
    pub fn status(&self) -> String {
        let (width, height) = self.video.size;
        format!("Recording {width}x{height} at {} FPS, {} of {} s", self.video.fps, self.buffered(), self.window_secs)
    }

    /// The same as a code, without the seconds in the buffer.
    pub fn state(&self) -> Status {
        Status::Recording { output: None, size: self.video.size, fps: self.video.fps, codec: None, of: self.window_secs, mib: None }
    }

    /// Seconds in the buffer.
    pub fn buffered(&self) -> u32 {
        self.shared.ring.lock().unwrap().buffered_secs().min(f64::from(self.window_secs)).round() as u32
    }

    /// Changes the length of the buffer while it is in use.
    pub fn set_window(&mut self, secs: u32) {
        self.window_secs = secs;
        self.shared.ring.lock().unwrap().set_window(secs);
    }

    /// Writes the current buffer, or its last `secs` seconds, to a new clip in
    /// the folder of `game`, on a background thread, and passes the outcome to
    /// `done`. Missing folders are created. With `clear`, the buffer lets go of
    /// what the clip holds once that is written.
    pub fn save(&self, game: &str, secs: Option<u32>, clear: bool, done: impl FnOnce(Result<PathBuf, String>) + Send + 'static) {
        // One at a time, also across recordings: a clip takes its name only
        // once it is complete, and until then another would choose the same.
        static SAVING: Mutex<()> = Mutex::new(());
        let snapshot = if self.shared.has_picture.load(Ordering::Relaxed) {
            let ring = self.shared.ring.lock().unwrap();
            Ok(secs.map_or_else(|| ring.snapshot(), |secs| ring.snapshot_last(secs)))
        } else {
            Err(match self.shared.whole.load(Ordering::Relaxed) {
                true => "the screen has not been captured yet".to_string(),
                false => "the game's window has not been captured yet".to_string(),
            })
        };
        let (shared, video, audio) = (self.shared.clone(), self.video.clone(), self.audio.clone());
        let dir = self.output_dir.join(folder_name(game));
        let (layout, colors) = InputOverlay::look(self.shared.input_overlay.lock().unwrap().as_ref());
        std::thread::spawn(move || {
            let result = snapshot.and_then(|mut snapshot| {
                let _saving = SAVING.lock().unwrap_or_else(PoisonError::into_inner);
                if clear {
                    shared.ring.lock().unwrap().catch_up(&mut snapshot);
                }
                std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
                let path = file_path(&dir, "Replay", "mp4");
                let audio: Vec<_> = audio.iter().map(|(track, params)| mux::AudioTrack { title: track.title(), params }).collect();
                mux::write(&snapshot, &video.params, video.fps, &audio, &path)?;
                // The clip is worth more than this file.
                if let Err(error) = track::save(&snapshot, video.fps, video.size.1, &layout, colors, &path) {
                    log!("the clip has no file with the keys: {error}");
                }
                if let (true, Some(last)) = (clear, snapshot.video.last()) {
                    shared.ring.lock().unwrap().forget(last.time_us);
                }
                Ok(path)
            });
            done(result);
        });
    }

    /// Writes the picture that is captured at the moment to a new file in the
    /// folder of `game`, on a background thread, and passes the outcome to
    /// `done`.
    pub fn screenshot(&self, game: &str, done: impl FnOnce(Result<PathBuf, String>) + Send + 'static) {
        // As for clips. The names differ from theirs, so those need no wait.
        static SAVING: Mutex<()> = Mutex::new(());
        let (sender, picture) = mpsc::channel();
        self.shared.wanted.lock().unwrap().push(sender);
        let dir = self.output_dir.join(folder_name(game));
        std::thread::spawn(move || {
            let picture = picture.recv_timeout(PICTURE_WITHIN).unwrap_or_else(|_| Err("the recording has no picture".to_string()));
            done(picture.and_then(|picture| {
                let _saving = SAVING.lock().unwrap_or_else(PoisonError::into_inner);
                std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
                let path = file_path(&dir, "Screenshot", "png");
                png::write(&picture, &path)?;
                Ok(path)
            }));
        });
    }

    /// Starts to write everything from now on to a new file in the folder of
    /// `game`, until `end_film` or `stop`. `done` gets the outcome once it is
    /// complete, and is dropped without a call if there is no file.
    pub fn film(&mut self, game: &str, done: impl FnOnce(Result<PathBuf, String>) + Send + 'static) -> Result<PathBuf, String> {
        self.end_film();
        let dir = self.output_dir.join(folder_name(game));
        std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let path = file_path(&dir, "Recording", "mp4");
        let fps = self.video.fps;
        let (video, audio) = (self.video.clone(), self.audio.clone());
        let open = move |first: &Packet, path: &Path| {
            let audio: Vec<_> = audio.iter().map(|(track, params)| mux::AudioTrack { title: track.title(), params }).collect();
            mux::Writer::open(first, &video.params, fps, &audio, path, true)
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

    /// Ends the recording and waits until its threads are done, and the file
    /// that is recorded is complete.
    pub fn stop(mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
        self.end_film();
        for film in self.ending.drain(..) {
            film.wait();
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

/// A new file in `dir` with the local time after `kind`, like
/// `Replay_2026-01-31_18-04-59.mp4` with the `ending` `mp4`.
pub fn file_path(dir: &Path, kind: &str, ending: &str) -> PathBuf {
    let now = log::local_time();
    let stem = format!(
        "{kind}_{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
    );
    free_path(dir, &stem, ending)
}

#[cfg(test)]
mod tests {
    use nvr_core::png::{self, Picture};
    use std::ffi::{CStr, CString};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    use crate::mux::AUDIO_SAMPLE_RATE;
    use super::{CodecParams, Recorder, Shared, Status, file_path, folder_name, free_path};
    use crate::config::Track;
    use crate::ring::Packet;
    use crate::video::VideoInfo;
    use crate::{aac, ffi};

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
        recorder_with(folder, &[])
    }

    /// The same with one second of silence in each of these audio tracks.
    fn recorder_with(folder: &Folder, tracks: &[Track]) -> Recorder {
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
        let shared = Arc::new(Shared::new(300, tracks.len(), &[]));
        shared.ring.lock().unwrap().push_video(Packet { time_us: 0, pts: 0, duration: 1, key: true, data: Arc::from([0u8; 64]) });
        let audio = tracks.iter().enumerate().map(|(index, &track)| {
            let mut encoder = aac::Track::new(index, shared.clone()).unwrap();
            encoder.append(&vec![0.0; AUDIO_SAMPLE_RATE as usize * 2]).unwrap();
            (track, encoder.params().unwrap())
        });
        let audio = Arc::new(audio.collect());
        Recorder {
            shared,
            audio,
            video: Arc::new(VideoInfo { params, fps: 30, size: (320, 240) }),
            threads: Vec::new(),
            output_dir: folder.0.clone(),
            window_secs: 300,
            film: None,
            ending: Vec::new(),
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
        recorder(&folder).save("Game", None, true, move |result| sender.send(result).unwrap());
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
            recorder.save("Game", None, true, move |result| sender.send(result).unwrap());
        }
        let mut clips: Vec<_> = (0..3).map(|_| results.recv_timeout(Duration::from_secs(30)).unwrap().unwrap()).collect();
        clips.sort();
        clips.dedup();
        assert_eq!(clips.len(), 3);
        assert!(clips.iter().all(|clip| clip.starts_with(folder.0.join("Game")) && clip.is_file()));
    }

    #[test]
    fn a_clip_clears_the_buffer_once_it_is_written_and_a_shorter_one_does_not() {
        let folder = Folder::new("clears");
        let mut recorder = recorder(&folder);
        recorder.shared.has_picture.store(true, Ordering::Relaxed);
        for second in 1..10 {
            recorder.shared.ring.lock().unwrap().push_video(Packet { time_us: second * 1_000_000, pts: second * 30, duration: 1, key: true, data: Arc::from([0u8; 64]) });
        }
        let saved = |recorder: &Recorder, secs, clear| {
            let (sender, results) = mpsc::channel();
            recorder.save("Game", secs, clear, move |result| sender.send(result).unwrap());
            let result = results.recv_timeout(Duration::from_secs(30)).unwrap();
            (result.is_ok(), recorder.shared.ring.lock().unwrap().snapshot().video.len())
        };
        assert_eq!(saved(&recorder, Some(3), false), (true, 10));
        // A file is where the folder of the clips should be.
        std::fs::write(folder.0.join("no-folder"), b"").unwrap();
        recorder.output_dir = folder.0.join("no-folder");
        assert_eq!(saved(&recorder, None, true), (false, 10));
        recorder.output_dir = folder.0.clone();
        assert_eq!(saved(&recorder, None, true), (true, 1));
    }

    #[test]
    fn a_screenshot_gets_its_picture_from_the_video_thread() {
        let folder = Folder::new("screenshot");
        let recorder = recorder(&folder);
        let (sender, results) = mpsc::channel();
        let ask = || {
            let sender = sender.clone();
            recorder.screenshot("Game", move |result| sender.send(result).unwrap());
            recorder.shared.wanted.lock().unwrap().pop().unwrap()
        };
        let picture = Arc::new(Picture { width: 2, height: 1, stride: 8, order: png::Order::Bgra, pixels: vec![9; 8] });
        ask().send(Ok(picture)).unwrap();
        let path = results.recv_timeout(Duration::from_secs(30)).unwrap().unwrap();
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(path.starts_with(folder.0.join("Game")) && path.is_file() && name.starts_with("Screenshot_") && name.ends_with(".png"), "{path:?}");
        ask().send(Err("nothing yet".to_string())).unwrap();
        assert_eq!(results.recv_timeout(Duration::from_secs(30)).unwrap().unwrap_err(), "nothing yet");
        // The recording ends.
        drop(ask());
        assert_eq!(results.recv_timeout(Duration::from_secs(30)).unwrap().unwrap_err(), "the recording has no picture");
    }

    #[test]
    fn a_crash_of_the_audio_thread_does_not_end_the_recording() {
        let folder = Folder::new("audio-crash");
        let mut recorder = recorder(&folder);
        let (end, wait) = mpsc::channel::<()>();
        recorder.threads.push(std::thread::spawn(move || wait.recv().unwrap_or(())));
        recorder.threads.push(std::thread::spawn(|| {}));
        while !recorder.threads[1].is_finished() {
            std::thread::yield_now();
        }
        assert!(recorder.is_alive());
        drop(end);
        while !recorder.threads[0].is_finished() {
            std::thread::yield_now();
        }
        assert!(!recorder.is_alive(), "the video has ended");
    }

    /// The titles of the audio streams of a clip.
    fn titles(clip: &Path) -> Vec<String> {
        let name = CString::new(clip.to_str().unwrap()).unwrap();
        // SAFETY: the clip is opened before it is read and closed after. The
        // streams are read below their count, and a found entry has a value.
        unsafe {
            let mut input = std::ptr::null_mut();
            ffi::check(ffi::avformat_open_input(&mut input, name.as_ptr(), std::ptr::null(), std::ptr::null_mut()), "cannot open the clip").unwrap();
            let streams = std::slice::from_raw_parts((*input).streams, (*input).nb_streams as usize);
            let audio = streams.iter().filter(|&&stream| (*(*stream).codecpar).codec_type == ffi::AVMEDIA_TYPE_AUDIO);
            let titles = audio.map(|&stream| {
                let entry = ffi::av_dict_get((*stream).metadata, c"handler_name".as_ptr(), std::ptr::null(), 0);
                CStr::from_ptr((*entry).value).to_str().unwrap().to_string()
            });
            let titles = titles.collect();
            ffi::avformat_close_input(&mut input);
            titles
        }
    }

    #[test]
    fn a_clip_has_the_audio_tracks_by_name_and_in_their_order() {
        let folder = Folder::new("tracks");
        let tracks = [Track::Mic, Track::Game, Track::Discord, Track::Background];
        let recorder = recorder_with(&folder, &tracks);
        recorder.shared.has_picture.store(true, Ordering::Relaxed);
        let (sender, results) = mpsc::channel();
        recorder.save("Game", None, true, move |result| sender.send(result).unwrap());
        let clip = results.recv_timeout(Duration::from_secs(30)).unwrap().unwrap();
        assert_eq!(titles(&clip), tracks.map(Track::title));
    }

    #[test]
    fn the_status_says_what_is_recorded_and_how_much_of_it() {
        let folder = Folder::new("status");
        let recorder = recorder(&folder);
        recorder.shared.ring.lock().unwrap().push_video(Packet { time_us: 12_000_000, pts: 360, duration: 1, key: true, data: Arc::from([0u8; 64]) });
        assert_eq!(recorder.status(), "Recording 320x240 at 30 FPS, 12 of 300 s");
        assert_eq!(recorder.state(), Status::Recording { output: None, size: (320, 240), fps: 30, codec: None, of: 300, mib: None });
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
            assert_eq!(free_path(&dir, "a", "mp4"), dir.join(name));
            std::fs::write(dir.join(name), b"").unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clips_are_named_after_the_local_time() {
        let path = file_path(&std::env::temp_dir().join("renver-no-such-folder"), "Replay", "mp4");
        let name = path.file_name().unwrap().to_str().unwrap();
        let name = name.strip_suffix(".mp4").unwrap();
        let shape: String = name.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
        assert_eq!(shape, "Replay_0000-00-00_00-00-00");
    }
}
