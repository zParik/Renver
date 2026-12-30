//! Which window a recording follows, and what goes into the picture while no
//! window can be followed. In "games" mode a clip holds the game's window
//! only, so that a panel, a notification or another window on the same
//! monitor stays out of it.

pub mod alone;
pub mod hyprland;
pub mod remembered;

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

use wayland_client::globals::GlobalList;
use wayland_client::QueueHandle;
use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1;

use crate::detect;
use crate::toplevel::{State, WindowCapture};

/// How long a game may run without a window before the whole screen is
/// recorded in its place.
pub const WINDOW_WAIT: Duration = Duration::from_secs(30);
/// Time between two looks at the window list.
const LOOK_INTERVAL: Duration = Duration::from_millis(500);

/// The name of a window whose program gives none.
pub use nvr_core::overlay::panel::UNNAMED_WINDOW as UNNAMED;

/// One open window, as the desktop describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// What the program calls itself, on one line.
    pub name: String,
    /// The desktop's number for the window. `Names` gives the same number to
    /// the window's handle on the capture protocol.
    pub id: u64,
    /// Process that owns the window, 0 when the desktop does not know it.
    pub pid: u32,
    /// The desktop's number for the monitor the window is on.
    pub monitor: i64,
    pub width: u32,
    pub height: u32,
    pub fullscreen: bool,
    pub focused: bool,
}

/// A window that the user picked to be recorded until it closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Picked {
    pub id: u64,
    pub pid: u32,
}

impl Picked {
    pub fn of(window: &Window) -> Self {
        Self { id: window.id, pid: window.pid }
    }

    /// The picked window among `windows`, `None` once it closed. The desktop
    /// may give its number to a later window, so the process has to match.
    pub fn find(self, windows: &[Window]) -> Option<&Window> {
        windows.iter().find(|window| Self::of(window) == self)
    }
}

/// What a recording is meant to hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Aim {
    /// One window only, not the whole screen.
    pub one_window: bool,
    /// The window the user picked. It goes before the game's.
    pub picked: Option<Picked>,
    /// What is shown over a fullscreen game may be in the picture.
    pub notifications: bool,
}

/// The part of single-window capture that differs between desktops: listing
/// the open windows, and telling which capture handle is which window.
pub trait Desktop: Send {
    /// The windows that are open now.
    fn windows(&mut self) -> Result<Vec<Window>, String>;

    /// Connector of the monitor that `window` is on, for example `HDMI-A-1`.
    fn monitor(&mut self, window: &Window) -> Option<String>;

    /// Binds what `Names` needs on the capture connection.
    fn names(&self, globals: &GlobalList, queue: &QueueHandle<State>) -> Result<Box<dyn Names>, String>;
}

/// Finds the `Window::id` of capture handles.
pub trait Names {
    /// Asks which window `handle` is. The answer arrives as an event on
    /// `queue` and ends in `State::name`.
    fn ask(&self, handle: &ExtForeignToplevelHandleV1, queue: &QueueHandle<State>);
}

/// The desktop that lists the windows here, or what is missing for that.
pub fn desktop() -> Result<Box<dyn Desktop>, String> {
    Ok(Box::new(hyprland::Hyprland::connect().ok_or("only Hyprland can be asked which window is the game's")?))
}

/// The capture of single windows and the desktop that lists them, or what is
/// missing for recording one window here.
pub fn open() -> Result<(WindowCapture, Box<dyn Desktop>), String> {
    let desktop = desktop()?;
    Ok((WindowCapture::connect(desktop.as_ref())?, desktop))
}

/// The window to record among `windows`: the picked one and no other while
/// there is a pick, else the game's, see `choose`.
pub fn target(windows: &[Window], picked: Option<Picked>) -> Option<&Window> {
    match picked {
        Some(picked) => picked.find(windows),
        None => choose(windows, detect::is_game_process),
    }
}

/// Which processes with a window are games. Finding out reads the memory of
/// the process, so a running game is asked only once. A process that is no
/// game is asked again: it may not have been readable.
#[derive(Default)]
struct Games(HashSet<u32>);

impl Games {
    /// The game's window among `windows`, see `choose`.
    fn window<'a>(&mut self, windows: &'a [Window], is_game: impl Fn(u32) -> bool) -> Option<&'a Window> {
        // The number of a process that ended can go to another one.
        self.0.retain(|pid| windows.iter().any(|window| window.pid == *pid));
        choose(windows, |pid| self.0.contains(&pid) || is_game(pid) && self.0.insert(pid))
    }
}

/// Looks for the game's window on a thread of its own, so that a slow answer
/// from the desktop never holds up a frame. The thread ends when the watcher
/// is dropped.
pub struct Watcher {
    /// Id of the window to record, 0 for none.
    target: Arc<AtomicU64>,
    _stop: Sender<()>,
}

impl Watcher {
    /// `aim` says whether a window is looked for at all, and which.
    pub fn start(mut desktop: Box<dyn Desktop>, aim: impl Fn() -> Aim + Send + 'static) -> Self {
        let target = Arc::new(AtomicU64::new(0));
        let (stop, stopped) = mpsc::channel::<()>();
        let found = target.clone();
        let mut games = Games::default();
        std::thread::spawn(move || loop {
            // A list that cannot be read changes nothing: the window that
            // was found last stays.
            let aim = aim();
            if let Some(windows) = aim.one_window.then(|| desktop.windows().ok()).flatten() {
                let window = match aim.picked {
                    Some(_) => self::target(&windows, aim.picked),
                    None => games.window(&windows, detect::is_game_process),
                };
                found.store(window.map_or(0, |window| window.id), Ordering::Relaxed);
            }
            if stopped.recv_timeout(LOOK_INTERVAL) != Err(RecvTimeoutError::Timeout) {
                break;
            }
        });
        Self { target, _stop: stop }
    }

    pub fn target(&self) -> Option<u64> {
        Some(self.target.load(Ordering::Relaxed)).filter(|id| *id != 0)
    }
}

/// The window to record: the game's own window, where `is_game` tells
/// whether a process was started by a game launcher. Among several, a
/// fullscreen window wins, then the focused one, then the largest. A window
/// of any other process is never taken, also not when it covers the screen:
/// it may be a chat or a browser, and a clip of it would be filed as the
/// game.
pub fn choose(windows: &[Window], mut is_game: impl FnMut(u32) -> bool) -> Option<&Window> {
    let rank = |window: &&Window| (window.fullscreen, window.focused, window.width as u64 * window.height as u64);
    windows.iter().filter(|window| window.pid != 0 && is_game(window.pid)).max_by_key(rank)
}

/// Where a picture of `source` pixels goes in a frame of `frame` pixels: as
/// large as fits with its shape kept, in the middle. Returns x, y, width and
/// height.
pub fn fit(source: (u32, u32), frame: (u32, u32)) -> (i32, i32, u32, u32) {
    let (source_w, source_h) = (source.0.max(1) as u64, source.1.max(1) as u64);
    let (frame_w, frame_h) = (frame.0 as u64, frame.1 as u64);
    let (width, height) = if source_w * frame_h >= source_h * frame_w {
        (frame_w, (source_h * frame_w + source_w / 2) / source_w)
    } else {
        ((source_w * frame_h + source_h / 2) / source_h, frame_h)
    };
    (((frame_w - width) / 2) as i32, ((frame_h - height) / 2) as i32, width as u32, height as u32)
}

/// What a recording holds at the moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The game's window and nothing else.
    Window,
    /// Black, while the game has no window yet.
    Waiting,
    /// The whole screen, which is what the mode asks for.
    Screen,
    /// The whole screen, because the game showed no window for `WINDOW_WAIT`.
    NoWindow,
    /// The whole screen, because one window cannot be recorded here. Holds
    /// what is missing.
    Unsupported(Arc<str>),
}

impl Source {
    /// The name of this source in the `info` reply.
    pub fn key(&self) -> &'static str {
        match self {
            Source::Window => "window",
            Source::Waiting => "waiting",
            Source::Screen => "screen",
            Source::NoWindow => "no_window",
            Source::Unsupported(_) => "unsupported",
        }
    }

    /// What is recorded and, for a fallback, why: the `source` line of
    /// `nvr status`.
    pub fn words(&self) -> String {
        match self {
            Source::Window => "the game's window only".to_string(),
            Source::Waiting => "black until the game opens a window".to_string(),
            Source::Screen => "the whole screen".to_string(),
            Source::NoWindow => "the whole screen, because the game has shown no window. The game's window takes over when it opens".to_string(),
            Source::Unsupported(missing) => format!("the whole screen, because this desktop cannot record one window: {missing}"),
        }
    }

    /// True when the whole screen is recorded although the mode asks for one
    /// window.
    pub fn is_fallback(&self) -> bool {
        matches!(self, Source::NoWindow | Source::Unsupported(_))
    }
}

/// Decides the source from one frame to the next. It never asks for anything
/// that restarts the encoder, so the replay buffer survives every change.
#[derive(Default)]
pub struct Tracker {
    /// Since when the game has had no window to record.
    missing: Option<Duration>,
}

impl Tracker {
    /// The source for the frame at time `now`. `one_window` says that the
    /// mode asks for the game's window only, `broken` why one window cannot
    /// be recorded here, and `picture` that the game's window has a picture
    /// to draw. After `wait` without one, the whole screen is recorded.
    pub fn source(&mut self, now: Duration, one_window: bool, broken: Option<&Arc<str>>, picture: bool, wait: Duration) -> Source {
        if !one_window || broken.is_some() || picture {
            self.missing = None;
        }
        match (one_window, broken, picture) {
            (false, _, _) => Source::Screen,
            (true, Some(missing), _) => Source::Unsupported(missing.clone()),
            (true, None, true) => Source::Window,
            (true, None, false) => {
                let since = *self.missing.get_or_insert(now);
                if now.saturating_sub(since) >= wait { Source::NoWindow } else { Source::Waiting }
            }
        }
    }
}

/// The developer setting `NVR_TEST_WAIT`: seconds that stand in for
/// `WINDOW_WAIT`, so that a test reaches the fallback sooner.
pub fn wait() -> Duration {
    std::env::var("NVR_TEST_WAIT").ok().and_then(|value| value.parse().ok()).map_or(WINDOW_WAIT, Duration::from_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: u64, pid: u32, size: (u32, u32), fullscreen: bool, focused: bool) -> Window {
        Window { name: "game".to_string(), id, pid, monitor: 0, width: size.0, height: size.1, fullscreen, focused }
    }

    fn chosen(windows: &[Window], games: &[u32]) -> Option<u64> {
        choose(windows, |pid| games.contains(&pid)).map(|window| window.id)
    }

    #[test]
    fn the_window_of_the_game_process_is_chosen() {
        let windows = [window(1, 10, (2560, 1440), true, true), window(2, 20, (800, 600), false, false)];
        assert_eq!(chosen(&windows, &[20]), Some(2));
        assert_eq!(chosen(&windows, &[10, 20]), Some(1));
    }

    #[test]
    fn a_running_game_is_asked_only_once_and_forgotten_with_its_window() {
        let (game, chat) = (window(1, 10, (2560, 1440), true, true), window(2, 20, (800, 600), false, false));
        let (mut games, asked) = (Games::default(), std::cell::RefCell::new(Vec::new()));
        let mut look = |windows: &[Window]| {
            asked.borrow_mut().clear();
            let id = games.window(windows, |pid| {
                asked.borrow_mut().push(pid);
                pid == 10
            });
            (id.map(|window| window.id), asked.borrow().clone())
        };
        assert_eq!(look(&[game.clone(), chat.clone()]), (Some(1), vec![10, 20]));
        assert_eq!(look(&[game.clone(), chat.clone()]), (Some(1), vec![20]));
        assert_eq!(look(&[chat]), (None, vec![20]));
        assert_eq!(look(&[game]), (Some(1), vec![10]));
    }

    #[test]
    fn fullscreen_beats_focus_and_focus_beats_size() {
        let launcher = window(1, 10, (1600, 900), false, true);
        let game = window(2, 10, (1280, 720), true, false);
        assert_eq!(chosen(&[launcher.clone(), game], &[10]), Some(2));
        let large = window(3, 10, (1920, 1080), false, false);
        assert_eq!(chosen(&[large.clone(), launcher], &[10]), Some(1));
        let small = window(4, 10, (640, 480), false, false);
        assert_eq!(chosen(&[small, large], &[10]), Some(3));
    }

    #[test]
    fn a_window_of_another_program_is_never_taken_for_the_game() {
        // A game runs as process 40 and has shown no window yet. The chat
        // that covers the screen and has the focus is not the game.
        let windows = [window(1, 10, (2560, 1440), true, false), window(2, 20, (2560, 1440), true, true), window(3, 30, (800, 600), false, true)];
        assert_eq!(chosen(&windows, &[40]), None);
        assert_eq!(chosen(&windows, &[]), None);
    }

    #[test]
    fn a_picked_window_is_followed_until_it_closes_and_no_other_is_taken() {
        // Two windows of one browser, the other one large and in front.
        let windows = [window(1, 10, (800, 600), false, false), window(2, 10, (2560, 1440), true, true)];
        let picked = Picked::of(&windows[0]);
        assert_eq!(target(&windows, Some(picked)).map(|window| window.id), Some(1));
        assert_eq!(target(&windows[1..], Some(picked)), None);
        // A later window of another program got the number.
        assert_eq!(target(&[window(1, 20, (800, 600), false, true)], Some(picked)), None);
    }

    #[test]
    fn a_window_without_a_known_process_belongs_to_no_game() {
        let windows = [window(1, 0, (800, 600), false, true)];
        assert_eq!(chosen(&windows, &[0]), None);
        assert_eq!(chosen(&[], &[10]), None);
    }

    #[test]
    fn a_picture_is_fitted_and_centred() {
        // The same size fills the frame one to one.
        assert_eq!(fit((2560, 1440), (2560, 1440)), (0, 0, 2560, 1440));
        // The same shape is scaled, up or down.
        assert_eq!(fit((1280, 720), (2560, 1440)), (0, 0, 2560, 1440));
        assert_eq!(fit((3840, 2160), (1920, 1080)), (0, 0, 1920, 1080));
        // A wider picture gets bars above and below.
        assert_eq!(fit((3440, 1440), (2560, 1440)), (0, 184, 2560, 1072));
        // A narrower one gets bars left and right.
        assert_eq!(fit((1024, 768), (2560, 1440)), (320, 0, 1920, 1440));
        assert_eq!(fit((950, 1024), (1920, 1080)), (459, 0, 1002, 1080));
        // A window with no size yet does not divide by zero.
        assert_eq!(fit((0, 0), (1920, 1080)), (420, 0, 1080, 1080));
    }

    const WAIT: Duration = Duration::from_secs(30);

    fn at(tracker: &mut Tracker, secs: u64, one_window: bool, broken: Option<&Arc<str>>, picture: bool) -> Source {
        tracker.source(Duration::from_secs(secs), one_window, broken, picture, WAIT)
    }

    #[test]
    fn the_screen_is_recorded_when_the_mode_asks_for_it() {
        let mut tracker = Tracker::default();
        assert_eq!(at(&mut tracker, 0, false, None, false), Source::Screen);
        assert_eq!(at(&mut tracker, 100, false, None, true), Source::Screen);
    }

    #[test]
    fn a_game_without_a_window_is_black_and_then_the_screen() {
        let mut tracker = Tracker::default();
        assert_eq!(at(&mut tracker, 5, true, None, false), Source::Waiting);
        assert_eq!(at(&mut tracker, 34, true, None, false), Source::Waiting);
        assert_eq!(at(&mut tracker, 35, true, None, false), Source::NoWindow);
        // The window takes over when it shows up, also after the fallback.
        assert_eq!(at(&mut tracker, 50, true, None, true), Source::Window);
    }

    #[test]
    fn a_lost_window_starts_a_new_wait() {
        let mut tracker = Tracker::default();
        assert_eq!(at(&mut tracker, 0, true, None, true), Source::Window);
        assert_eq!(at(&mut tracker, 100, true, None, false), Source::Waiting);
        assert_eq!(at(&mut tracker, 129, true, None, false), Source::Waiting);
        assert_eq!(at(&mut tracker, 130, true, None, false), Source::NoWindow);
    }

    #[test]
    fn the_wait_starts_over_after_a_time_in_another_mode() {
        let mut tracker = Tracker::default();
        assert_eq!(at(&mut tracker, 0, true, None, false), Source::Waiting);
        assert_eq!(at(&mut tracker, 40, false, None, false), Source::Screen);
        assert_eq!(at(&mut tracker, 41, true, None, false), Source::Waiting);
        assert_eq!(at(&mut tracker, 71, true, None, false), Source::NoWindow);
    }

    #[test]
    fn a_desktop_that_cannot_record_one_window_records_the_screen_at_once() {
        let mut tracker = Tracker::default();
        let missing: Arc<str> = Arc::from("the compositor lacks ext_image_copy_capture_manager_v1");
        assert_eq!(at(&mut tracker, 0, true, Some(&missing), false), Source::Unsupported(missing.clone()));
        // The mode still decides first.
        assert_eq!(at(&mut tracker, 1, false, Some(&missing), false), Source::Screen);
    }

    #[test]
    fn every_source_says_what_is_recorded_and_why() {
        let missing = Source::Unsupported(Arc::from("the compositor lacks ext_image_copy_capture_manager_v1"));
        assert_eq!(Source::Window.words(), "the game's window only");
        assert_eq!(Source::Screen.words(), "the whole screen");
        assert_eq!(Source::Waiting.words(), "black until the game opens a window");
        assert!(Source::NoWindow.words().starts_with("the whole screen, because the game has shown no window"));
        assert_eq!(missing.words(), "the whole screen, because this desktop cannot record one window: the compositor lacks ext_image_copy_capture_manager_v1");
        assert_eq!([Source::Window, Source::Waiting, Source::Screen].map(|source| source.is_fallback()), [false; 3]);
        assert!(Source::NoWindow.is_fallback() && missing.is_fallback());
    }

    #[test]
    fn the_panel_has_a_line_for_every_source() {
        use nvr_core::lang::{Lang, Texts};
        use nvr_core::overlay::panel::hint;
        let english = Texts::of(Lang::En);
        let sources = [Source::Window, Source::Waiting, Source::Screen, Source::NoWindow, Source::Unsupported(Arc::from("x"))];
        for source in &sources {
            assert_eq!(hint(english, source.key()).map(|(_, fallback)| fallback), Some(source.is_fallback()), "{source:?}");
        }
        assert_eq!(hint(english, Source::Window.key()), Some(("Records the game's window only", false)));
        assert_eq!(hint(english, Source::Screen.key()), Some(("Records the whole screen", false)));
        assert_eq!(hint(english, "unsupported"), Some(("Whole screen: this desktop cannot record one window", true)));
        assert_eq!(hint(english, ""), None);
    }
}
