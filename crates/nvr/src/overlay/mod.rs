//! `nvr overlay`: the settings panel that opens on top of the game.
//!
//! The panel (`panel`) is drawn with the program's own drawing code
//! (`canvas`) into a surface that a windowing backend provides (`surface`).
//! This module connects the panel to the config file and to the daemon.

mod backend;
pub mod copy;
mod wayland;

use nvr_core::lang;
use nvr_core::overlay::accent::Accent;
use nvr_core::overlay::{panel, surface};
use nvr_core::said::Said;

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nvr_core::voice::{self, Dictation, Recording, Told};
use panel::{Daemon, Effect, Info, Panel, Spoken};
use backend::Options;
use surface::{App, Damage, Flow, Frame, Input, Key, KeyPress};

use crate::config::{Config, Scope};
use crate::ipc;
use crate::keys::Mods;
use crate::log;
use crate::voice::capture;

/// How often the panel asks the daemon what it is doing.
const POLL: Duration = Duration::from_secs(1);
/// How long a setting has to rest before it is written, so that a held arrow
/// key or a dragged slider is not one write per step.
const SETTLE: Duration = Duration::from_millis(300);
/// How long opening the panel waits for the daemon's first answer.
const FIRST_ANSWER: Duration = Duration::from_millis(150);

/// Where a bug is reported.
const REPORT: &str = "https://github.com/zParik/Renver/issues/new";

/// An answer from the daemon, by the request that it answers.
enum Reply {
    Info(Result<String, String>),
    /// To `retune` (the mode or the in-place settings) or `reload` (all of
    /// them, with a restart or a stop where one is needed). Holds the settings
    /// of a `reload`.
    Applied(Option<Box<Config>>, Result<String, String>),
    Saved(Result<String, String>),
    /// To a request that changes what the daemon does.
    Done(Result<String, String>),
    /// From the thread that records the phrase, with the number of its
    /// recording.
    Phrase(u32, Told),
    /// To `hush`. Nothing follows from it.
    Hushed,
}

/// The socket that makes `nvr overlay` a switch: while a panel is open it
/// listens here, and a second `nvr overlay` connects to tell it to close.
fn switch_path() -> PathBuf {
    ipc::runtime_dir().join("nvr-overlay.sock")
}

/// Takes the switch. `None` when a panel was open; it has been told to close.
fn take_switch(path: &Path) -> Result<Option<UnixListener>, String> {
    let listener = ipc::claim(path)?;
    if let Some(listener) = &listener {
        listener.set_nonblocking(true).map_err(|e| format!("cannot use {}: {e}", path.display()))?;
    }
    Ok(listener)
}

/// Reads the `NVR_OVERLAY_TEST` developer setting:
/// `<output>:<keyboard|nokeyboard>:<milliseconds until the panel closes, 0 for never>[:<keys>]`.
/// The keys are pressed once the panel is shown, for example `tab,home,right`.
fn test_setting(value: &str) -> Option<(Options, Option<Duration>, Vec<Input>)> {
    let mut fields = value.split(':');
    let output = fields.next().filter(|name| !name.is_empty()).map(str::to_string);
    let no_keyboard = fields.next()? == "nokeyboard";
    let lifetime = fields.next()?.parse().ok().filter(|ms| *ms > 0).map(Duration::from_millis);
    let keys = fields.next().unwrap_or_default().split(',').filter_map(|name| {
        let key = match name {
            "tab" => Key::Tab,
            "backtab" => Key::BackTab,
            "left" => Key::Left,
            "right" => Key::Right,
            "down" => Key::Down,
            "home" => Key::Home,
            "end" => Key::End,
            "enter" => Key::Enter,
            _ => return None,
        };
        Some(Input::Key(KeyPress { key, mods: Mods::default(), name: String::new() }))
    });
    Some((Options { output, no_keyboard }, lifetime, keys.collect()))
}

struct Overlay {
    panel: Panel,
    switch: UnixListener,
    replies: Receiver<Reply>,
    answer: Sender<Reply>,
    /// A request thread writes to `waker` when its reply is ready.
    woken: UnixStream,
    waker: Arc<UnixStream>,
    /// When the changed settings are written, and which of them.
    apply_at: Option<(Instant, Scope)>,
    poll_at: Instant,
    /// An `info` request is on its way.
    polling: bool,
    /// Requests that have to reach the daemon even when the panel closes.
    reloads: Vec<JoinHandle<()>>,
    /// What records the phrase. The number tells its messages from those of
    /// a recording that was stopped.
    recording: Option<Dictation>,
    recordings: u32,
    close_at: Option<Instant>,
    /// Key presses from the developer setting, until the panel is shown.
    script: Vec<Input>,
}

impl Overlay {
    fn new(config: Config, switch: UnixListener, lifetime: Option<Duration>, script: Vec<Input>) -> Result<Self, String> {
        let pair = UnixStream::pair().and_then(|(woken, waker)| {
            woken.set_nonblocking(true)?;
            waker.set_nonblocking(true)?;
            Ok((woken, Arc::new(waker)))
        });
        let (woken, waker) = pair.map_err(|e| format!("cannot create a socket pair: {e}"))?;
        let (answer, replies) = mpsc::channel();
        let now = Instant::now();
        if let Some(note) = lang::unknown_note(&config.language) {
            log!("{note}");
        }
        let system = lang::system_from_env(|name| std::env::var(name).ok());
        let mut overlay = Self {
            panel: Panel::with_system(config, system),
            switch,
            replies,
            answer,
            woken,
            waker,
            apply_at: None,
            poll_at: now,
            polling: false,
            reloads: Vec::new(),
            recording: None,
            recordings: 0,
            close_at: lifetime.map(|lifetime| now + lifetime),
            script,
        };
        overlay.panel.set_phrase(kept());
        overlay.panel.set_matugen_accent(Accent::of_matugen());
        // The first frame should show the daemon's state, not a guess.
        overlay.poll();
        if let Ok(reply) = overlay.replies.recv_timeout(FIRST_ANSWER) {
            overlay.take(reply);
        }
        Ok(overlay)
    }

    /// Sends `command` to the daemon on a thread of its own, so that a slow
    /// answer does not freeze the panel.
    fn ask(&self, command: impl Into<String>, reply: impl FnOnce(Result<String, String>) -> Reply + Send + 'static) -> JoinHandle<()> {
        let (answer, waker, command) = (self.answer.clone(), self.waker.clone(), command.into());
        std::thread::spawn(move || {
            let _ = answer.send(reply(ipc::request(&command)));
            let _ = (&*waker).write(&[0]);
        })
    }

    fn poll(&mut self) {
        if !self.polling {
            self.polling = true;
            self.ask("info", Reply::Info);
        }
        self.poll_at = Instant::now() + POLL;
    }

    fn take(&mut self, reply: Reply) {
        match reply {
            Reply::Info(answer) => {
                self.polling = false;
                self.panel.set_daemon(match answer {
                    Ok(info) => Daemon::Running(Info::parse(&info)),
                    Err(_) => Daemon::NotRunning,
                });
            }
            Reply::Applied(sent, answer) => {
                match answer {
                    Ok(done) => self.panel.set_note(&done, false),
                    // The headline already says so. The file is written, and
                    // the daemon reads it when it starts.
                    Err(error) if error == ipc::NOT_RUNNING => {}
                    // The daemon did not take the settings. Staged ones stay
                    // staged, so the panel loses nothing.
                    Err(error) => {
                        self.panel.set_note(&error, true);
                        return self.poll();
                    }
                }
                if let Some(config) = sent {
                    self.panel.mark_applied(&config);
                }
                // The daemon's state changed with its settings.
                self.poll();
            }
            Reply::Saved(answer) => self.note(answer),
            Reply::Done(answer) => {
                self.note(answer);
                self.poll();
            }
            // From a recording that was stopped since.
            Reply::Phrase(number, _) if number != self.recordings || self.recording.is_none() => {}
            Reply::Phrase(_, Told::Step(step)) => {
                self.hush();
                self.panel.set_phrase(Spoken::Recording(step));
            }
            Reply::Hushed => {}
            Reply::Phrase(_, Told::Takes(takes)) => {
                self.recording = None;
                let kept = voice::keep(&voice::path(), &takes);
                // The daemon listens for the new phrase from now on.
                if kept.is_ok() {
                    self.reloads.push(self.ask("retune", |answer| Reply::Applied(None, answer)));
                }
                self.panel.set_phrase(Spoken::of(kept));
            }
            Reply::Phrase(_, Told::Failed(error)) => {
                self.recording = None;
                self.panel.set_phrase(Spoken::Failed(error));
            }
        }
    }

    /// Keeps the daemon from saving a clip for some seconds when it hears
    /// the phrase: it is said to be recorded. Asked again with each step.
    fn hush(&self) {
        self.ask("hush", |_| Reply::Hushed);
    }

    /// Records the phrase with the microphone. The panel hears of each step.
    fn record_phrase(&mut self) {
        self.hush();
        self.recordings += 1;
        let (answer, waker, number) = (self.answer.clone(), self.waker.clone(), self.recordings);
        self.panel.set_phrase(Spoken::Recording(Recording::new().step()));
        self.recording = Some(Dictation::start(capture, move |told| {
            let _ = answer.send(Reply::Phrase(number, told));
            let _ = (&*waker).write(&[0]);
        }));
    }

    fn note(&mut self, answer: Result<String, String>) {
        let failed = answer.is_err();
        self.panel.set_note(&answer.unwrap_or_else(|error| error), failed);
    }

    /// Writes the settings in `scope` and has the daemon read them. Only a
    /// `confirmed` write may reach a daemon that records with settings that
    /// restart the recording: anything else is held back as staged.
    fn apply(&mut self, scope: Scope, confirmed: bool) {
        let scope = match scope {
            // The mode goes out by itself. A write that waits to settle
            // keeps waiting.
            Scope::Mode => scope,
            // A write that waited to settle goes out with this one.
            _ => match self.apply_at.take() {
                Some((_, Scope::All)) => Scope::All,
                _ => scope,
            },
        };
        let scope = if scope == Scope::All && !confirmed && self.panel.hold() { Scope::InPlace } else { scope };
        let config = self.panel.to_write(scope);
        match (config.save(scope), scope) {
            (Ok(()), Scope::Mode | Scope::InPlace) => self.reloads.push(self.ask("retune", |answer| Reply::Applied(None, answer))),
            (Ok(()), Scope::All) => self.reloads.push(self.ask("reload", |answer| Reply::Applied(Some(Box::new(config)), answer))),
            (Err(error), _) => self.panel.set_note(&error, true),
        }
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
                    self.panel.set_note(&Said::Saving.english(), false);
                    self.ask("save", Reply::Saved);
                }
                Effect::Film => self.reloads.push(self.ask("record", Reply::Done)),
                Effect::CancelCopies => {
                    self.reloads.push(self.ask("cancel-copies", Reply::Done));
                }
                Effect::Capture(id) => self.reloads.push(self.ask(format!("capture {id:x}"), Reply::Done)),
                Effect::Remember(name) => self.reloads.push(self.ask(format!("remember {name}"), Reply::Done)),
                Effect::Forget(name) => self.reloads.push(self.ask(format!("forget {name}"), Reply::Done)),
                Effect::Release => self.reloads.push(self.ask("release", Reply::Done)),
                Effect::RecordPhrase => self.record_phrase(),
                Effect::StopPhrase => {
                    self.recording = None;
                    self.panel.set_phrase(kept());
                }
                // The browser opens below the panel, so the panel goes.
                Effect::Report => match Command::new("xdg-open").arg(REPORT).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
                    Ok(_) => return Flow::Close,
                    Err(_) => self.panel.set_note(&format!("No browser could be opened. Report it at {REPORT}"), true),
                },
                Effect::Close => return Flow::Close,
            }
        }
        if self.panel.take_stale() { Flow::Redraw } else { Flow::Idle }
    }

    /// Finishes what closing the panel cut short.
    fn finish(mut self) {
        // A change that was still settling is written. Staged settings are
        // not: closing the panel drops them.
        if let Some((_, scope)) = self.apply_at {
            self.apply(scope, false);
        }
        self.recording = None;
        for reload in self.reloads {
            let _ = reload.join();
        }
    }
}

/// What there is of the phrase that saves a clip, by its file.
fn kept() -> Spoken {
    Spoken::of(voice::load(&voice::path()))
}

impl App for Overlay {
    fn resize(&mut self, width: f32, height: f32) {
        self.panel.resize(width, height);
        for input in std::mem::take(&mut self.script) {
            let effects = self.panel.input(input);
            self.act(effects);
        }
    }

    fn draw(&mut self, frame: &mut Frame) -> Option<Damage> {
        self.panel.take_stale();
        self.panel.paint(frame)
    }

    fn input(&mut self, input: Input) -> Flow {
        let effects = self.panel.input(input);
        self.act(effects)
    }

    fn wake_fds(&self) -> Vec<RawFd> {
        vec![self.woken.as_raw_fd(), self.switch.as_raw_fd()]
    }

    fn deadline(&self) -> Option<Instant> {
        let poll = (!self.polling).then_some(self.poll_at);
        [self.apply_at.map(|(at, _)| at), poll, self.close_at].into_iter().flatten().min()
    }

    fn wake(&mut self) -> Flow {
        let mut drained = [0u8; 64];
        while self.woken.read(&mut drained).is_ok_and(|read| read > 0) {}
        // A second `nvr overlay` knocked.
        if self.switch.accept().is_ok() {
            return Flow::Close;
        }
        while let Ok(reply) = self.replies.try_recv() {
            self.take(reply);
        }
        let now = Instant::now();
        if self.close_at.is_some_and(|at| at <= now) {
            return Flow::Close;
        }
        if let Some((_, scope)) = self.apply_at.filter(|(at, _)| *at <= now) {
            self.apply(scope, false);
        }
        if self.poll_at <= now {
            self.poll();
        }
        self.act(Vec::new())
    }

    fn wants_all_keys(&self) -> bool {
        self.panel.captures_keys()
    }
}

/// Opens the panel, or closes the one that is open.
pub fn run() -> Result<(), String> {
    let path = switch_path();
    let Some(switch) = take_switch(&path)? else { return Ok(()) };
    let shown = (|| {
        let (options, lifetime, script) = std::env::var("NVR_OVERLAY_TEST").ok().and_then(|value| test_setting(&value)).unwrap_or_default();
        let mut overlay = Overlay::new(Config::load()?, switch, lifetime, script)?;
        let outcome = backend::open(&options).and_then(|backend| backend.run(&mut overlay));
        Ok::<_, String>((overlay, outcome))
    })();
    // The switch is free again before anything that can take a while.
    let _ = std::fs::remove_file(&path);
    let (overlay, outcome) = shown?;
    overlay.finish();
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_overlay_finds_the_first_and_knocks() {
        let path = std::env::temp_dir().join(format!("nvr-overlay-test-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let first = take_switch(&path).unwrap().expect("nothing listens yet");
        assert!(first.accept().is_err(), "nobody knocked yet");
        assert!(take_switch(&path).unwrap().is_none(), "the second one finds the first");
        assert!(first.accept().is_ok(), "and the first one hears it");
        // A socket file that nobody listens on is taken over.
        drop(first);
        assert!(take_switch(&path).unwrap().is_some());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_developer_setting_names_an_output_a_lifetime_and_keys() {
        let (options, lifetime, keys) = test_setting("HEADLESS-2:nokeyboard:2500:tab,home,right").unwrap();
        assert_eq!(options, Options { output: Some("HEADLESS-2".to_string()), no_keyboard: true });
        assert_eq!(lifetime, Some(Duration::from_millis(2500)));
        let pressed: Vec<Key> = keys.iter().map(|input| if let Input::Key(press) = input { press.key } else { Key::Other }).collect();
        assert_eq!(pressed, [Key::Tab, Key::Home, Key::Right]);

        let (options, lifetime, keys) = test_setting(":keyboard:0").unwrap();
        assert_eq!((options, lifetime, keys.len()), (Options::default(), None, 0));
        assert!(test_setting("HEADLESS-2").is_none());
    }
}
