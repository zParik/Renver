//! Small copies of saved clips, made to fit an upload limit. The `ffmpeg`
//! program does the encoding, at the lowest priority and one clip at a time,
//! so a failed encode never touches the recording.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::config::{self, Config, Encoder, Track};
use crate::files::free_path;
use crate::log;
use crate::said::{Original, Said};
#[cfg(not(windows))]
pub use system::{keep_from_tools, list_path};

#[cfg(not(windows))]
#[path = "compress/linux.rs"]
mod system;
#[cfg(windows)]
#[path = "compress/windows.rs"]
pub mod system;

pub mod copy;
pub mod cut;
pub mod look;
pub mod preview;

/// Part of the size that the streams may fill. The rest is for the container
/// and for an encoder that lands above its target.
const FILL: f64 = 0.95;
const AUDIO_KBPS: u32 = 96;
/// The same for a mix in a copy that need not be small, as in a clip.
const MIX_KBPS: u32 = 160;
/// Below this an encoder cannot follow the target any more.
const MIN_VIDEO_KBPS: u32 = 50;
const MAX_HEIGHT: u32 = 1080;
const MAX_FPS: u32 = 60;
/// Most processor threads that an encode uses while a game runs or memory is
/// short.
const MAX_THREADS: usize = 4;
/// How far the length of the copy may be from that of the clip, in seconds.
const LENGTH_TOLERANCE: f64 = 1.0;
/// How often a running encode is looked at.
const POLL: Duration = Duration::from_millis(50);
/// Longest name of a copy without its size and ending, in bytes. File systems
/// take 255 for all of it.
const MAX_STEM: usize = 220;
/// Free memory in KiB below which it is short. An encode of a 1440p clip takes
/// about 1 GB with 14 threads, and less with fewer.
const LITTLE_MEMORY: u64 = 3 << 20;
/// Name of the copy inside its work folder.
const COPY: &str = "copy.mp4";

/// The longest clip, in seconds, that still looks good in `size_mb`. `None`
/// when every clip does.
pub fn good_secs(size_mb: u32) -> Option<u32> {
    let secs = size_mb * 3;
    (secs < config::MAX_SECS).then_some(secs)
}

/// How to make the small copy of one clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    size_mb: u32,
    encoder: Encoder,
    keep_original: bool,
}

impl Settings {
    /// What `config` asks for, if it asks for small copies.
    pub fn of(config: &Config) -> Option<Self> {
        config.compress.then_some(Self { size_mb: config.compress_size_mb, encoder: config.compress_encoder, keep_original: config.keep_original })
    }

    fn limit(&self) -> u64 {
        self.size_mb as u64 * 1024 * 1024
    }
}

/// A clip that waits for its copy.
type Job = (PathBuf, Settings);

/// One line of the list of waiting clips.
fn job_line((clip, settings): &Job) -> String {
    format!("{} {} {} {}", settings.size_mb, settings.encoder.key(), settings.keep_original, clip.display())
}

fn parse_job(line: &str) -> Option<Job> {
    let mut parts = line.splitn(4, ' ');
    let size_mb = parts.next()?.parse().ok()?;
    let key = parts.next()?;
    let encoder = Encoder::ALL.into_iter().find(|encoder| encoder.key() == key)?;
    let keep_original = parts.next()?.parse().ok()?;
    Some((PathBuf::from(parts.next()?), Settings { size_mb, encoder, keep_original }))
}

struct Waiting {
    jobs: VecDeque<Job>,
    /// A game runs, or may run.
    game: bool,
    quit: bool,
    /// Holds `jobs` as well, for the next daemon.
    list: PathBuf,
}

impl Waiting {
    fn save(&self) {
        let written = if self.jobs.is_empty() {
            std::fs::remove_file(&self.list).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
        } else {
            let lines: String = self.jobs.iter().map(|job| job_line(job) + "\n").collect();
            config::write_whole(&self.list, &lines)
        };
        if let Err(error) = written {
            log!("cannot write {}: {error}", self.list.display());
        }
    }
}

struct Shared {
    waiting: Mutex<Waiting>,
    changed: Condvar,
    /// Ends the running encode.
    stop: AtomicBool,
}

/// Hands clips to the worker.
#[derive(Clone)]
pub struct Queue(Arc<Shared>);

impl Queue {
    pub fn add(&self, clip: PathBuf, settings: Settings) {
        let mut waiting = self.0.waiting.lock().unwrap();
        waiting.jobs.push_back((clip, settings));
        waiting.save();
        self.0.changed.notify_all();
    }
}

/// The worker that makes the copies, one after the other, while no game runs.
pub struct Compressor {
    shared: Arc<Shared>,
    worker: JoinHandle<()>,
}

impl Compressor {
    /// Starts the worker with the clips that `list` still holds. It first
    /// clears what a killed process left in the game folders of `clips`. Then
    /// it waits for the first `set_game`, and passes each outcome to `report`,
    /// in words for the user.
    pub fn start(list: PathBuf, clips: PathBuf, report: impl Fn(String) + Send + 'static) -> Self {
        let jobs = std::fs::read_to_string(&list).unwrap_or_default().lines().filter_map(parse_job).collect();
        let waiting = Mutex::new(Waiting { jobs, game: true, quit: false, list });
        let shared = Arc::new(Shared { waiting, changed: Condvar::new(), stop: AtomicBool::new(false) });
        let worker = std::thread::spawn({
            let shared = shared.clone();
            move || {
                clear_leftovers(&clips);
                while shared.next(&report) {}
            }
        });
        Self { shared, worker }
    }

    pub fn queue(&self) -> Queue {
        Queue(self.shared.clone())
    }

    /// Says whether a game runs. One that starts ends the running encode,
    /// which starts over once the game is closed.
    pub fn set_game(&self, game: bool) {
        let mut waiting = self.shared.waiting.lock().unwrap();
        if std::mem::replace(&mut waiting.game, game) == game {
            return;
        }
        if game {
            self.shared.stop.store(true, Ordering::Relaxed);
        }
        self.shared.changed.notify_all();
    }

    /// How many clips wait for a copy, with the one that is being made.
    pub fn count(&self) -> usize {
        self.shared.waiting.lock().unwrap().jobs.len()
    }

    /// Ends the running encode and forgets every clip that waits. Their
    /// originals stay. Returns how many there were.
    pub fn drop_all(&self) -> usize {
        let mut waiting = self.shared.waiting.lock().unwrap();
        let count = waiting.jobs.len();
        if count > 0 {
            waiting.jobs.clear();
            waiting.save();
            self.shared.stop.store(true, Ordering::Relaxed);
        }
        count
    }

    /// Tells the worker to give up, without waiting for it.
    pub fn cancel(&self) {
        self.shared.waiting.lock().unwrap().quit = true;
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.changed.notify_all();
    }

    /// Ends a running encode and removes what it wrote. The next daemon makes
    /// the copies that are left.
    pub fn stop(self) {
        self.cancel();
        let _ = self.worker.join();
    }
}

impl Shared {
    /// Waits for a clip and makes its copy. False when the worker has to end.
    fn next(&self, report: &impl Fn(String)) -> bool {
        let waiting = self.waiting.lock().unwrap();
        let waiting = self.changed.wait_while(waiting, |waiting| !waiting.quit && (waiting.game || waiting.jobs.is_empty())).unwrap();
        if waiting.quit {
            return false;
        }
        let job = waiting.jobs[0].clone();
        let (clip, settings) = &job;
        self.stop.store(false, Ordering::Relaxed);
        drop(waiting);

        // The user may have deleted the clip since.
        let outcome = if clip.exists() { compress(clip, *settings, false, &self.stop) } else { Ok(None) };
        if outcome.is_err() && self.stop.load(Ordering::Relaxed) {
            return true;
        }
        let mut waiting = self.waiting.lock().unwrap();
        // The user may have dropped it at the last moment.
        if waiting.jobs.front() == Some(&job) {
            waiting.jobs.pop_front();
            waiting.save();
        }
        drop(waiting);
        match outcome {
            Ok(Some(done)) => report(done),
            Ok(None) => {}
            Err(error) => report(format!("No small copy of {}: {error}. The original is kept.", clip.display())),
        }
        true
    }
}

/// Makes a small copy of each of `files` now, for `nvr compress`. Always keeps
/// the originals. Passes each step to `report`, in words for the user, and
/// fails when any file got no copy it needed. `game_runs` says whether to leave
/// room for a game, and is asked before each file.
pub fn compress_files(files: &[PathBuf], size_mb: u32, encoder: Encoder, game_runs: impl Fn() -> bool, stop: &AtomicBool, report: impl Fn(&str)) -> Result<(), String> {
    let settings = Settings { size_mb, encoder, keep_original: true };
    let mut failed = 0;
    for file in files {
        let name = file.file_name().unwrap_or(file.as_os_str()).to_string_lossy();
        report(&format!("Compressing {name} to fit into {size_mb} MB"));
        // Nothing waits here, so a game may run.
        let outcome = compress(file, settings, game_runs(), stop);
        if stop.load(Ordering::Relaxed) && outcome.is_err() {
            return Err("stopped".to_string());
        }
        match outcome {
            Ok(Some(done)) => report(&done),
            Ok(None) => report(&format!("{name} already fits into {size_mb} MB")),
            Err(error) => {
                failed += 1;
                report(&format!("No small copy of {name}: {error}"));
            }
        }
    }
    if failed > 0 { Err(format!("{failed} of {} files got no copy", files.len())) } else { Ok(()) }
}

/// What has to be known about a clip or a copy.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Media {
    secs: f64,
    bytes: u64,
    height: u32,
    fps: f64,
    /// The audio tracks that belong into a copy: all of a clip, whose tracks
    /// are parts of one sound, and the first of any other video, whose tracks
    /// may be languages.
    audio_tracks: usize,
    /// All audio tracks there are.
    sounds: usize,
}

/// The sound of a copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sound {
    /// The audio tracks of the clip that go into it, counted from 0.
    pub tracks: Vec<usize>,
    /// Whether they become one track.
    pub mixed: bool,
}

impl Sound {
    /// The first `tracks` tracks as one.
    fn mix_of(tracks: usize) -> Self {
        Self { tracks: (0..tracks).collect(), mixed: true }
    }

    /// How many audio tracks the copy has.
    fn streams(&self) -> usize {
        if self.mixed { self.tracks.len().min(1) } else { self.tracks.len() }
    }

    fn kbps(&self) -> u32 {
        AUDIO_KBPS * self.streams() as u32
    }
}

impl Media {
    fn read(path: &Path, stop: &AtomicBool) -> Result<Self, String> {
        let bytes = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?.len();
        let mut command = system::tool("ffprobe");
        command.args(["-v", "error", "-of", "default=noprint_wrappers=1", "-show_entries", "stream=codec_type,height,avg_frame_rate:stream_tags=handler_name:format=duration"]).arg(path);
        Self::parse(&run(command, false, stop)?.text, bytes).ok_or_else(|| "it is not a readable video".to_string())
    }

    /// Reads what `ffprobe` prints. `None` when there is no video in it.
    fn parse(text: &str, bytes: u64) -> Option<Self> {
        let values = |key: &'static str| text.lines().filter_map(move |line| line.split_once('=').filter(|(name, _)| *name == key).map(|(_, value)| value));
        let rate = |value: &str| {
            let (frames, secs) = value.split_once('/')?;
            let rate = frames.parse::<f64>().ok()? / secs.parse::<f64>().ok()?;
            (rate.is_finite() && rate > 0.0).then_some(rate)
        };
        let audio = values("codec_type").filter(|kind| *kind == "audio").count();
        let ours = values("TAG:handler_name").filter(|name| Track::ALL.iter().any(|track| track.title() == *name)).count();
        Some(Self {
            secs: values("duration").find_map(|value| value.parse().ok()).filter(|secs| *secs > 0.0)?,
            bytes,
            height: values("height").find_map(|value| value.parse().ok()).filter(|height| *height > 0)?,
            fps: values("avg_frame_rate").find_map(rate)?,
            audio_tracks: if ours == audio { audio } else { 1 },
            sounds: audio,
        })
    }
}

/// How a clip is encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Plan {
    video_kbps: u32,
    height: u32,
    /// Frame rate to go down to, when the clip has more.
    fps: Option<u32>,
}

impl Plan {
    /// Spreads `limit` bytes over the clip. The fewer bits there are, the
    /// smaller the picture gets, because a large one would fall apart.
    fn new(clip: &Media, sound: &Sound, limit: u64) -> Self {
        let audio = sound.kbps() as f64;
        let total = limit as f64 * FILL * 8.0 / 1000.0 / clip.secs;
        let video_kbps = ((total - audio) as u32).max(MIN_VIDEO_KBPS);
        let most = match video_kbps {
            0..300 => 480,
            300..600 => 720,
            _ => MAX_HEIGHT,
        };
        // Both encoders need an even height.
        Self { video_kbps, height: clip.height.min(most).max(2) & !1, fps: (clip.fps > MAX_FPS as f64 + 1.0).then_some(MAX_FPS) }
    }

    /// False when even the lowest bitrates fill more than `limit`.
    fn possible(clip: &Media, sound: &Sound, limit: u64) -> bool {
        (sound.kbps() + MIN_VIDEO_KBPS) as f64 * 1000.0 / 8.0 * clip.secs <= limit as f64
    }

    /// The plan after a copy came out at `bytes`, above `limit`.
    fn lowered(self, bytes: u64, limit: u64) -> Self {
        let video_kbps = (self.video_kbps as f64 * limit as f64 / bytes as f64 * FILL) as u32;
        Self { video_kbps: video_kbps.max(MIN_VIDEO_KBPS), ..self }
    }

    /// The `ffmpeg` arguments of each run that makes the copy.
    fn runs(&self, clip: &Path, sound: &Sound, encoder: Encoder, threads: usize) -> Vec<Vec<OsString>> {
        let fps = self.fps.map(|fps| format!("fps={fps},")).unwrap_or_default();
        let (height, kbps) = (self.height, self.video_kbps);
        let run = |before: &str, after: &str, audio: bool| {
            let mut args: Vec<OsString> = format!("-v error -nostdin -y {before} -i").split_whitespace().map(OsString::from).collect();
            args.push(clip.into());
            args.extend(format!("-map 0:V:0 {after}").split_whitespace().map(OsString::from));
            args.extend(if audio { audio_args(sound, Some(AUDIO_KBPS)) } else { vec!["-an".into()] });
            args
        };
        let to_file = |mut args: Vec<OsString>| {
            args.extend(["-movflags", "+faststart", COPY].map(OsString::from));
            args
        };
        match encoder {
            Encoder::Cpu => {
                let before = format!("-threads {threads}");
                // Both passes need the same frames. FFmpeg before 7 may repeat one
                // in the second, which has the sound, and x264 then gives up.
                let pass = |number: u32| format!("-filter_threads 1 -vf {fps}scale=-2:{height} -fps_mode passthrough -c:v libx264 -preset medium -pix_fmt yuv420p -b:v {kbps}k -threads {threads} -pass {number} -passlogfile pass");
                let mut first = run(&before, &pass(1), false);
                first.extend(["-f", "null", system::NOTHING].map(OsString::from));
                vec![first, to_file(run(&before, &pass(2), true))]
            }
            Encoder::Gpu => {
                let quality = "-c:v h264_nvenc -preset p7 -tune hq -multipass fullres -rc vbr -spatial-aq 1 -temporal-aq 1 -rc-lookahead 32";
                let after = format!("-vf {fps}scale_cuda=-2:{height}:format=nv12 {quality} -b:v {kbps}k -maxrate {}k -bufsize {}k", kbps * 14 / 10, kbps * 2);
                vec![to_file(run("-hwaccel cuda -hwaccel_output_format cuda", &after, true))]
            }
        }
    }
}

/// The arguments for the sound of a copy, encoded at `kbps` a track. Without
/// that, a track that is not mixed is taken over as it is.
///
/// In a mix each track keeps its loudness, and the limiter catches the sum
/// where it would clip.
fn audio_args(sound: &Sound, kbps: Option<u32>) -> Vec<OsString> {
    let mixed = sound.mixed && sound.tracks.len() > 1;
    let mut args: Vec<String> = Vec::new();
    if mixed {
        let inputs: String = sound.tracks.iter().map(|track| format!("[0:a:{track}]")).collect();
        let count = sound.tracks.len();
        args.extend(["-filter_complex".into(), format!("{inputs}amix=inputs={count}:duration=longest:normalize=0,alimiter=limit=0.95:level=false[mix]"), "-map".into(), "[mix]".into()]);
    } else {
        args.extend(sound.tracks.iter().flat_map(|track| ["-map".to_string(), format!("0:a:{track}")]));
    }
    match kbps.or(mixed.then_some(MIX_KBPS)) {
        _ if sound.tracks.is_empty() => {}
        Some(kbps) => args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), format!("{kbps}k"), "-ac".into(), "2".into()]),
        None => args.extend(["-c:a".into(), "copy".into()]),
    }
    args.into_iter().map(OsString::from).collect()
}

fn processor_count() -> usize {
    std::thread::available_parallelism().map_or(1, |count| count.get())
}

/// The part of the processors that an encode may keep busy, so that the
/// computer stays quick however many clips wait.
fn half(processors: usize) -> usize {
    (processors / 2).max(1)
}

/// How many threads an encode uses, with `memory` KiB free.
fn thread_count(processors: usize, game: bool, memory: Option<u64>) -> usize {
    if game || memory.is_some_and(|free| free < LITTLE_MEMORY) { (processors / 4).clamp(1, MAX_THREADS) } else { half(processors) }
}

/// What a program printed.
#[derive(Debug, PartialEq)]
struct Output {
    text: String,
    /// What it reported beside that.
    errors: String,
    /// It also reported errors, although it went on to the end.
    complained: bool,
}

/// Runs a program at the lowest priority. Ends it when `stop` is set.
fn run(command: Command, game: bool, stop: &AtomicBool) -> Result<Output, String> {
    let program = Path::new(command.get_program()).file_name().unwrap_or(command.get_program()).to_string_lossy().into_owned();
    let mut child = system::start(&command, &program, game)?;
    let (output, errors) = (collect(child.stdout.take()), collect(child.stderr.take()));
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if !stop.load(Ordering::Relaxed) => std::thread::sleep(POLL),
            stopped => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(stopped.err().map_or("the daemon stopped".to_string(), |e| e.to_string()));
            }
        }
    };
    let (output, errors) = (output.join().unwrap_or_default(), errors.join().unwrap_or_default());
    match status.code() {
        Some(0) => Ok(Output { text: output, complained: !errors.trim().is_empty(), errors }),
        // What `nice` answers when there is no such program.
        Some(127) => Err(format!("{program} is not installed")),
        _ => Err(errors.lines().rfind(|line| !line.trim().is_empty()).map_or(format!("{program} failed, {status}"), |line| format!("{program}: {}", line.trim()))),
    }
}

/// Reads a pipe to its end on a thread, so that the program never waits for
/// room in it.
fn collect(pipe: Option<impl Read + Send + 'static>) -> JoinHandle<String> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

/// A hidden folder beside the clip for the unfinished copy and the encoder's
/// notes. It goes away with this value.
struct WorkDir {
    path: PathBuf,
    /// Locked for as long as this process uses the folder. The kernel lets go
    /// of it when the process is killed.
    lock: Option<File>,
}

/// Where the work folder for a copy of `clip` is. The name is short and the
/// same on each try, whatever the clip is called.
fn work_path(clip: &Path, size_mb: u32) -> Result<PathBuf, String> {
    let id = system::file_id(clip).map_err(|e| e.to_string())?;
    Ok(clip.with_file_name(format!(".renver-{id}-{size_mb}MB.partial")))
}

impl WorkDir {
    /// Creates the folder, or takes over one that a killed process left.
    fn create(path: PathBuf) -> Result<Self, String> {
        let failed = |e: std::io::Error| format!("cannot create {}: {e}", path.display());
        match std::fs::create_dir(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(failed(e)),
            _ => {}
        }
        let lock = system::lock(&path).map_err(failed)?.ok_or("a copy of it is being made already")?;
        Ok(Self { path, lock: Some(lock) })
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        // Windows does not remove what is still open.
        if cfg!(windows) {
            self.lock = None;
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Removes the work folders in the game folders of `clips` that no process
/// uses any more. One that was killed could not remove its own.
fn clear_leftovers(clips: &Path) {
    let entries = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten();
    for entry in entries(clips).flat_map(|game| entries(&game.path())) {
        let name = entry.file_name();
        let ours = name.to_str().is_some_and(|name| name.starts_with(".renver-") && name.ends_with("MB.partial"));
        if ours && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            // Taking it over fails while it is in use, and dropping it
            // removes it.
            drop(WorkDir::create(entry.path()));
        }
    }
}

/// A free name beside `clip` for its copy, which ends in `what`.
fn copy_path(clip: &Path, what: &str, kind: &str) -> PathBuf {
    let mut stem = clip.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    stem.truncate(stem.floor_char_boundary(MAX_STEM));
    free_path(clip.parent().unwrap_or(Path::new("")), &format!("{stem}_{what}"), kind)
}

/// Makes the small copy of `clip` and says so in words for the user. `None`
/// when the clip is small enough already. The clip is deleted only when the
/// settings ask for it, the finished copy is in place, and all of the clip
/// could be read.
fn compress(clip: &Path, settings: Settings, game: bool, stop: &AtomicBool) -> Result<Option<String>, String> {
    #[cfg(windows)]
    let settings = Settings { encoder: system::encoder(settings.encoder), ..settings };
    let limit = settings.limit();
    // The encoder runs in another folder.
    let clip = std::path::absolute(clip).map_err(|e| e.to_string())?;
    let source = Media::read(&clip, stop)?;
    if source.bytes <= limit {
        return Ok(None);
    }
    let work = WorkDir::create(work_path(&clip, settings.size_mb)?)?;
    let copy = work.path.join(COPY);
    let Encoded { media: made, damaged } = fitted(&clip, &source, &Sound::mix_of(source.audio_tracks), settings, game, &work, stop)?;

    // On the disk before the original can go.
    let target = put_in_place(&copy, copy_path(&clip, &format!("{}MB", settings.size_mb), "mp4"))?;
    let megabytes = format!("{:.1}", made.bytes as f64 / (1024.0 * 1024.0));
    let done = |original| Said::SmallCopy { path: target.display().to_string(), megabytes, original }.english();
    Ok(Some(if settings.keep_original {
        done(Original::Unsaid)
    } else if damaged {
        done(Original::Kept)
    } else {
        match std::fs::remove_file(&clip) {
            Ok(()) => done(Original::Deleted),
            Err(e) => format!("{}. The original could not be deleted: {e}", done(Original::Unsaid)),
        }
    }))
}

/// Moves the finished file `made` to `target`, once it is on the disk.
fn put_in_place(made: &Path, target: PathBuf) -> Result<PathBuf, String> {
    system::sync(made).and_then(|()| std::fs::rename(made, &target)).map_err(|e| format!("cannot write {}: {e}", target.display()))?;
    Ok(target)
}

/// Encodes a copy with this sound into the work folder that fits into the size
/// of `settings`.
fn fitted(clip: &Path, source: &Media, sound: &Sound, settings: Settings, game: bool, work: &WorkDir, stop: &AtomicBool) -> Result<Encoded, String> {
    let limit = settings.limit();
    if !Plan::possible(source, sound, limit) {
        return Err(format!("it is too long to fit into {} MB", settings.size_mb));
    }
    let pace = Pace { game, threads: thread_count(processor_count(), game, system::memory()) };

    let plan = Plan::new(source, sound, limit);
    let fit = |encoder: Encoder| {
        let made = encode(clip, source, sound, plan, encoder, pace, work, stop)?;
        if made.media.bytes <= limit {
            return Ok(made);
        }
        encode(clip, source, sound, plan.lowered(made.media.bytes, limit), encoder, pace, work, stop)
    };
    let mut made = fit(settings.encoder);
    // The GPU cannot decode every kind of video, and it follows a bitrate
    // less closely than the processor does.
    if settings.encoder == Encoder::Gpu && !stop.load(Ordering::Relaxed) && !matches!(&made, Ok(made) if made.media.bytes <= limit) {
        made = fit(Encoder::Cpu);
    }
    let made = made?;
    if made.media.bytes > limit {
        return Err(format!("it does not fit into {} MB", settings.size_mb));
    }
    Ok(made)
}

/// How the message about a finished copy starts. Windows tells by it that the
/// message is not a problem.
pub const SAVED: &str = "Small copy saved";

/// How much of the processor an encode may use.
#[derive(Clone, Copy)]
struct Pace {
    /// A game runs, and the encode has to stay out of its way.
    game: bool,
    threads: usize,
}

/// A finished encode.
struct Encoded {
    media: Media,
    /// Parts of the source could not be read, so the copy may lack them.
    damaged: bool,
}

/// Encodes the copy into the work folder and checks that all of the clip is
/// in it. Its size is for the caller to judge.
#[expect(clippy::too_many_arguments, reason = "each is a thing of its own")]
fn encode(clip: &Path, source: &Media, sound: &Sound, plan: Plan, encoder: Encoder, pace: Pace, work: &WorkDir, stop: &AtomicBool) -> Result<Encoded, String> {
    let mut damaged = false;
    for args in plan.runs(clip, sound, encoder, pace.threads) {
        let mut command = system::tool("ffmpeg");
        command.args(args).current_dir(&work.path);
        damaged |= run(command, pace.game, stop)?.complained;
    }
    Ok(Encoded { media: checked(&work.path.join(COPY), source, sound, stop)?, damaged })
}

/// Reads the copy at `path` and checks that it has the length of the clip and
/// the sound it was to have.
fn checked(path: &Path, source: &Media, sound: &Sound, stop: &AtomicBool) -> Result<Media, String> {
    let made = Media::read(path, stop)?;
    if (made.secs - source.secs).abs() > LENGTH_TOLERANCE {
        return Err(format!("the copy is {:.0} s long, not {:.0} s", made.secs, source.secs));
    }
    if made.sounds != sound.streams() {
        return Err("the copy lost its sound".to_string());
    }
    Ok(made)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    #[cfg(not(windows))]
    use super::system::{EFFICIENT_CORES, free_memory, idle_group, low_priority, processors};
    use super::*;

    static NEVER: AtomicBool = AtomicBool::new(false);
    const KEEP: Settings = Settings { size_mb: 1, encoder: Encoder::Cpu, keep_original: true };

    fn clip(secs: f64, height: u32, fps: f64) -> Media {
        Media { secs, bytes: 1 << 30, height, fps, audio_tracks: 2, sounds: 2 }
    }

    const fn mb(size: u64) -> u64 {
        size * 1024 * 1024
    }

    #[test]
    fn the_warning_follows_the_size() {
        assert_eq!([10, 50, 500].map(good_secs), [Some(30), Some(150), None]);
    }

    #[test]
    fn settings_come_from_the_config_only_when_it_asks_for_copies() {
        assert_eq!(Settings::of(&Config { keep_original: false, ..Config::default() }), None);
        let config = Config { compress: true, compress_size_mb: 50, compress_encoder: Encoder::Gpu, keep_original: false, ..Config::default() };
        assert_eq!(Settings::of(&config), Some(Settings { size_mb: 50, encoder: Encoder::Gpu, keep_original: false }));
    }

    #[test]
    fn the_picture_shrinks_with_the_bits_there_are() {
        assert_eq!(Plan::new(&clip(30.0, 1440, 60.0), &Sound::mix_of(2), mb(10)), Plan { video_kbps: 2560, height: 1080, fps: None });
        assert_eq!(Plan::new(&clip(120.0, 1440, 60.0), &Sound::mix_of(2), mb(10)), Plan { video_kbps: 568, height: 720, fps: None });
        assert_eq!(Plan::new(&clip(301.0, 1440, 60.0), &Sound::mix_of(2), mb(10)), Plan { video_kbps: 168, height: 480, fps: None });
        // Never larger than the clip, always even, at most 60 fps.
        assert_eq!(Plan::new(&clip(30.0, 719, 144.0), &Sound::mix_of(2), mb(10)), Plan { video_kbps: 2560, height: 718, fps: Some(60) });
        assert_eq!(Plan::new(&clip(30.0, 1080, 60.02), &Sound::mix_of(2), mb(10)).fps, None);
        // No sound leaves its share to the video.
        assert_eq!(Plan::new(&clip(30.0, 1080, 60.0), &Sound::mix_of(0), mb(10)).video_kbps, 2656);
    }

    #[test]
    fn a_second_try_aims_below_the_limit() {
        let plan = Plan { video_kbps: 2000, height: 1080, fps: None };
        assert_eq!(plan.lowered(mb(20), mb(10)).video_kbps, 950);
        assert!(plan.lowered(mb(10) + 1, mb(10)).video_kbps < 1901);
    }

    #[test]
    fn probe_output_is_read() {
        let tracks = |first: &str, second: &str| format!("codec_type=video\nheight=1440\navg_frame_rate=60/1\nTAG:handler_name=VideoHandler\ncodec_type=audio\navg_frame_rate=0/0\nTAG:handler_name={first}\ncodec_type=audio\navg_frame_rate=0/0\nTAG:handler_name={second}\nduration=30.5\n");
        let media = Media { secs: 30.5, bytes: 7, height: 1440, fps: 60.0, audio_tracks: 2, sounds: 2 };
        assert_eq!(Media::parse(&tracks("Game", "Microphone"), 7), Some(media));
        // Tracks that Renver did not write may be dubs: only one is used.
        assert_eq!(Media::parse(&tracks("SoundHandler", "Game"), 7), Some(Media { audio_tracks: 1, ..media }));
        assert_eq!(Media::parse("codec_type=audio\navg_frame_rate=0/0\nduration=30.5\n", 7), None);
        assert_eq!(Media::parse("codec_type=video\nheight=1440\navg_frame_rate=60/1\nduration=N/A\n", 7), None);
    }

    #[cfg(not(windows))]
    #[test]
    #[expect(clippy::zombie_processes, reason = "the kernel ends it, which is the test")]
    fn a_program_does_not_outlive_the_thread_that_waits_for_it() {
        let (pids, inbox) = mpsc::channel();
        // The kernel ends the child with the thread that started it.
        std::thread::spawn(move || {
            let child = low_priority(Command::new("sleep").arg("60"), false).spawn().unwrap();
            pids.send(child.id()).unwrap();
        });
        let pid = inbox.recv().unwrap();
        let state = || std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|stat| stat.rsplit(')').next().map(|rest| rest.trim().starts_with('Z')));
        for _ in 0..100 {
            if state() != Some(false) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the program still runs");
    }

    /// A folder with a clip of about 3 MB and 3 s, with one sine per
    /// frequency as its audio tracks. `None` where `ffmpeg` is missing.
    pub(super) fn folder(name: &str, tones: &[u32]) -> Option<(PathBuf, PathBuf)> {
        system::tool("ffmpeg").arg("-version").output().ok()?;
        let dir = std::env::temp_dir().join(format!("nvr-compress-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("Replay 1.mp4");
        let mut command = system::tool("ffmpeg");
        command.args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=120:d=3,noise=alls=40:allf=t"]);
        for tone in tones {
            command.args(["-f", "lavfi", "-i", &format!("sine=f={tone}:d=3")]);
        }
        for input in 0..=tones.len() {
            command.args(["-map", &input.to_string()]);
        }
        for (track, name) in Track::ALL.iter().take(tones.len()).enumerate() {
            command.args([format!("-metadata:s:a:{track}"), format!("handler_name={}", name.title())]);
        }
        let output = command.args(["-c:v", "libx264", "-preset", "ultrafast", "-threads", "2", "-b:v", "8M", "-c:a", "aac"]).arg(&clip).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(std::fs::metadata(&clip).unwrap().len() > mb(1));
        Some((dir, clip))
    }

    pub(super) fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    /// Mean loudness of `path` around a frequency, in decibels.
    pub(super) fn loudness(path: &Path, tone: u32) -> f64 {
        let output = system::tool("ffmpeg").arg("-i").arg(path).args(["-vn", "-af", &format!("bandpass=f={tone}:width_type=h:w=50,volumedetect"), "-f", "null", "-"]).output().unwrap();
        let text = String::from_utf8_lossy(&output.stderr).into_owned();
        text.split("mean_volume: ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap()
    }

    #[test]
    fn a_copy_fits_and_holds_every_audio_track() {
        let Some((dir, clip)) = folder("tracks", &[400, 1500, 6000]) else { return };
        let done = compress(&clip, KEEP, false, &NEVER).unwrap().unwrap();
        assert_eq!(names(&dir), ["Replay 1.mp4", "Replay 1_1MB.mp4"]);
        let copy = dir.join("Replay 1_1MB.mp4");
        assert!(done.contains("Replay 1_1MB.mp4") && !done.contains("original"), "{done}");
        let made = Media::read(&copy, &NEVER).unwrap();
        assert!(made.bytes <= mb(1) && made.audio_tracks == 1 && made.fps < 61.0, "{made:?}");
        for tone in [400, 1500, 6000] {
            assert!(loudness(&copy, tone) > -35.0, "{tone} Hz is at {} dB", loudness(&copy, tone));
        }
        assert!(loudness(&copy, 3000) < -40.0);
        // A clip that fits already is left alone.
        assert_eq!(compress(&copy, KEEP, false, &NEVER), Ok(None));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_original_goes_only_once_the_copy_is_there() {
        let Some((dir, clip)) = folder("discard", &[]) else { return };
        let discard = Settings { keep_original: false, ..KEEP };
        // Another process makes the same copy.
        let taken = WorkDir::create(work_path(&clip, 1).unwrap()).unwrap();
        assert_eq!(compress(&clip, discard, false, &NEVER), Err("a copy of it is being made already".to_string()));
        drop(taken);
        // A copy that cannot fit: 3 s of video at the lowest bitrate.
        let error = compress(&clip, Settings { size_mb: 0, ..discard }, false, &NEVER).unwrap_err();
        assert!(error.contains("too long to fit"), "{error}");
        assert_eq!(names(&dir), ["Replay 1.mp4"]);
        // A process that was killed left its folder behind.
        let left = work_path(&clip, 1).unwrap();
        std::fs::create_dir(&left).unwrap();
        std::fs::write(left.join(COPY), "half").unwrap();
        assert!(compress(&clip, discard, false, &NEVER).unwrap().unwrap().contains("The original is deleted"));
        assert_eq!(names(&dir), ["Replay 1_1MB.mp4"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn files_from_a_file_manager_are_copied_one_by_one_and_kept() {
        let Some((dir, clip)) = folder("menu", &[400]) else { return };
        // A kind of video that no GPU decodes, with a name like an option.
        let other = dir.join("-old [1] 100%.mkv");
        let output = system::tool("ffmpeg").args(["-v", "error", "-i"]).arg(&clip).args(["-c:v", "ffv1", "-c:a", "copy"]).arg(&other).output().unwrap();
        assert!(output.status.success());
        let said = std::cell::RefCell::new(Vec::new());
        let files = [clip.clone(), dir.join("missing.mp4"), other];
        let result = compress_files(&files, 1, Encoder::Gpu, || false, &NEVER, |text| said.borrow_mut().push(text.to_string()));
        assert_eq!(result, Err("1 of 3 files got no copy".to_string()), "{said:?}");
        assert_eq!(names(&dir), ["-old [1] 100%.mkv", "-old [1] 100%_1MB.mp4", "Replay 1.mp4", "Replay 1_1MB.mp4"]);
        assert_eq!(compress_files(&[dir.join("Replay 1_1MB.mp4")], 1, Encoder::Cpu, || false, &NEVER, |text| said.borrow_mut().push(text.to_string())), Ok(()));
        assert_eq!(said.borrow().last().unwrap(), "Replay 1_1MB.mp4 already fits into 1 MB");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_clip_that_is_damaged_inside_is_kept() {
        let Some((dir, clip)) = folder("damaged", &[400]) else { return };
        let mut bytes = std::fs::read(&clip).unwrap();
        let third = bytes.len() / 3;
        bytes[third..third + third / 2].fill(0);
        std::fs::write(&clip, bytes).unwrap();
        let done = compress(&clip, Settings { keep_original: false, ..KEEP }, false, &NEVER).unwrap().unwrap();
        assert!(done.contains("The original is kept, because parts of it could not be read"), "{done}");
        assert_eq!(names(&dir), ["Replay 1.mp4", "Replay 1_1MB.mp4"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_the_first_track_of_other_videos_is_used() {
        let Some((dir, clip)) = folder("dubs", &[400, 1500]) else { return };
        let film = dir.join("film.mp4");
        let output = system::tool("ffmpeg").args(["-v", "error", "-i"]).arg(&clip).args(["-map", "0", "-c", "copy", "-metadata:s:a", "handler_name=SoundHandler"]).arg(&film).output().unwrap();
        assert!(output.status.success());
        compress(&film, KEEP, false, &NEVER).unwrap().unwrap();
        let copy = dir.join("film_1MB.mp4");
        assert!(loudness(&copy, 400) > -35.0 && loudness(&copy, 1500) < -40.0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn names_that_are_taken_long_or_links_still_get_a_copy() {
        let Some((dir, clip)) = folder("names", &[]) else { return };
        for _ in 0..2 {
            compress(&clip, KEEP, false, &NEVER).unwrap().unwrap();
        }
        assert_eq!(names(&dir), ["Replay 1.mp4", "Replay 1_1MB.mp4", "Replay 1_1MB_2.mp4"]);
        let long = dir.join(format!("{}.mp4", "é".repeat(125)));
        std::fs::copy(&clip, &long).unwrap();
        compress(&long, KEEP, false, &NEVER).unwrap().unwrap();
        assert!(names(&dir).iter().any(|name| name.starts_with('é') && name.ends_with("é_1MB.mp4")));
        #[cfg(not(windows))]
        {
            let links = dir.join("links");
            std::fs::create_dir(&links).unwrap();
            std::os::unix::fs::symlink(&clip, links.join("link.mp4")).unwrap();
            compress(&links.join("link.mp4"), KEEP, false, &NEVER).unwrap().unwrap();
            assert_eq!(names(&links), ["link.mp4", "link_1MB.mp4"]);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_broken_clip_is_reported_and_kept() {
        let Some((dir, clip)) = folder("broken", &[]) else { return };
        let bytes = std::fs::read(&clip).unwrap();
        std::fs::write(&clip, &bytes[..bytes.len() / 2]).unwrap();
        assert!(compress(&clip, Settings { keep_original: false, ..KEEP }, false, &NEVER).is_err());
        assert_eq!(names(&dir), ["Replay 1.mp4"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A worker with its list in `dir`, and what it reports.
    fn worker(dir: &Path) -> (Compressor, mpsc::Receiver<String>) {
        let (reports, inbox) = mpsc::channel();
        (Compressor::start(dir.join("waiting"), dir.to_path_buf(), move |text| reports.send(text).unwrap()), inbox)
    }

    fn wait_for(path: &Path) {
        while !path.exists() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    const PATIENCE: Duration = Duration::from_secs(30);

    #[test]
    fn copies_wait_until_no_game_runs() {
        let Some((dir, clip)) = folder("wait", &[]) else { return };
        let (compressor, inbox) = worker(&dir);
        // Until the daemon has looked for a game, one may run.
        compressor.queue().add(clip.clone(), KEEP);
        assert!(inbox.recv_timeout(Duration::from_millis(300)).is_err());
        compressor.set_game(true);
        assert!(inbox.recv_timeout(Duration::from_millis(300)).is_err());
        assert_eq!(names(&dir), ["Replay 1.mp4", "waiting"]);
        // A game that starts during a copy ends it, and it is made later.
        let work = work_path(&clip, 1).unwrap();
        compressor.set_game(false);
        wait_for(&work);
        compressor.set_game(true);
        while work.exists() {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(inbox.recv_timeout(Duration::from_millis(300)).is_err());
        assert_eq!(names(&dir), ["Replay 1.mp4", "waiting"]);
        compressor.set_game(false);
        assert!(inbox.recv_timeout(PATIENCE).unwrap().contains("Replay 1_1MB.mp4"));
        compressor.stop();
        assert_eq!(names(&dir), ["Replay 1.mp4", "Replay 1_1MB.mp4"], "the empty list is gone");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn folders_that_a_killed_process_left_are_removed_at_the_start() {
        let clips = std::env::temp_dir().join(format!("nvr-compress-{}-sweep", std::process::id()));
        let game = clips.join("Some Game");
        let (left, used) = (game.join(".renver-1-10MB.partial"), game.join(".renver-2-10MB.partial"));
        std::fs::create_dir_all(&left).unwrap();
        std::fs::write(left.join(COPY), "half").unwrap();
        // Another process still works in this one.
        let working = WorkDir::create(used.clone()).unwrap();
        // Nothing else is touched, whatever it is called.
        let others = [game.join(".renver-notes"), game.join("renver-3-10MB.partial"), clips.join("elsewhere")];
        others.iter().for_each(|other| std::fs::create_dir(other).unwrap());
        std::fs::write(game.join(".renver-4-10MB.partial"), "a file").unwrap();
        // Windows lets only some users make a link, so a file stands in.
        #[cfg(windows)]
        std::fs::write(game.join(".renver-5-10MB.partial"), "a file").unwrap();
        #[cfg(not(windows))]
        std::os::unix::fs::symlink(clips.join("elsewhere"), game.join(".renver-5-10MB.partial")).unwrap();
        std::fs::write(game.join("Replay 1.mp4"), "clip").unwrap();

        Compressor::start(clips.join("waiting"), clips.clone(), |_| {}).stop();
        assert_eq!(names(&game), [".renver-2-10MB.partial", ".renver-4-10MB.partial", ".renver-5-10MB.partial", ".renver-notes", "Replay 1.mp4", "renver-3-10MB.partial"]);
        assert!(clips.join("elsewhere").exists());
        drop(working);
        std::fs::remove_dir_all(clips).unwrap();
    }

    #[test]
    fn the_user_can_drop_every_copy() {
        let Some((dir, clip)) = folder("drop", &[]) else { return };
        let (compressor, inbox) = worker(&dir);
        let discard = Settings { keep_original: false, ..KEEP };
        compressor.queue().add(clip.clone(), discard);
        compressor.queue().add(clip.clone(), discard);
        assert_eq!(compressor.count(), 2);
        compressor.set_game(false);
        wait_for(&work_path(&clip, 1).unwrap());
        assert_eq!(compressor.drop_all(), 2);
        // A clip that is saved right after that still gets its copy.
        let next = dir.join("Replay 2.mp4");
        std::fs::copy(&clip, &next).unwrap();
        compressor.queue().add(next, KEEP);
        assert!(inbox.recv_timeout(PATIENCE).unwrap().contains("Replay 2_1MB.mp4"));
        assert_eq!((compressor.count(), compressor.drop_all()), (0, 0));
        compressor.stop();
        assert_eq!(names(&dir), ["Replay 1.mp4", "Replay 2.mp4", "Replay 2_1MB.mp4"]);
        assert!(inbox.recv().is_err(), "nothing else is reported");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn copies_that_wait_survive_a_restart() {
        let Some((dir, clip)) = folder("stop", &[400]) else { return };
        let (compressor, inbox) = worker(&dir);
        compressor.queue().add(dir.join("deleted since.mp4"), KEEP);
        compressor.queue().add(clip.clone(), Settings { keep_original: false, ..KEEP });
        compressor.set_game(false);
        wait_for(&work_path(&clip, 1).unwrap());
        compressor.stop();
        assert_eq!(names(&dir), ["Replay 1.mp4", "waiting"]);
        assert!(inbox.recv().is_err(), "nothing is reported");

        let (compressor, inbox) = worker(&dir);
        compressor.set_game(false);
        assert!(inbox.recv_timeout(PATIENCE).unwrap().contains("The original is deleted"));
        compressor.stop();
        assert_eq!(names(&dir), ["Replay 1_1MB.mp4"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_list_of_waiting_clips_is_read_back() {
        let job = (PathBuf::from("/a b/Replay\t1.mp4"), Settings { size_mb: 50, encoder: Encoder::Gpu, keep_original: false });
        assert_eq!(parse_job(&job_line(&job)), Some(job));
        assert_eq!(parse_job("10 cpu"), None);
        assert_eq!(parse_job("ten cpu true /a.mp4"), None);
        assert_eq!(parse_job("10 tpu true /a.mp4"), None);
    }

    #[test]
    fn an_encode_gets_fewer_threads_beside_a_game_or_with_little_memory() {
        let plenty = Some(16 << 20);
        assert_eq!(thread_count(28, false, plenty), 14);
        assert_eq!(thread_count(28, true, plenty), 4);
        assert_eq!(thread_count(28, false, Some(1 << 20)), 4);
        assert_eq!(thread_count(8, false, None), 4);
        assert_eq!(thread_count(8, false, Some(1 << 20)), 2);
        assert_eq!(thread_count(1, true, None), 1);
        #[cfg(not(windows))]
        assert_eq!(free_memory("MemTotal: 8000000 kB\nMemAvailable:    1234567 kB\n"), Some(1234567));
        #[cfg(not(windows))]
        assert_eq!(free_memory(""), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn lists_of_processors_are_read() {
        assert_eq!(processors("16-19\n"), [16, 17, 18, 19]);
        assert_eq!(processors("0,2-3,8\n"), [0, 2, 3, 8]);
        assert!(processors("\n").is_empty());
    }

    #[cfg(not(windows))]
    #[test]
    fn a_setting_of_this_process_alone_is_not_handed_on() {
        let name = "NVR_TEST_OWN_SETTING";
        let removed = |command: &Command| command.get_envs().any(|(key, value)| key == name && value.is_none());
        assert!(!removed(&system::tool("ffmpeg")) && !removed(&low_priority(&Command::new("ffmpeg"), false)));
        keep_from_tools(name);
        // `ffprobe` is started as it is.
        assert!(removed(&system::tool("ffprobe")));
        // An encode is started through another program, which hands on what it gets.
        for game in [true, false] {
            assert!(removed(&low_priority(&system::tool("ffmpeg"), game)));
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn an_encode_runs_only_on_what_others_leave() {
        let own = std::fs::read_to_string("/proc/self/status").unwrap();
        let own = own.lines().find_map(|line| line.strip_prefix("Cpus_allowed_list:")).unwrap().trim().to_string();
        for game in [true, false] {
            let mut command = Command::new("sh");
            command.args(["-c", "nice; cat /sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/cpu.idle; cat /sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/cpu.max; grep Cpus_allowed_list /proc/self/status"]);
            let output = run(command, game, &NEVER).unwrap();
            let lines: Vec<&str> = output.text.lines().collect();
            assert_eq!(lines[0], "19");
            // Where there is no systemd for the user, the low priority is all.
            if idle_group() {
                assert_eq!(lines[1], "1");
                let (quota, period) = lines[2].split_once(' ').unwrap();
                assert_eq!(quota.parse::<usize>().unwrap() / period.parse::<usize>().unwrap(), half(processor_count()));
            }
            // Only a game gets the performance cores to itself.
            let efficient = std::fs::read_to_string(EFFICIENT_CORES).ok().filter(|_| game);
            assert_eq!(lines.last().unwrap().split_whitespace().last(), Some(efficient.as_deref().unwrap_or(&own).trim()));
        }
    }

    #[test]
    fn a_missing_program_is_named() {
        assert_eq!(run(Command::new("nvr-no-such-program"), false, &NEVER), Err("nvr-no-such-program is not installed".to_string()));
    }
}
