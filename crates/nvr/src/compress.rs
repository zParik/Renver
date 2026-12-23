//! Small copies of saved clips, made to fit an upload limit. The `ffmpeg`
//! program does the encoding, at the lowest priority and one clip at a time,
//! so a failed encode never touches the recording.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{File, TryLockError};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::config::{Config, Encoder, Track};

/// Part of the size that the streams may fill. The rest is for the container
/// and for an encoder that lands above its target.
const FILL: f64 = 0.95;
const AUDIO_KBPS: u32 = 96;
/// Below this an encoder cannot follow the target any more.
const MIN_VIDEO_KBPS: u32 = 50;
const MAX_HEIGHT: u32 = 1080;
const MAX_FPS: u32 = 60;
/// Most processor threads that an encode uses while a game runs or memory is
/// short.
const MAX_THREADS: usize = 4;
/// How far the length of the copy may be from that of the clip, in seconds.
const LENGTH_TOLERANCE: f64 = 1.0;
/// The longest replay buffer, in seconds.
const LONGEST_CLIP: u32 = 300;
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
    (secs < LONGEST_CLIP).then_some(secs)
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

/// Where the daemon keeps the list of waiting clips.
pub fn list_path() -> PathBuf {
    let state = std::env::var_os("XDG_STATE_HOME").filter(|dir| !dir.is_empty()).map(PathBuf::from);
    state.unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state")).join("nvr/small-copies")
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
            let partial = self.list.with_extension("partial");
            self.list.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&partial, lines)).and_then(|()| std::fs::rename(&partial, &self.list))
        };
        if let Err(error) = written {
            eprintln!("nvr: cannot write {}: {error}", self.list.display());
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
/// fails when any file got no copy it needed.
pub fn compress_files(files: &[PathBuf], size_mb: u32, encoder: Encoder, stop: &AtomicBool, report: impl Fn(&str)) -> Result<(), String> {
    let settings = Settings { size_mb, encoder, keep_original: true };
    let mut failed = 0;
    for file in files {
        let name = file.file_name().unwrap_or(file.as_os_str()).to_string_lossy();
        report(&format!("Compressing {name} to fit into {size_mb} MB"));
        // Nothing waits here, so a game may run.
        let outcome = compress(file, settings, crate::detect::running_game().is_some(), stop);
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
}

impl Media {
    fn read(path: &Path, stop: &AtomicBool) -> Result<Self, String> {
        let bytes = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?.len();
        let mut command = Command::new("ffprobe");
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
    fn new(clip: &Media, limit: u64) -> Self {
        let audio = if clip.audio_tracks > 0 { AUDIO_KBPS as f64 } else { 0.0 };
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
    fn possible(clip: &Media, limit: u64) -> bool {
        let audio = if clip.audio_tracks > 0 { AUDIO_KBPS } else { 0 };
        (audio + MIN_VIDEO_KBPS) as f64 * 1000.0 / 8.0 * clip.secs <= limit as f64
    }

    /// The plan after a copy came out at `bytes`, above `limit`.
    fn lowered(self, bytes: u64, limit: u64) -> Self {
        let video_kbps = (self.video_kbps as f64 * limit as f64 / bytes as f64 * FILL) as u32;
        Self { video_kbps: video_kbps.max(MIN_VIDEO_KBPS), ..self }
    }

    /// The `ffmpeg` arguments of each run that makes the copy.
    fn runs(&self, clip: &Path, audio_tracks: usize, encoder: Encoder, threads: usize) -> Vec<Vec<OsString>> {
        let fps = self.fps.map(|fps| format!("fps={fps},")).unwrap_or_default();
        let (height, kbps) = (self.height, self.video_kbps);
        let run = |before: &str, after: &str, audio: bool| {
            let mut args: Vec<OsString> = format!("-v error -nostdin -y {before} -i").split_whitespace().map(OsString::from).collect();
            args.push(clip.into());
            args.extend(format!("-map 0:V:0 {after}").split_whitespace().map(OsString::from));
            args.extend(if audio { audio_args(audio_tracks) } else { vec!["-an".into()] });
            args
        };
        let to_file = |mut args: Vec<OsString>| {
            args.extend(["-movflags", "+faststart", COPY].map(OsString::from));
            args
        };
        match encoder {
            Encoder::Cpu => {
                let before = format!("-threads {threads}");
                let pass = |number: u32| format!("-filter_threads 1 -vf {fps}scale=-2:{height} -c:v libx264 -preset medium -pix_fmt yuv420p -b:v {kbps}k -threads {threads} -pass {number} -passlogfile pass");
                let mut first = run(&before, &pass(1), false);
                first.extend(["-f", "null", "/dev/null"].map(OsString::from));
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

/// Puts every audio track of a clip into one, because players and Discord
/// play only the first. Each keeps its loudness, and the limiter catches the
/// sum where it would clip.
fn audio_args(tracks: usize) -> Vec<OsString> {
    let mut args: Vec<String> = match tracks {
        0 => return Vec::new(),
        1 => ["-map", "0:a:0"].map(String::from).into(),
        _ => {
            let inputs: String = (0..tracks).map(|track| format!("[0:a:{track}]")).collect();
            vec!["-filter_complex".into(), format!("{inputs}amix=inputs={tracks}:duration=longest:normalize=0,alimiter=limit=0.95:level=false[mix]"), "-map".into(), "[mix]".into()]
        }
    };
    args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), format!("{AUDIO_KBPS}k"), "-ac".into(), "2".into()]);
    args.into_iter().map(OsString::from).collect()
}

/// Lists the efficiency cores of a processor that has two kinds of cores.
const EFFICIENT_CORES: &str = "/sys/devices/cpu_atom/cpus";

/// Reads a list of processors as the kernel writes it, such as `0,2-3`.
fn processors(list: &str) -> Vec<usize> {
    let range = |part: &str| {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        Some(first.parse::<usize>().ok()?..=last.parse().ok()?)
    };
    list.trim().split(',').filter_map(range).flatten().collect()
}

/// Puts a program into a group of its own that gets only the processor time
/// that every other group leaves. A nice value alone does not do that: it
/// counts only inside a group, and systemd gives the game another one.
const IDLE_GROUP: [&str; 9] = ["systemd-run", "--user", "--scope", "--quiet", "--collect", "--no-ask-password", "--slice=-.slice", "-p", "CPUWeight=idle"];

/// Whether this system can make such a group.
fn idle_group() -> bool {
    static WORKS: OnceLock<bool> = OnceLock::new();
    *WORKS.get_or_init(|| {
        let mut group = Command::new(IDLE_GROUP[0]);
        group.args(&IDLE_GROUP[1..]).arg("true").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        group.status().is_ok_and(|status| status.success())
    })
}

fn processor_count() -> usize {
    std::thread::available_parallelism().map_or(1, |count| count.get())
}

/// The part of the processors that an encode may keep busy, so that the
/// computer stays quick however many clips wait.
fn half(processors: usize) -> usize {
    (processors / 2).max(1)
}

/// Reads the memory in KiB that programs can still get from `/proc/meminfo`.
fn free_memory(text: &str) -> Option<u64> {
    text.lines().find_map(|line| line.strip_prefix("MemAvailable:"))?.split_whitespace().next()?.parse().ok()
}

/// How many threads an encode uses, with `memory` KiB free.
fn thread_count(processors: usize, game: bool, memory: Option<u64>) -> usize {
    if game || memory.is_some_and(|free| free < LITTLE_MEMORY) { (processors / 4).clamp(1, MAX_THREADS) } else { half(processors) }
}

/// `command` behind everything else that wants the processor, and during a
/// `game` also off the performance cores, if there are others. It ends with the thread that starts it, even when this process is killed.
fn low_priority(command: &Command, game: bool) -> Command {
    let mut nice = if idle_group() {
        let mut group = Command::new(IDLE_GROUP[0]);
        group.args(&IDLE_GROUP[1..]).args(["-p", &format!("CPUQuota={}%", half(processor_count()) * 100), "nice"]);
        group
    } else {
        Command::new("nice")
    };
    nice.args(["-n", "19"]).arg(command.get_program()).args(command.get_args());
    if let Some(dir) = command.get_current_dir() {
        nice.current_dir(dir);
    }
    // In a process group of its own, Ctrl+C in a terminal reaches only the
    // daemon, which then ends the program itself.
    nice.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    // SAFETY: an all-zero set is an empty one, and `CPU_SET` checks its bounds.
    let cores = game.then(|| std::fs::read_to_string(EFFICIENT_CORES).ok()).flatten().map(|list| processors(&list)).filter(|cores| !cores.is_empty()).map(|cores| unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        cores.into_iter().filter(|core| *core < libc::CPU_SETSIZE as usize).for_each(|core| libc::CPU_SET(core, &mut set));
        set
    });
    // SAFETY: both calls are async-signal-safe and only read `cores`.
    unsafe {
        nice.pre_exec(move || {
            if let Some(cores) = &cores {
                // Without it the encode is only less considerate.
                libc::sched_setaffinity(0, size_of::<libc::cpu_set_t>(), cores);
            }
            match libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            }
        })
    };
    nice
}

/// What a program printed.
#[derive(Debug, PartialEq)]
struct Output {
    text: String,
    /// It also reported errors, although it went on to the end.
    complained: bool,
}

/// Runs a program at the lowest priority. Ends it when `stop` is set.
fn run(command: Command, game: bool, stop: &AtomicBool) -> Result<Output, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = low_priority(&command, game).spawn().map_err(|e| format!("cannot start {program}: {e}"))?;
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
        Some(0) => Ok(Output { text: output, complained: !errors.trim().is_empty() }),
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
    _lock: File,
}

/// Where the work folder for a copy of `clip` is. The name is short and the
/// same on each try, whatever the clip is called.
fn work_path(clip: &Path, size_mb: u32) -> Result<PathBuf, String> {
    let id = std::fs::metadata(clip).map_err(|e| e.to_string())?.ino();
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
        let lock = File::open(&path).map_err(failed)?;
        let busy = || "a copy of it is being made already".to_string();
        lock.try_lock().map_err(|e| match e {
            TryLockError::WouldBlock => busy(),
            TryLockError::Error(e) => failed(e),
        })?;
        // The process that had the lock may have removed the folder since.
        let opened = lock.metadata().map_err(failed)?.ino();
        if std::fs::symlink_metadata(&path).map_or(true, |now| now.ino() != opened) {
            return Err(busy());
        }
        Ok(Self { path, _lock: lock })
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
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

/// A free name beside `clip` for its copy.
fn copy_path(clip: &Path, size_mb: u32) -> PathBuf {
    let mut stem = clip.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    stem.truncate(stem.floor_char_boundary(MAX_STEM));
    let name = format!("{stem}_{size_mb}MB");
    let numbered = (2..).map(|number| format!("{name}_{number}.mp4"));
    std::iter::once(format!("{name}.mp4")).chain(numbered).map(|name| clip.with_file_name(name)).find(|path| !path.exists()).unwrap()
}

/// Makes the small copy of `clip` and says so in words for the user. `None`
/// when the clip is small enough already. The clip is deleted only when the
/// settings ask for it, the finished copy is in place, and all of the clip
/// could be read.
fn compress(clip: &Path, settings: Settings, game: bool, stop: &AtomicBool) -> Result<Option<String>, String> {
    let limit = settings.limit();
    // The encoder runs in another folder.
    let clip = std::path::absolute(clip).map_err(|e| e.to_string())?;
    let source = Media::read(&clip, stop)?;
    if source.bytes <= limit {
        return Ok(None);
    }
    if !Plan::possible(&source, limit) {
        return Err(format!("it is too long to fit into {} MB", settings.size_mb));
    }
    let work = WorkDir::create(work_path(&clip, settings.size_mb)?)?;
    let copy = work.path.join(COPY);
    let memory = std::fs::read_to_string("/proc/meminfo").ok().and_then(|text| free_memory(&text));
    let pace = Pace { game, threads: thread_count(processor_count(), game, memory) };

    let plan = Plan::new(&source, limit);
    let fit = |encoder: Encoder| {
        let made = encode(&clip, &source, plan, encoder, pace, &work, stop)?;
        if made.media.bytes <= limit {
            return Ok(made);
        }
        encode(&clip, &source, plan.lowered(made.media.bytes, limit), encoder, pace, &work, stop)
    };
    let mut made = fit(settings.encoder);
    // The GPU cannot decode every kind of video, and it follows a bitrate
    // less closely than the processor does.
    if settings.encoder == Encoder::Gpu && !stop.load(Ordering::Relaxed) && !matches!(&made, Ok(made) if made.media.bytes <= limit) {
        made = fit(Encoder::Cpu);
    }
    let Encoded { media: made, damaged } = made?;
    if made.bytes > limit {
        return Err(format!("it does not fit into {} MB", settings.size_mb));
    }

    // On the disk before the original can go.
    let target = copy_path(&clip, settings.size_mb);
    File::open(&copy).and_then(|file| file.sync_all()).and_then(|()| std::fs::rename(&copy, &target)).map_err(|e| format!("cannot write {}: {e}", target.display()))?;
    let mut done = format!("Small copy saved: {} ({:.1} MB)", target.display(), made.bytes as f64 / (1024.0 * 1024.0));
    if !settings.keep_original && damaged {
        done += ". The original is kept, because parts of it could not be read.";
    } else if !settings.keep_original {
        done += &match std::fs::remove_file(&clip) {
            Ok(()) => ". The original is deleted.".to_string(),
            Err(e) => format!(". The original could not be deleted: {e}"),
        };
    }
    Ok(Some(done))
}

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
fn encode(clip: &Path, source: &Media, plan: Plan, encoder: Encoder, pace: Pace, work: &WorkDir, stop: &AtomicBool) -> Result<Encoded, String> {
    let mut damaged = false;
    for args in plan.runs(clip, source.audio_tracks, encoder, pace.threads) {
        let mut command = Command::new("ffmpeg");
        command.args(args).current_dir(&work.path);
        damaged |= run(command, pace.game, stop)?.complained;
    }
    let made = Media::read(&work.path.join(COPY), stop)?;
    if (made.secs - source.secs).abs() > LENGTH_TOLERANCE {
        return Err(format!("the copy is {:.0} s long, not {:.0} s", made.secs, source.secs));
    }
    if made.audio_tracks != source.audio_tracks.min(1) {
        return Err("the copy lost its sound".to_string());
    }
    Ok(Encoded { media: made, damaged })
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    static NEVER: AtomicBool = AtomicBool::new(false);
    const KEEP: Settings = Settings { size_mb: 1, encoder: Encoder::Cpu, keep_original: true };

    fn clip(secs: f64, height: u32, fps: f64) -> Media {
        Media { secs, bytes: 1 << 30, height, fps, audio_tracks: 2 }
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
        assert_eq!(Plan::new(&clip(30.0, 1440, 60.0), mb(10)), Plan { video_kbps: 2560, height: 1080, fps: None });
        assert_eq!(Plan::new(&clip(120.0, 1440, 60.0), mb(10)), Plan { video_kbps: 568, height: 720, fps: None });
        assert_eq!(Plan::new(&clip(301.0, 1440, 60.0), mb(10)), Plan { video_kbps: 168, height: 480, fps: None });
        // Never larger than the clip, always even, at most 60 fps.
        assert_eq!(Plan::new(&clip(30.0, 719, 144.0), mb(10)), Plan { video_kbps: 2560, height: 718, fps: Some(60) });
        assert_eq!(Plan::new(&clip(30.0, 1080, 60.02), mb(10)).fps, None);
        // No sound leaves its share to the video.
        assert_eq!(Plan::new(&Media { audio_tracks: 0, ..clip(30.0, 1080, 60.0) }, mb(10)).video_kbps, 2656);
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
        let media = Media { secs: 30.5, bytes: 7, height: 1440, fps: 60.0, audio_tracks: 2 };
        assert_eq!(Media::parse(&tracks("Game", "Microphone"), 7), Some(media));
        // Tracks that Renver did not write may be dubs: only one is used.
        assert_eq!(Media::parse(&tracks("SoundHandler", "Game"), 7), Some(Media { audio_tracks: 1, ..media }));
        assert_eq!(Media::parse("codec_type=audio\navg_frame_rate=0/0\nduration=30.5\n", 7), None);
        assert_eq!(Media::parse("codec_type=video\nheight=1440\navg_frame_rate=60/1\nduration=N/A\n", 7), None);
    }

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
    fn folder(name: &str, tones: &[u32]) -> Option<(PathBuf, PathBuf)> {
        Command::new("ffmpeg").arg("-version").output().ok()?;
        let dir = std::env::temp_dir().join(format!("nvr-compress-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("Replay 1.mp4");
        let mut command = Command::new("ffmpeg");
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

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    /// Mean loudness of `path` around a frequency, in decibels.
    fn loudness(path: &Path, tone: u32) -> f64 {
        let output = Command::new("ffmpeg").arg("-i").arg(path).args(["-vn", "-af", &format!("bandpass=f={tone}:width_type=h:w=50,volumedetect"), "-f", "null", "-"]).output().unwrap();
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
        let output = Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(&clip).args(["-c:v", "ffv1", "-c:a", "copy"]).arg(&other).output().unwrap();
        assert!(output.status.success());
        let said = std::cell::RefCell::new(Vec::new());
        let files = [clip.clone(), dir.join("missing.mp4"), other];
        let result = compress_files(&files, 1, Encoder::Gpu, &NEVER, |text| said.borrow_mut().push(text.to_string()));
        assert_eq!(result, Err("1 of 3 files got no copy".to_string()), "{said:?}");
        assert_eq!(names(&dir), ["-old [1] 100%.mkv", "-old [1] 100%_1MB.mp4", "Replay 1.mp4", "Replay 1_1MB.mp4"]);
        assert_eq!(compress_files(&[dir.join("Replay 1_1MB.mp4")], 1, Encoder::Cpu, &NEVER, |text| said.borrow_mut().push(text.to_string())), Ok(()));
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
        let output = Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(&clip).args(["-map", "0", "-c", "copy", "-metadata:s:a", "handler_name=SoundHandler"]).arg(&film).output().unwrap();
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
        let links = dir.join("links");
        std::fs::create_dir(&links).unwrap();
        std::os::unix::fs::symlink(&clip, links.join("link.mp4")).unwrap();
        compress(&links.join("link.mp4"), KEEP, false, &NEVER).unwrap().unwrap();
        assert_eq!(names(&links), ["link.mp4", "link_1MB.mp4"]);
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
        assert_eq!(free_memory("MemTotal: 8000000 kB\nMemAvailable:    1234567 kB\n"), Some(1234567));
        assert_eq!(free_memory(""), None);
    }

    #[test]
    fn lists_of_processors_are_read() {
        assert_eq!(processors("16-19\n"), [16, 17, 18, 19]);
        assert_eq!(processors("0,2-3,8\n"), [0, 2, 3, 8]);
        assert!(processors("\n").is_empty());
    }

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
