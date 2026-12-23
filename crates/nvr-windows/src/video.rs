//! The video thread: captures the game's window, encodes it and pushes the
//! packets into the replay buffer.

use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Once};
use std::time::Duration;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
    MONITORINFOEXW, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::PCWSTR;

use crate::capture::Capture;
use crate::config::Config;
use crate::encode::Encoder;
use crate::gpu::Gpu;
use crate::log;
use crate::processes;
use crate::recorder::{CodecParams, Shared};
use crate::ring::Packet;
use crate::scale::{Scaler, clip_size};
use crate::window::choose;

/// How often the game's windows are looked through.
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// How long a game in the foreground may show the same picture.
const STILL_FOR: Duration = Duration::from_secs(10);

/// No frame takes this long, so the computer slept.
const LONGEST_GAP_SECS: i64 = 5;

const FROZEN: &str = "The game's picture stands still. Set the game to borderless mode, so that Renver can record it.";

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

/// Size in pixels and refresh rate of the monitor that shows `window`, or of
/// the primary one.
fn monitor_of(window: Option<isize>) -> Result<((u32, u32), u32), String> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: both structures say their size, and the name of the monitor ends
    // in a zero. A window that is gone is answered with some monitor.
    unsafe {
        let monitor = match window {
            Some(window) => MonitorFromWindow(HWND(window as *mut _), MONITOR_DEFAULTTONEAREST),
            None => MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY),
        };
        if !GetMonitorInfoW(monitor, (&raw mut info).cast()).as_bool() {
            return Err("cannot read the size of the monitor".to_string());
        }
        // When it fails, the rate stays 0, which is an unknown one.
        let _ = EnumDisplaySettingsW(PCWSTR(info.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode);
    }
    let area = info.monitorInfo.rcMonitor;
    Ok((((area.right - area.left) as u32, (area.bottom - area.top) as u32), mode.dmDisplayFrequency))
}

/// WinRT on this thread, multithreaded, until dropped.
struct Apartment;

impl Apartment {
    fn enter() -> Result<Self, String> {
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

/// The window that is recorded at the moment.
struct Source<'a> {
    gpu: &'a Gpu,
    shared: &'a Shared,
    fps: u32,
    capture: Option<Capture>,
    /// Windows whose capture failed, each of which is logged once.
    failed: Vec<isize>,
}

impl Source<'_> {
    /// Looks for the game's window and captures it, if it is not the one
    /// already captured. Only a lost graphics device is an error.
    fn look(&mut self) -> Result<(), String> {
        if self.capture.as_ref().is_some_and(Capture::closed) {
            log!("the game's window is gone");
            self.end();
        }
        let target = self.shared.target.lock().unwrap().clone();
        let windows = processes::windows();
        // A minimised game has none. Its capture stays, for when it is back.
        let Some(window) = choose(&windows, |pid| target.contains(&pid)) else { return Ok(()) };
        if self.capture.is_some() && self.shared.window.load(Ordering::Relaxed) == window.id {
            return Ok(());
        }
        match Capture::start(self.gpu, window.id, self.fps) {
            Ok(capture) => {
                let place = if window.fullscreen { "fullscreen" } else { "not fullscreen" };
                log!("recording window {:#x}, {}x{}, {place}", window.id, window.width, window.height);
                self.capture = Some(capture);
                self.shared.window.store(window.id, Ordering::Relaxed);
                Ok(())
            }
            Err(error) => self.failure(window.id, error),
        }
    }

    /// The next picture, if there is one. Only a lost graphics device is an
    /// error: any other failure ends the capture, and `look` starts another.
    fn latest(&mut self) -> Result<Option<Picture>, String> {
        match self.capture.as_mut().map_or(Ok(None), Capture::latest) {
            Ok(picture) => Ok(picture),
            Err(error) => {
                let window = self.shared.window.load(Ordering::Relaxed);
                self.end();
                self.failure(window, error).map(|()| None)
            }
        }
    }

    fn end(&mut self) {
        self.capture = None;
        self.shared.window.store(0, Ordering::Relaxed);
    }

    fn failure(&mut self, window: isize, error: String) -> Result<(), String> {
        if lost(self.gpu).is_some() {
            return Err(error);
        }
        if !self.failed.contains(&window) {
            self.failed.push(window);
            log!("window {window:#x}: {error}");
        }
        Ok(())
    }

    /// Whether the player is in the captured window.
    fn focused(&self) -> bool {
        let window = self.shared.window.load(Ordering::Relaxed);
        // SAFETY: takes no arguments.
        window != 0 && unsafe { GetForegroundWindow() }.0 as isize == window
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
    // The clip takes the size of the monitor the game's window is on now, and
    // keeps it: a new size would start the encoder over and empty the buffer.
    let target = shared.target.lock().unwrap().clone();
    let window = choose(&processes::windows(), |pid| target.contains(&pid)).map(|window| window.id);
    let (monitor, refresh) = monitor_of(window)?;
    let size = clip_size(monitor, &config.codec);
    let fps = capped_fps(config.fps, refresh);
    let mut encoder = Encoder::new(gpu, config, size, fps)?;
    let mut scaler = Scaler::new(gpu, size)?;
    let params = encoder.params()?;
    log!("recording on {}, driver {}: {}x{} at {fps} FPS in {}", gpu.name, gpu.driver, size.0, size.1, config.codec);
    if let Some(ready) = ready.take() {
        let _ = ready.send(Ok(VideoInfo { params, fps, size }));
    }

    let frame_time = Duration::from_secs_f64(1.0 / f64::from(fps));
    let mut source = Source { gpu, shared, fps, capture: None, failed: Vec::new() };
    let mut health = Health::default();
    let mut told = false;
    let mut next_look = Duration::ZERO;
    let mut picture: Option<Picture> = None;
    let mut last_tick: Option<i64> = None;
    while !shared.stop.load(Ordering::Relaxed) {
        // Frame numbers follow the clock, so a late frame leaves a gap in the
        // timestamps and the video stays in sync with real time.
        let elapsed = shared.start.elapsed();
        let tick = (elapsed.as_secs_f64() * f64::from(fps)) as i64;
        // Opening an encoder can take long, so the first frame has no past.
        if let Some(last) = last_tick {
            if tick <= last {
                std::thread::sleep((frame_time * (last + 1) as u32).saturating_sub(elapsed));
                continue;
            }
            if slept(last, tick, fps) {
                shared.restart_now.store(true, Ordering::Relaxed);
                return Err(format!("no frame for {} s, the computer slept", (tick - last) / i64::from(fps)));
            }
        }
        last_tick = Some(tick);

        if elapsed >= next_look {
            source.look()?;
            next_look = elapsed + LOOK_EVERY;
        }
        let new = source.latest()?;
        let is_new = new.is_some();
        // Without a new picture the last one is encoded again.
        picture = new.or(picture);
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
        if is_new {
            shared.has_picture.store(true, Ordering::Relaxed);
            shared.frozen.store(false, Ordering::Relaxed);
        }
        if let Some(Alert::Frozen) = health.on_tick(elapsed, is_new, source.focused()) {
            log!("the game's picture stands still");
            shared.frozen.store(true, Ordering::Relaxed);
            if !told {
                told = true;
                tell(FROZEN);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Alert, Health, capped_fps, slept};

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
