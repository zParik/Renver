//! The video thread: captures the game's window or a whole display, encodes it and pushes the
//! packets into the replay buffer.

use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Once};
use std::time::Duration;

use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use crate::capture::{Capture, Subject};
use crate::config::Config;
use crate::encode::Encoder;
use crate::gpu::Gpu;
use crate::inputs;
use crate::processes;
use crate::{displays, log};
use crate::mux::CodecParams;
use crate::recorder::{Shared, Wanted};
use crate::ring::Packet;
use crate::scale::{Scaler, clip_size};
use crate::screenshot::Reading;
use crate::size::video_size;
use crate::window::choose;
use nvr_core::still::Still;

/// How often the game's windows are looked through.
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// How long a game in the foreground may show the same picture.
const STILL_FOR: Duration = Duration::from_secs(10);

/// No frame takes this long, so the computer slept.
const LONGEST_GAP_SECS: i64 = 5;

/// How often late frames are logged, at most.
const REPORT_EVERY: Duration = Duration::from_secs(60);

/// What helps against exclusive fullscreen, the usual reason for no picture.
pub(crate) const BORDERLESS: &str = "Set the game to borderless mode, so that Renver can record it.";

/// What to tell the player about a game that gives no new pictures. `captured`
/// tells whether it ever gave one, and `fullscreen` whether its window covers
/// the monitor. A smaller one cannot be in exclusive fullscreen, so there a
/// still picture only means that nothing moves.
pub(crate) fn hint(captured: bool, fullscreen: bool) -> Option<&'static str> {
    match captured {
        true => fullscreen.then_some("The game's picture stands still. Set the game to borderless mode, so that Renver can record it."),
        false => Some("Renver gets no picture from the game. Set the game to borderless mode, so that Renver can record it."),
    }
}

/// What a clip needs to know about the video.
pub struct VideoInfo {
    pub params: CodecParams,
    pub fps: u32,
    pub size: (u32, u32),
}

/// What is wrong with the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alert {
    /// The game has the focus but its picture does not change. In exclusive
    /// fullscreen, Windows may have none to give.
    Frozen,
}

/// Watches whether the game still delivers pictures.
#[derive(Default)]
pub struct Health {
    /// Since when the picture stands still with the game in the foreground.
    /// `None` before the first frame, which can come late.
    still_since: Option<Duration>,
    reported: bool,
}

impl Health {
    /// Takes note of one frame. An alert comes once for each time the picture
    /// stops.
    pub fn on_tick(&mut self, now: Duration, new_picture: bool, focused: bool) -> Option<Alert> {
        if new_picture {
            self.reported = false;
        }
        if new_picture || !focused {
            self.still_since = None;
        }
        let since = *self.still_since.get_or_insert(now);
        if self.reported || now.saturating_sub(since) < STILL_FOR {
            return None;
        }
        self.reported = true;
        Some(Alert::Frozen)
    }
}

/// The number of the frame that is due at `elapsed`.
fn tick_at(elapsed: Duration, fps: u32) -> i64 {
    (elapsed.as_nanos() * u128::from(fps) / 1_000_000_000) as i64
}

/// When frame `tick` is due. Rounded up: a thread that wakes a nanosecond early
/// would find nothing to do.
fn due(tick: i64, fps: u32) -> Duration {
    Duration::from_nanos((tick as u64 * 1_000_000_000).div_ceil(u64::from(fps)))
}

/// Counts the frames, and those left out because the thread was late.
#[derive(Default)]
struct Pace {
    /// Number of the last frame.
    last: Option<i64>,
    encoded: i64,
    /// Frames without a new picture that were spared.
    spared: i64,
    late: i64,
    /// How many of `late` have been reported, and when.
    reported: i64,
    reported_at: Duration,
}

impl Pace {
    /// Takes note of one frame, `spared` or encoded. Returns how many were left out since
    /// the last report, when it is time for another.
    fn on_frame(&mut self, tick: i64, spared: bool, now: Duration) -> Option<i64> {
        self.late += self.last.map_or(0, |last| tick - last - 1);
        self.last = Some(tick);
        *if spared { &mut self.spared } else { &mut self.encoded } += 1;
        let new = self.late - self.reported;
        if new == 0 || now.saturating_sub(self.reported_at) < REPORT_EVERY {
            return None;
        }
        (self.reported, self.reported_at) = (self.late, now);
        Some(new)
    }
}

/// Whether the process `pid` belongs to the game. 0 stands for none.
fn in_game(pid: u32, game: &[u32]) -> bool {
    pid != 0 && game.contains(&pid)
}

/// Whether the computer slept between two frames with these numbers.
pub fn slept(previous: i64, tick: i64, fps: u32) -> bool {
    tick - previous > LONGEST_GAP_SECS * i64::from(fps)
}

/// The frame rate of the clip: the `wanted` one, or that of the monitor if it
/// is lower. Windows rounds down, 59.94 Hz to 59 for example, and says 0 or 1
/// when it does not know the rate.
pub fn capped_fps(wanted: u32, refresh: u32) -> u32 {
    if refresh <= 1 || refresh + 1 == wanted { wanted } else { wanted.min(refresh) }
}

/// WinRT on this thread, multithreaded, until dropped.
pub(crate) struct Apartment;

impl Apartment {
    pub(crate) fn enter() -> Result<Self, String> {
        // The `windows` crate keeps the WinRT factories it has used. Without
        // this they would go with the last such thread, and the next recording
        // would call into nothing.
        static KEEP: Once = Once::new();
        // SAFETY: never taken back, so there is no order to keep. Should it
        // fail, the next line does as well.
        KEEP.call_once(|| drop(unsafe { CoIncrementMTAUsage() }));
        // SAFETY: undone in the drop, on the same thread.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|error| format!("cannot start the Windows Runtime: {error}"))?;
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: initialised in `enter`. What came from WinRT is gone by now.
        unsafe { RoUninitialize() }
    }
}

/// A texture, and how much of it the picture covers.
type Picture = (ID3D11Texture2D, (u32, u32));

/// What is recorded at the moment.
struct Source<'a> {
    gpu: &'a Gpu,
    shared: &'a Shared,
    fps: u32,
    capture: Option<Capture>,
    /// The name of the display that is recorded as a whole. Without one, the
    /// first that is captured gives its name, so that no other follows it.
    display: Option<String>,
    /// What could not be captured, each of which is logged once.
    failed: Vec<Subject>,
    /// Set when the last picture must not be shown any more.
    outdated: bool,
    /// Whether the log says that the display is missing.
    missing: bool,
}

impl Source<'_> {
    /// Looks for the game's window and captures it, if it is not the one
    /// already captured. Only a lost graphics device is an error.
    fn look(&mut self) -> Result<(), String> {
        if let Some(gone) = self.capture.as_ref().filter(|capture| capture.closed()) {
            log!("{} is gone", if matches!(gone.subject(), Subject::Window(_)) { "the game's window" } else { "the display" });
            self.end();
        }
        let on_display = matches!(self.capture.as_ref().map(Capture::subject), Some(Subject::Display(_)));
        if self.shared.whole.load(Ordering::Relaxed) {
            return if on_display { Ok(()) } else { self.look_at_display() };
        }
        // The display must not stay in the picture of a recording of a game.
        if on_display {
            self.end();
            self.outdated = true;
        }
        let target = self.shared.target.lock().unwrap().clone();
        let windows = processes::windows();
        // One that is minimised stays as it was.
        let captured = self.shared.window.load(Ordering::Relaxed);
        if let Some(window) = windows.iter().find(|window| window.id == captured) {
            self.shared.fullscreen.store(window.fullscreen, Ordering::Relaxed);
        }
        // A minimised game has none. Its capture stays, for when it is back.
        let Some(window) = choose(&windows, |pid| target.contains(&pid)) else { return Ok(()) };
        if self.capture.is_some() && self.shared.window.load(Ordering::Relaxed) == window.id {
            return Ok(());
        }
        let subject = Subject::Window(window.id);
        match Capture::start(self.gpu, subject, self.fps) {
            Ok(capture) => {
                let place = if window.fullscreen { "fullscreen" } else { "not fullscreen" };
                log!("recording window {:#x}, {}x{}, {place}", window.id, window.width, window.height);
                self.capture = Some(capture);
                self.shared.window.store(window.id, Ordering::Relaxed);
                self.shared.fullscreen.store(window.fullscreen, Ordering::Relaxed);
                Ok(())
            }
            Err(error) => self.failure(subject, error),
        }
    }

    /// Captures the display. While it is missing, the last picture stays.
    fn look_at_display(&mut self) -> Result<(), String> {
        let found = match displays::pick(self.display.as_deref()) {
            Ok(found) => found,
            Err(error) => {
                if !std::mem::replace(&mut self.missing, true) {
                    log!("{error}");
                }
                return Ok(());
            }
        };
        self.missing = false;
        self.end();
        let subject = Subject::Display(found.monitor);
        match Capture::start(self.gpu, subject, self.fps) {
            Ok(capture) => {
                log!("recording the display {}, {}x{}", found.display.label, found.size.0, found.size.1);
                self.capture = Some(capture);
                self.display = Some(found.display.name);
                self.shared.fullscreen.store(false, Ordering::Relaxed);
                Ok(())
            }
            Err(error) => self.failure(subject, error),
        }
    }

    /// The next picture, if there is one. Only a lost graphics device is an
    /// error: any other failure ends the capture, and `look` starts another.
    fn latest(&mut self) -> Result<Option<Picture>, String> {
        match self.capture.as_mut().map_or(Ok(None), Capture::latest) {
            Ok(picture) => Ok(picture),
            Err(error) => {
                let subject = self.capture.as_ref().map(Capture::subject);
                self.end();
                subject.map_or(Ok(()), |subject| self.failure(subject, error)).map(|()| None)
            }
        }
    }

    fn end(&mut self) {
        self.capture = None;
        self.shared.window.store(0, Ordering::Relaxed);
    }

    fn failure(&mut self, subject: Subject, error: String) -> Result<(), String> {
        if lost(self.gpu).is_some() {
            return Err(error);
        }
        if !self.failed.contains(&subject) {
            self.failed.push(subject);
            log!("{subject:x?}: {error}");
        }
        Ok(())
    }

    /// Whether the player is in the game. Any window of it counts, not only the
    /// captured one: the game may have opened another that cannot be captured.
    /// Never so while a display is recorded, which may well stand still.
    fn focused(&self) -> bool {
        // SAFETY: takes no arguments.
        !self.shared.whole.load(Ordering::Relaxed) && in_game(processes::owner(unsafe { GetForegroundWindow() }), &self.shared.target.lock().unwrap())
    }
}

/// Why the graphics device is gone, if it is.
fn lost(gpu: &Gpu) -> Option<windows::core::Error> {
    // SAFETY: the device is alive.
    unsafe { gpu.device.GetDeviceRemovedReason() }.err()
}

type Ready = Option<Sender<Result<VideoInfo, String>>>;

/// Runs until `shared.stop` is set or the recording fails, and leaves it set.
/// Reports through `ready` once, as soon as recording works or has failed to
/// start.
pub fn run(config: Config, shared: Arc<Shared>, tell: Arc<dyn Fn(&str) + Send + Sync>, ready: Sender<Result<VideoInfo, String>>) {
    let mut ready = Some(ready);
    let result = record(&config, &shared, &*tell, &mut ready);
    match &result {
        Ok(()) => log!("the recording was stopped"),
        Err(error) => log!("the recording ended: {error}"),
    }
    shared.stop.store(true, Ordering::Relaxed);
    if let (Err(error), Some(ready)) = (result, ready) {
        let _ = ready.send(Err(error));
    }
}

fn record(config: &Config, shared: &Shared, tell: &dyn Fn(&str), ready: &mut Ready) -> Result<(), String> {
    // First, so that it is dropped last.
    let _apartment = Apartment::enter()?;
    // Else Windows gives the sizes of windows and monitors in scaled pixels.
    // SAFETY: concerns this thread only, which ends with the recording.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let gpu = Gpu::open()?;
    record_on(&gpu, config, shared, tell, ready).map_err(|error| match lost(&gpu) {
        Some(reason) => {
            shared.restart_now.store(true, Ordering::Relaxed);
            format!("the graphics device was lost ({reason}): {error}")
        }
        None => error,
    })
}

fn record_on(gpu: &Gpu, config: &Config, shared: &Shared, tell: &dyn Fn(&str), ready: &mut Ready) -> Result<(), String> {
    // The clip takes the size of the recorded display, or of the one the game's
    // window is on now, and keeps it: a new size would start the encoder over
    // and empty the buffer.
    let target = shared.target.lock().unwrap().clone();
    let whole = shared.whole.load(Ordering::Relaxed);
    let window = choose(&processes::windows(), |pid| target.contains(&pid)).filter(|_| !whole).map(|window| window.id);
    let (monitor, refresh) = match window {
        Some(window) => displays::of_window(window)?,
        None => displays::pick(config.monitor.as_deref().filter(|_| whole)).map(|found| (found.size, found.refresh))?,
    };
    let size = clip_size(video_size(monitor, gpu.integrated), &config.codec);
    let fps = capped_fps(config.fps, refresh);
    let encoder = Encoder::new(gpu, config, size, fps)?;
    let scaler = Scaler::new(gpu, size)?;
    let params = encoder.params()?;
    log!("recording on {}, driver {}: {}x{} at {fps} FPS in {}", gpu.name, gpu.driver, size.0, size.1, config.codec);
    if let Some(ready) = ready.take() {
        let _ = ready.send(Ok(VideoInfo { params, fps, size }));
    }

    let source = Source { gpu, shared, fps, capture: None, display: config.monitor.clone(), failed: Vec::new(), outdated: false, missing: false };
    let mut pace = Pace::default();
    let result = record_frames(source, encoder, scaler, tell, &mut pace);
    log!("{} frames encoded, {} left out because they were late, {} because nothing changed", pace.encoded, pace.late, pace.spared);
    result
}

/// Leaves word for the panel why there is no input overlay, if there is none.
fn note_problem(shared: &Shared, problem: Option<String>) {
    let mut told = shared.input_problem.lock().unwrap();
    if *told != problem {
        if let Some(problem) = &problem {
            log!("no input overlay: {problem}");
        }
        *told = problem;
    }
}

/// Gives `picture` to everybody who waits for it. Somebody who has given up
/// does not mind.
fn hand_out(wanted: &[Wanted], picture: Result<nvr_core::png::Picture, String>) {
    let picture = picture.map(Arc::new);
    wanted.iter().for_each(|one| drop(one.send(picture.clone())));
}

/// Records until `stop` is set or something fails.
fn record_frames(mut source: Source, mut encoder: Encoder, mut scaler: Scaler, tell: &dyn Fn(&str), pace: &mut Pace) -> Result<(), String> {
    let (shared, fps) = (source.shared, source.fps);
    let mut health = Health::default();
    let mut inputs = nvr_core::inputs::Overlay::new(scaler.size.0, scaler.size.1);
    let mut told = false;
    // Graphics that are a part of the processor do nothing twice, as the game
    // needs them. Others keep a steady frame rate while the picture moves.
    let mut still = Still::new(fps, source.gpu.integrated);
    let mut next_look = Duration::ZERO;
    let mut picture: Option<Picture> = None;
    // Screenshots that the card still copies, and who waits for them.
    let mut readings: Vec<(Reading, Vec<Wanted>)> = Vec::new();
    while !shared.stop.load(Ordering::Relaxed) {
        // Frame numbers follow the clock, so a late frame leaves a gap in the
        // timestamps and the video stays in sync with real time.
        let elapsed = shared.start.elapsed();
        let tick = tick_at(elapsed, fps);
        // Opening an encoder can take long, so the first frame has no past.
        if let Some(last) = pace.last {
            if tick <= last {
                std::thread::sleep(due(last + 1, fps).saturating_sub(elapsed));
                continue;
            }
            if slept(last, tick, fps) {
                shared.restart_now.store(true, Ordering::Relaxed);
                return Err(format!("no frame for {} s, the computer slept", (tick - last) / i64::from(fps)));
            }
        }

        if elapsed >= next_look {
            source.look()?;
            next_look = elapsed + LOOK_EVERY;
            if std::mem::take(&mut source.outdated) {
                picture = None;
            }
        }
        let new = source.latest()?;
        let is_new = new.is_some();
        // Without a new picture the last one is encoded again.
        picture = new.or(picture);
        readings.retain(|(reading, wanted)| {
            let Some(done) = reading.done() else { return true };
            hand_out(wanted, done);
            false
        });
        let wanted = std::mem::take(&mut *shared.wanted.lock().unwrap());
        if !wanted.is_empty() {
            // The keys are only drawn into the frames of the video.
            match picture.as_ref().ok_or("there is no picture of it yet".to_string()).and_then(|(texture, content)| Reading::start(source.gpu, texture, *content)) {
                Ok(reading) => readings.push((reading, wanted)),
                Err(why) => hand_out(&wanted, Err(why)),
            }
        }
        // Nothing here fails the frame: a clip without the keys beats none.
        let overlay = shared.input_overlay.lock().unwrap().clone();
        // Without a picture of the game there is nothing to read keys for.
        let overlay = overlay.filter(|_| picture.is_some());
        let mut problem = inputs.follow(overlay.as_ref(), |wanted| inputs::Reader::start(shared.target.clone(), wanted));
        let mut shown = None;
        if overlay.as_ref().is_some_and(|overlay| overlay.own_track) {
            shown = inputs.shown(None);
            scaler.forget_failure();
        } else if let Some(overlay) = overlay {
            inputs.draw(&mut scaler, overlay.position, overlay.colors, None);
            problem = problem.or_else(|| scaler.problem.clone());
        } else {
            scaler.forget_failure();
        }
        note_problem(shared, problem);
        let spared = still.spares(tick, is_new || scaler.relaid);
        shared.ring.lock().unwrap().push_inputs(tick * 1_000_000 / i64::from(fps), shown);
        if !spared {
            encoder.encode(
                tick,
                |frame| match &picture {
                    Some((texture, content)) => scaler.draw(Some(texture), *content, frame),
                    None => scaler.draw(None, (0, 0), frame),
                },
                |pts, key, data| {
                    let packet = Packet { time_us: pts * 1_000_000 / i64::from(fps), pts, duration: 1, key, data: Arc::from(data) };
                    shared.ring.lock().unwrap().push_video(packet);
                },
            )?;
        }
        if let Some(late) = pace.on_frame(tick, spared, elapsed) {
            log!("{late} frames left out because they were late");
        }
        if is_new {
            shared.has_picture.store(true, Ordering::Relaxed);
            shared.frozen.store(false, Ordering::Relaxed);
        }
        if let Some(Alert::Frozen) = health.on_tick(elapsed, is_new, source.focused()) {
            log!("no new picture from the game, {}", if picture.is_some() { "the last one stands still" } else { "and none before" });
            shared.frozen.store(true, Ordering::Relaxed);
        }
        // Looked at again and again, because an idle window can become a
        // fullscreen one that gives no pictures.
        if !told
            && shared.frozen.load(Ordering::Relaxed)
            && let Some(hint) = hint(picture.is_some(), shared.fullscreen.load(Ordering::Relaxed))
        {
            told = true;
            tell(hint);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Alert, BORDERLESS, Health, Pace, capped_fps, due, hint, in_game, slept, tick_at};

    #[test]
    fn a_picture_that_never_came_does_not_stand_still() {
        let still = hint(true, true).unwrap();
        assert!(still.contains("stands still") && still.ends_with(BORDERLESS));
        for fullscreen in [false, true] {
            let none = hint(false, fullscreen).unwrap();
            assert!(!none.contains("still") && none.ends_with(BORDERLESS));
        }
    }

    #[test]
    fn a_window_that_does_not_cover_its_monitor_may_stand_still() {
        assert_eq!(hint(true, false), None);
    }

    #[test]
    fn a_still_picture_is_reported_once_and_only_with_focus() {
        let mut health = Health::default();
        let secs = Duration::from_secs;
        assert_eq!(health.on_tick(secs(0), true, true), None);
        assert_eq!(health.on_tick(secs(9), false, true), None);
        assert_eq!(health.on_tick(secs(10), false, true), Some(Alert::Frozen));
        assert_eq!(health.on_tick(secs(30), false, true), None);
        assert_eq!(health.on_tick(secs(31), true, true), None);
        // In the background the ten seconds do not run.
        assert_eq!(health.on_tick(secs(60), false, false), None);
        assert_eq!(health.on_tick(secs(65), false, true), None);
    }

    #[test]
    fn a_picture_that_stops_again_is_reported_again() {
        let mut health = Health::default();
        let secs = Duration::from_secs;
        assert_eq!(health.on_tick(secs(0), true, true), None);
        assert_eq!(health.on_tick(secs(10), false, true), Some(Alert::Frozen));
        assert_eq!(health.on_tick(secs(20), true, true), None);
        assert_eq!(health.on_tick(secs(30), false, true), Some(Alert::Frozen));
    }

    #[test]
    fn a_slow_start_is_not_a_still_picture() {
        let mut health = Health::default();
        let secs = Duration::from_secs;
        assert_eq!(health.on_tick(secs(12), false, true), None);
        assert_eq!(health.on_tick(secs(21), false, true), None);
        assert_eq!(health.on_tick(secs(22), false, true), Some(Alert::Frozen));
    }

    #[test]
    fn the_game_has_the_focus_in_any_of_its_windows() {
        assert!(in_game(7, &[5, 7]));
        assert!(!in_game(8, &[5, 7]));
        assert!(!in_game(7, &[]));
        // Windows says 0 when no window has the focus.
        assert!(!in_game(0, &[0, 5]));
    }

    #[test]
    fn a_thread_woken_for_a_frame_finds_it_due() {
        for fps in [24, 30, 59, 60, 120, 144, 240] {
            // The first frames, and some after a day.
            let day = 24 * 3600 * i64::from(fps);
            for tick in (1..1000).chain(day..day + 1000) {
                let woken = due(tick, fps);
                assert_eq!(tick_at(woken, fps), tick, "{fps} FPS");
                assert_eq!(tick_at(woken - Duration::from_nanos(1), fps), tick - 1, "{fps} FPS");
            }
        }
    }

    #[test]
    fn late_frames_are_counted_and_reported_once_a_minute() {
        let mut pace = Pace::default();
        let secs = Duration::from_secs;
        // The first frame comes when the encoder is open, which is not late.
        assert_eq!(pace.on_frame(100, false, secs(1)), None);
        assert_eq!(pace.on_frame(101, false, secs(2)), None);
        assert_eq!(pace.on_frame(104, false, secs(3)), None);
        assert_eq!(pace.on_frame(105, false, secs(60)), Some(2));
        assert_eq!(pace.on_frame(107, false, secs(61)), None);
        assert_eq!(pace.on_frame(108, false, secs(119)), None);
        assert_eq!(pace.on_frame(110, false, secs(120)), Some(2));
        // Nothing to report without new ones.
        assert_eq!(pace.on_frame(111, false, secs(200)), None);
        assert_eq!((pace.encoded, pace.late), (8, 4));
    }

    #[test]
    fn a_gap_of_more_than_five_seconds_means_the_computer_slept() {
        assert!(!slept(100, 160, 60));
        assert!(slept(100, 100 + 301, 60));
    }

    #[test]
    fn fps_follows_the_monitor_and_rounded_down_rates_count_as_full() {
        assert_eq!((capped_fps(60, 144), capped_fps(144, 60), capped_fps(60, 59)), (60, 60, 60));
    }

    #[test]
    fn a_monitor_without_a_known_rate_does_not_slow_the_clip_down() {
        // Windows says 0 or 1 for "whatever the hardware does".
        assert_eq!((capped_fps(60, 0), capped_fps(60, 1)), (60, 60));
    }
}
