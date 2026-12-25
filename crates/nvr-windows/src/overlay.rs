//! The settings panel over the game: the panel of the Linux version in a window
//! of its own, on a thread of its own. The tray and the session only leave
//! messages for it, so nothing of the recording ever waits for the panel.

mod win32;

use std::cell::Cell;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::config::{Config, Scope, Track};
use crate::front::{self, Program};
use crate::games::{listed, plain};
use crate::hotkeys::Action;
use crate::keys::Combo;
use crate::session::{Event, State};
use crate::{displays, log, shell, tray};
use nvr_core::overlay::{panel, surface};
use panel::{Daemon, Display, Effect, Info, Panel};
use surface::{App, Damage, Flow, Frame, Input};
pub use win32::CLASS;

/// How long a setting has to rest before it is written, so that a held arrow
/// key or a dragged slider is not one write per step.
const SETTLE: Duration = Duration::from_millis(300);

/// What other threads have to say.
enum News {
    State(Box<State>),
    /// Which of the hotkeys belong to another program.
    Taken([bool; 3]),
    /// What came of something, and whether that is a problem.
    Note(String, bool),
    /// The keys of a hotkey were pressed while the panel waits for new ones.
    Press(Combo),
    /// The session has answered a change. With the settings of one that covers
    /// all of them.
    Changed(Option<Box<Config>>, Result<String, String>),
    Close,
}

/// Brings news to the panel without waiting for it.
#[derive(Clone)]
struct Link {
    news: Sender<News>,
    /// 0 until there is a window, which reads the news before it first waits.
    window: Arc<AtomicIsize>,
}

impl Link {
    /// Whether there still is a panel to hear it.
    fn send(&self, news: News) -> bool {
        let heard = self.news.send(news).is_ok();
        let window = self.window.load(Ordering::SeqCst);
        if window != 0 {
            // SAFETY: Windows answers the handle of a closed window with an
            // error.
            let _ = unsafe { PostMessageW(Some(HWND(window as *mut c_void)), win32::WAKE, WPARAM(0), LPARAM(0)) };
        }
        heard
    }
}

/// An open panel.
pub struct Handle {
    link: Link,
    takes_keys: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Handle {
    pub fn is_open(&self) -> bool {
        !self.thread.is_finished()
    }

    pub fn close(&self) {
        self.link.send(News::Close);
    }

    pub fn state(&self, state: &State) {
        self.link.send(News::State(Box::new(state.clone())));
    }

    /// Which of the hotkeys belong to another program, in the order of
    /// `Action::ALL`.
    pub fn taken(&self, taken: [bool; 3]) {
        self.link.send(News::Taken(taken));
    }

    /// Shows what came of something, and whether that is a problem.
    pub fn note(&self, text: &str, problem: bool) {
        self.link.send(News::Note(text.to_string(), problem));
    }

    /// Whether the panel waits for the new keys of a hotkey. Windows gives the
    /// keys of the present ones to the tray, which then passes them on.
    pub fn takes_keys(&self) -> bool {
        self.takes_keys.load(Ordering::Relaxed)
    }

    pub fn press(&self, keys: Combo) {
        self.link.send(News::Press(keys));
    }
}

/// Opens the panel over the window `over`, which gets the keyboard back in the
/// end. `front` is the program there, if it is one that can be recorded.
/// `failed` hears, on another thread, why there is no panel.
pub fn open(over: isize, front: Option<Program>, state: State, taken: [bool; 3], events: Sender<Event>, failed: impl FnOnce(String) + Send + 'static) -> Result<Handle, String> {
    let (sender, news) = mpsc::channel();
    let link = Link { news: sender, window: Arc::default() };
    let takes_keys = Arc::new(AtomicBool::new(false));
    let run = {
        let (link, takes_keys) = (link.clone(), takes_keys.clone());
        move || {
            let opened = Cell::new(false);
            let shown = catch_unwind(AssertUnwindSafe(|| {
                let front = front.map(|program| Front { window: program.window, name: front::name(&program.exe), exe: program.exe });
                show(over, Overlay::new(front, state, taken, events, news, link.clone(), takes_keys.clone()), &opened)
            }));
            takes_keys.store(false, Ordering::Relaxed);
            // The panic itself is in the log.
            if let Err(error) = shown.unwrap_or_else(|_| Err("it crashed".to_string())) {
                log!("the panel: {error}");
                failed(trouble(opened.get(), &error));
            }
        }
    };
    let thread = std::thread::Builder::new().name("panel".to_string()).spawn(run).map_err(|error| format!("cannot start a thread: {error}"))?;
    Ok(Handle { link, takes_keys, thread })
}

/// What to say when the panel ended by an error, before or after it was seen.
fn trouble(opened: bool, error: &str) -> String {
    format!("The settings panel {}: {error}", if opened { "closed" } else { "did not open" })
}

/// Sets `opened` once the panel is on the screen.
fn show(over: isize, mut overlay: Overlay, opened: &Cell<bool>) -> Result<(), String> {
    let mut window = win32::Window::open(over)?;
    overlay.link.window.store(window.id(), Ordering::SeqCst);
    let outcome = window.show(&mut overlay).and_then(|()| {
        opened.set(true);
        window.run(&mut overlay)
    });
    // Windows may give the handle to another window later.
    overlay.link.window.store(0, Ordering::SeqCst);
    overlay.finish();
    if overlay.returns_focus {
        window.give_back();
    }
    outcome
}

/// The program below the panel.
struct Front {
    window: isize,
    exe: PathBuf,
    name: String,
}

/// The panel with what it needs to act.
struct Overlay {
    panel: Panel,
    front: Option<Front>,
    state: State,
    taken: [bool; 3],
    /// Those that were there when the panel opened.
    displays: Vec<Display>,
    /// The program that `Effect::Capture`, `Effect::Remember` and
    /// `Effect::Forget` are about: two can have the same name.
    target: Option<PathBuf>,
    events: Sender<Event>,
    news: Receiver<News>,
    link: Link,
    takes_keys: Arc<AtomicBool>,
    /// When the changed settings are written, and which of them.
    apply_at: Option<(Instant, Scope)>,
    /// False when something else is to be in front after the panel.
    returns_focus: bool,
}

impl Overlay {
    fn new(front: Option<Front>, state: State, taken: [bool; 3], events: Sender<Event>, news: Receiver<News>, link: Link, takes_keys: Arc<AtomicBool>) -> Self {
        let panel = Panel::new(state.config.clone());
        let displays = displays::list().into_iter().map(|found| found.display).collect();
        let mut overlay = Self { panel, front, state, taken, displays, target: None, events, news, link, takes_keys, apply_at: None, returns_focus: true };
        overlay.refresh();
        overlay
    }

    fn refresh(&mut self) {
        let (mut info, target) = info(&self.state, self.front.as_ref(), self.taken);
        info.displays = self.displays.clone();
        self.target = target;
        self.panel.set_daemon(Daemon::Running(info));
    }

    fn hear(&mut self, news: News) -> Flow {
        match news {
            News::State(state) => {
                self.state = *state;
                self.refresh();
            }
            News::Taken(taken) => {
                self.taken = taken;
                self.refresh();
            }
            News::Note(text, problem) => self.panel.set_note(&text, problem),
            News::Press(keys) => {
                if let Some(press) = win32::key_press(keys.virtual_key(), keys.mods) {
                    return self.input(Input::Key(press));
                }
            }
            News::Changed(config, Ok(done)) => {
                self.panel.set_note(&done, false);
                if let Some(config) = config {
                    self.panel.mark_applied(&config);
                }
            }
            // Staged settings stay staged, so the panel loses nothing.
            News::Changed(_, Err(error)) => self.panel.set_note(&error, true),
            News::Close => return Flow::Close,
        }
        Flow::Idle
    }

    fn send(&mut self, event: Event) {
        if self.events.send(event).is_err() {
            self.panel.set_note("Renver stopped after a fault. Quit it from its menu and start it again.", true);
        }
    }

    /// Has the settings in `scope` written and used. Without `confirmed` this
    /// must not restart the recording: anything else is held back as staged.
    fn apply(&mut self, scope: Scope, confirmed: bool) {
        // A write that waited to settle goes out with this one.
        let scope = if matches!(self.apply_at.take(), Some((_, Scope::All))) { Scope::All } else { scope };
        let scope = if scope == Scope::All && !confirmed && self.panel.hold() { Scope::InPlace } else { scope };
        let config = Box::new(self.panel.to_write(scope));
        let (link, all) = (self.link.clone(), (scope == Scope::All).then(|| config.clone()));
        self.send(Event::Change(config, scope, Box::new(move |result| link.send(News::Changed(all, result)))));
    }

    fn act(&mut self, effects: Vec<Effect>) -> Flow {
        for effect in effects {
            match effect {
                Effect::Apply(scope) => self.apply(scope, false),
                Effect::ApplySoon(scope) => {
                    let scope = if matches!(self.apply_at, Some((_, Scope::All))) { Scope::All } else { scope };
                    self.apply_at = Some((Instant::now() + SETTLE, scope));
                }
                Effect::Restart => self.apply(Scope::All, true),
                Effect::SaveClip => {
                    self.panel.set_note("saving the clip", false);
                    self.send(Event::Save);
                }
                Effect::Film => self.send(Event::Film),
                Effect::CancelCopies => self.send(Event::CancelCopies),
                Effect::Capture(_) => {
                    if let Some(exe) = self.target.clone() {
                        let recorded = self.state.program.as_ref().map(|program| &program.name);
                        let name = self.front.as_ref().map(|front| &front.name).or(recorded).cloned().unwrap_or_default();
                        self.panel.set_note(&format!("capturing {name} until it closes"), false);
                        self.send(Event::RecordUntilClosed(exe));
                    }
                }
                Effect::Release => {
                    let name = self.state.program.as_ref().map(|program| program.name.clone()).unwrap_or_default();
                    self.panel.set_note(&format!("stopped capturing {name}"), false);
                    self.send(Event::StopCapturing);
                }
                Effect::Remember(name) => self.autodetect(&format!("{name} is captured by itself the next time it opens"), true),
                Effect::Forget(name) => self.autodetect(&format!("{name} is not captured by itself any more"), false),
                Effect::Report => match shell::open(tray::BUG) {
                    // The browser opens below the panel, so the panel goes, and
                    // the game must not come in front of the browser.
                    Ok(()) => {
                        self.returns_focus = false;
                        return Flow::Close;
                    }
                    Err(error) => {
                        log!("the page for a report did not open: {error}");
                        self.panel.set_note(&format!("No browser could be opened. Report it at {}", tray::BUG), true);
                    }
                },
                Effect::Close => return Flow::Close,
            }
        }
        self.takes_keys.store(self.panel.captures_keys(), Ordering::Relaxed);
        if self.panel.take_stale() { Flow::Redraw } else { Flow::Idle }
    }

    /// `note` is what the player reads. Should it fail, the session tells why,
    /// and that takes its place.
    fn autodetect(&mut self, note: &str, on: bool) {
        if let Some(exe) = self.target.clone() {
            self.panel.set_note(note, false);
            self.send(Event::Autodetect(exe, on));
        }
    }

    /// Sends what still waited to settle. Nobody sees the panel any more, so
    /// from here on the session has to tell the player itself what failed.
    fn finish(&mut self) {
        self.news = mpsc::channel().1;
        if let Some((_, scope)) = self.apply_at {
            self.apply(scope, false);
        }
    }
}

/// What the panel shows of the session, and the program that "Detect next time"
/// is about: the picked one, or else the one below the panel, or else the one
/// that is recorded.
fn info(state: &State, front: Option<&Front>, taken: [bool; 3]) -> (Info, Option<PathBuf>) {
    let program = state.program.as_ref();
    let picked = program.filter(|program| program.by_hand);
    // Without a program below, the row is about the recorded one. It has no
    // number here, and needs none: the path is what counts.
    let below = front.map(|front| (front.window as u64, &front.name, front.exe.clone()));
    let below = below.or_else(|| program.map(|program| (0, &program.name, PathBuf::from(&program.exe))));
    let target = picked.map(|program| PathBuf::from(&program.exe)).or_else(|| below.as_ref().map(|(.., exe)| exe.clone()));
    let remembered = target.as_ref().and_then(|exe| {
        let path = plain(&exe.to_string_lossy());
        let known = listed(&state.games, &path);
        // Renver finds such a game without being told.
        let found = !known && program.is_some_and(|program| !program.by_hand && !program.from_games && plain(&program.exe) == path);
        (!found).then_some(known)
    });
    let key = |action: Action, combo: Option<Combo>| match combo {
        None => format!("{}: not set", action.label()),
        Some(combo) if taken[action as usize] => format!("{} {combo}: used by another program", action.label()),
        Some(combo) => format!("{} {combo}: registered with Windows", action.label()),
    };
    let info = Info {
        recording: state.buffered.is_some(),
        game: program.map(|program| program.name.clone()).unwrap_or_default(),
        // The headline says it already.
        status: state.detail.strip_prefix("Recording ").unwrap_or(&state.detail).to_string(),
        keys: [key(Action::Save, state.config.save_key()), key(Action::Overlay, state.config.overlay_key()), key(Action::Record, state.config.record_key())],
        fps: Some(state.applied.fps),
        bitrate_mbps: Some(state.applied.bitrate_mbps),
        codec: Some(state.applied.codec.clone()),
        audio_tracks: Some(state.applied.audio_tracks.clone()),
        known_tracks: Some(Track::ALL.to_vec()),
        // As the file has it: a change needs no new recording.
        record: Some(state.config.record.clone()),
        source: Some(if state.whole { "screen" } else { "window" }.to_string()),
        monitor: state.applied.monitor.clone(),
        buffered: state.buffered,
        film: Some(state.filmed),
        capture: Some(true),
        inputs: Some(true),
        colors: true,
        input_problem: state.input_problem.clone(),
        picked: picked.map(|program| program.name.clone()),
        window: below.filter(|_| picked.is_none()).map(|(window, name, _)| (window, name.clone())),
        remembered,
        compress: state.compress,
        copies: state.copies,
        ..Info::default()
    };
    (info, target)
}

impl App for Overlay {
    fn resize(&mut self, width: f32, height: f32) {
        self.panel.resize(width, height);
    }

    fn draw(&mut self, frame: &mut Frame) -> Option<Damage> {
        self.panel.take_stale();
        self.panel.paint(frame)
    }

    fn input(&mut self, input: Input) -> Flow {
        let effects = self.panel.input(input);
        self.act(effects)
    }

    fn deadline(&self) -> Option<Instant> {
        self.apply_at.map(|(at, _)| at)
    }

    fn wake(&mut self) -> Flow {
        let mut flow = Flow::Idle;
        while let Ok(news) = self.news.try_recv() {
            flow = flow.max(self.hear(news));
        }
        if let Some((_, scope)) = self.apply_at.filter(|(at, _)| *at <= Instant::now()) {
            self.apply(scope, false);
        }
        flow.max(self.act(Vec::new()))
    }

    fn wants_all_keys(&self) -> bool {
        self.panel.captures_keys()
    }
}

#[cfg(test)]
impl Handle {
    /// One without a window. What is left for it can be read by `heard`.
    pub(crate) fn idle(takes_keys: bool) -> (Self, impl FnMut() -> Option<String>) {
        let (sender, news) = mpsc::channel();
        // The panel counts as open until the test drops `heard`.
        let (open, closed) = mpsc::channel::<()>();
        let heard = move || {
            let _ = &open;
            news.try_recv().ok().map(|news| match news {
                News::State(state) => format!("state {}", state.text),
                News::Taken(taken) => format!("taken {taken:?}"),
                News::Note(text, problem) => format!("note {text} {problem}"),
                News::Press(keys) => format!("press {keys}"),
                News::Changed(..) => "changed".to_string(),
                News::Close => "close".to_string(),
            })
        };
        let thread = std::thread::spawn(move || {
            let _ = closed.recv();
        });
        (Self { link: Link { news: sender, window: Arc::default() }, takes_keys: Arc::new(AtomicBool::new(takes_keys)), thread }, heard)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::{self, Receiver};
    use std::sync::Arc;
    use std::time::Instant;

    use super::panel::Effect;
    use super::surface::{App, Flow, Input, Key, KeyPress};
    use super::{Front, Link, News, Overlay, info, trouble};
    use crate::config::{Config, Scope, Track};
    use crate::keys::{Combo, Mods};
    use crate::session::{Event, Recorded, State};

    const PAINT: &str = r"C:\Tools\Paint.exe";
    const OTHER_PAINT: &str = r"D:\Old\Paint.exe";

    fn front(exe: &str) -> Option<Front> {
        Some(Front { window: 0x1234, exe: exe.into(), name: "Paint".to_string() })
    }

    fn recorded(exe: &str, by_hand: bool, in_games: bool) -> State {
        let program = Some(Recorded { name: "Paint".to_string(), exe: exe.to_string(), by_hand, in_games, from_games: in_games });
        State { detail: "Recording 1920x1080 at 60 FPS, 12 of 60 s".to_string(), buffered: Some(12), program, ..State::default() }
    }

    fn overlay(front: Option<Front>, state: State) -> (Overlay, Receiver<Event>) {
        let (events, wishes) = mpsc::channel();
        let (sender, news) = mpsc::channel();
        let link = Link { news: sender, window: Arc::default() };
        (Overlay::new(front, state, [false; 3], events, news, link, Arc::default()), wishes)
    }

    /// The events in words, with an answer to each change.
    fn sent(wishes: &Receiver<Event>) -> Vec<String> {
        let word = |event| match event {
            Event::Save => "save".to_string(),
            Event::Quit => "quit".to_string(),
            Event::RecordUntilClosed(exe) => format!("record {}", exe.display()),
            Event::StopCapturing => "stop".to_string(),
            Event::CancelCopies => "cancel copies".to_string(),
            Event::Film => "film".to_string(),
            Event::Autodetect(exe, on) => format!("detect {} {on}", exe.display()),
            Event::Change(config, scope, done) => {
                let _ = done(Ok("settings applied".to_string()));
                format!("change {scope:?} {} s {} fps", config.duration_secs, config.fps)
            }
        };
        wishes.try_iter().map(word).collect()
    }

    #[test]
    fn the_panel_shows_what_the_session_does() {
        let mut state = recorded(PAINT, false, true);
        state.applied = Config { fps: 30, record: "always".to_string(), ..Config::default() };
        state.config = Config { record: "always".to_string(), ..Config::default() };
        let (info, _) = info(&state, None, [false, true, false]);
        assert!(info.recording);
        assert_eq!((info.game.as_str(), info.status.as_str(), info.buffered), ("Paint", "1920x1080 at 60 FPS, 12 of 60 s", Some(12)));
        assert_eq!((info.fps, info.known_tracks.as_deref()), (Some(30), Some(&Track::ALL[..])));
        // What the file says, or a change of something else would replace it.
        assert_eq!(info.record.as_deref(), Some("always"));
        assert_eq!(info.keys, ["save key CTRL+F10: registered with Windows", "overlay key CTRL+F9: used by another program", "record key CTRL+F11: registered with Windows"]);
        assert_eq!((info.capture, info.picked, info.window), (Some(true), None, Some((0, "Paint".to_string()))));

        let quiet = State { detail: "Not recording, no game is running".to_string(), config: Config { save_key: String::new(), ..Config::default() }, ..State::default() };
        let (info, _) = super::info(&quiet, None, [false; 3]);
        assert!(!info.recording && info.game.is_empty());
        assert_eq!((info.status.as_str(), info.keys[0].as_str()), ("Not recording, no game is running", "save key: not set"));
    }

    #[test]
    fn the_two_buttons_are_about_the_program_below() {
        let (paint, target) = info(&State::default(), front(PAINT).as_ref(), [false; 3]);
        assert_eq!((paint.window, paint.picked, paint.remembered), (Some((0x1234, "Paint".to_string())), None, Some(false)));
        assert_eq!(target, Some(PathBuf::from(PAINT)));

        let known = State { games: vec!["c:/tools/paint.EXE".to_string()], ..State::default() };
        assert_eq!(info(&known, front(PAINT).as_ref(), [false; 3]).0.remembered, Some(true));
        // One of the same name is another program.
        assert_eq!(info(&known, front(OTHER_PAINT).as_ref(), [false; 3]).0.remembered, Some(false));

        // Renver found it without being told, so there is nothing to remember.
        assert_eq!(info(&recorded(PAINT, false, false), front(PAINT).as_ref(), [false; 3]).0.remembered, None);
    }

    #[test]
    fn a_picked_program_goes_before_the_one_below() {
        let (info, target) = info(&recorded(OTHER_PAINT, true, false), front(PAINT).as_ref(), [false; 3]);
        assert_eq!((info.picked.as_deref(), info.window, info.remembered), (Some("Paint"), None, Some(false)));
        assert_eq!(target, Some(PathBuf::from(OTHER_PAINT)));
    }

    #[test]
    fn without_a_program_there_are_no_buttons() {
        let (info, target) = info(&State::default(), None, [false; 3]);
        assert_eq!((info.window, info.picked, info.remembered, target), (None, None, None, None));
    }

    #[test]
    fn over_the_desktop_the_row_is_about_what_is_recorded() {
        let name = |info: &super::Info| info.window.as_ref().map(|(_, name)| name.clone());
        let mut state = recorded(OTHER_PAINT, false, true);
        state.games = vec![OTHER_PAINT.to_string()];
        let (listed, target) = info(&state, None, [false; 3]);
        assert_eq!((name(&listed).as_deref(), listed.picked, listed.remembered), (Some("Paint"), None, Some(true)));
        assert_eq!(target, Some(PathBuf::from(OTHER_PAINT)));

        // Taken out of `games`, it can be put back.
        let program = state.program.take().map(|program| Recorded { in_games: false, ..program });
        assert_eq!(info(&State { program, ..State::default() }, None, [false; 3]).0.remembered, Some(false));

        // One found through Steam has nothing to turn off.
        let (steam, _) = info(&recorded(OTHER_PAINT, false, false), None, [false; 3]);
        assert_eq!((name(&steam).as_deref(), steam.remembered), (Some("Paint"), None));

        // Another program below goes first.
        let (other, target) = info(&recorded(OTHER_PAINT, false, true), front(PAINT).as_ref(), [false; 3]);
        assert_eq!((other.window.map(|(id, _)| id), other.remembered), (Some(0x1234), Some(false)));
        assert_eq!(target, Some(PathBuf::from(PAINT)));
    }

    #[test]
    fn over_the_desktop_the_buttons_reach_what_is_recorded() {
        let (mut one, wishes) = overlay(None, recorded(OTHER_PAINT, false, true));
        one.act(vec![Effect::Forget("Paint".to_string()), Effect::Capture(0)]);
        assert_eq!(sent(&wishes), [format!("detect {OTHER_PAINT} false"), format!("record {OTHER_PAINT}")]);
    }

    #[test]
    fn the_buttons_reach_the_right_program() {
        let (mut one, wishes) = overlay(front(OTHER_PAINT), State::default());
        one.act(vec![Effect::Capture(0x1234), Effect::Remember("Paint".to_string())]);
        assert_eq!(sent(&wishes), [format!("record {OTHER_PAINT}"), format!("detect {OTHER_PAINT} true")]);

        let (mut one, wishes) = overlay(front(OTHER_PAINT), recorded(PAINT, true, true));
        one.act(vec![Effect::Forget("Paint".to_string()), Effect::Release]);
        assert_eq!(sent(&wishes), [format!("detect {PAINT} false"), "stop".to_string()]);
    }

    #[test]
    fn a_program_that_was_forgotten_while_recorded_can_be_remembered_again() {
        let mut state = recorded(PAINT, false, true);
        state.program.as_mut().unwrap().in_games = false;
        assert_eq!(info(&state, front(PAINT).as_ref(), [false; 3]).0.remembered, Some(false));
    }

    #[test]
    fn an_answer_after_closing_is_not_taken_for_heard() {
        let (mut one, wishes) = overlay(None, State::default());
        let answer = |wishes: &Receiver<Event>| match wishes.try_recv() {
            Ok(Event::Change(_, _, done)) => done(Err("it is read-only".to_string())),
            _ => panic!("no change"),
        };
        one.act(vec![Effect::Apply(Scope::InPlace)]);
        assert!(answer(&wishes));
        one.act(vec![Effect::ApplySoon(Scope::InPlace)]);
        one.finish();
        assert!(!answer(&wishes));
    }

    #[test]
    fn an_error_after_opening_is_told_as_such() {
        assert_eq!(trouble(false, "it crashed"), "The settings panel did not open: it crashed");
        assert_eq!(trouble(true, "it crashed"), "The settings panel closed: it crashed");
    }

    #[test]
    fn a_setting_is_written_once_it_rests() {
        let (mut one, wishes) = overlay(None, State::default());
        one.panel.config_mut().duration_secs = 45;
        one.act(vec![Effect::ApplySoon(Scope::InPlace)]);
        one.act(vec![Effect::ApplySoon(Scope::InPlace)]);
        assert!(one.deadline().is_some_and(|at| at > Instant::now()));
        one.wake();
        assert_eq!(sent(&wishes), Vec::<String>::new());
        one.apply_at = Some((Instant::now(), Scope::InPlace));
        one.wake();
        assert_eq!(sent(&wishes), ["change InPlace 45 s 60 fps"]);
        assert_eq!(one.deadline(), None);

        // Closing does not wait for the rest.
        one.act(vec![Effect::ApplySoon(Scope::InPlace)]);
        one.finish();
        assert_eq!(sent(&wishes).len(), 1);
    }

    #[test]
    fn a_change_that_clears_the_buffer_waits_for_a_yes() {
        let (mut one, wishes) = overlay(None, recorded(PAINT, false, false));
        one.panel.config_mut().fps = 30;
        // On its way since before the recording began.
        one.act(vec![Effect::Apply(Scope::All)]);
        assert_eq!(sent(&wishes), ["change InPlace 300 s 60 fps"]);
        one.act(vec![Effect::Restart]);
        assert_eq!(sent(&wishes), ["change All 300 s 30 fps"]);
        one.wake();
        // Nothing is left to apply.
        assert_eq!(one.panel.to_write(Scope::InPlace).fps, 30);
    }

    #[test]
    fn the_save_button_saves_and_close_closes() {
        let (mut one, wishes) = overlay(None, recorded(PAINT, false, false));
        assert_eq!(one.act(vec![Effect::SaveClip]), Flow::Redraw);
        assert_eq!(sent(&wishes), ["save"]);
        assert_eq!(one.act(vec![Effect::Close]), Flow::Close);
        assert!(one.returns_focus);
        one.link.send(News::Close);
        assert_eq!(one.wake(), Flow::Close);
    }

    #[test]
    fn a_hotkey_reaches_the_panel_while_it_waits_for_new_keys() {
        let (mut one, wishes) = overlay(None, State::default());
        one.input(Input::Key(KeyPress { key: Key::Other, mods: Mods::default(), name: "F5".to_string() }));
        assert!(!one.takes_keys.load(Ordering::Relaxed));
        one.panel.wait_for_save_key();
        one.input(Input::PointerLeave);
        assert!(one.takes_keys.load(Ordering::Relaxed));
        // The panel key cannot be the save key too.
        one.link.send(News::Press(Combo::parse("CTRL+F9").unwrap().unwrap()));
        one.wake();
        assert!(one.takes_keys.load(Ordering::Relaxed) && sent(&wishes).is_empty());
        // The present save key stays what it is.
        one.link.send(News::Press(Combo::parse("CTRL+F10").unwrap().unwrap()));
        assert_eq!(one.wake(), Flow::Redraw);
        assert!(!one.takes_keys.load(Ordering::Relaxed) && sent(&wishes).is_empty());
    }

    #[test]
    fn news_changes_the_picture_only_when_something_is_new() {
        let (mut one, _wishes) = overlay(front(PAINT), State::default());
        one.panel.take_stale();
        one.link.send(News::State(Box::default()));
        assert_eq!(one.wake(), Flow::Idle);
        one.link.send(News::State(Box::new(recorded(PAINT, true, false))));
        assert_eq!(one.wake(), Flow::Redraw);
        one.panel.take_stale();
        one.link.send(News::Note("saved a.mp4".to_string(), false));
        assert_eq!(one.wake(), Flow::Redraw);
    }
}
