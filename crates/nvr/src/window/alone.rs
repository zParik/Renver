//! Whether Hyprland draws the game's window and nothing else on a monitor.
//! While it does, the picture of the screen is the picture of that window,
//! and taking it from the screen spares Hyprland the drawing that a capture
//! of the window costs.
//!
//! Before every frame Hyprland decides whether one fullscreen window is alone
//! on a monitor, and then draws that window only: no panel, no notification,
//! no other window. `j/monitors` tells the decision of the last frame. The
//! answer is not tied to a picture, so a picture of the screen counts only
//! when Hyprland said "alone" without a break from a while before the picture
//! was read until after it was copied, and when no event came meanwhile that
//! can change what is drawn. In every doubt the answer is no.

use std::io::{ErrorKind, Read};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::ipc;

/// How long a window has to be alone before the screen stands in for it. A
/// frame that Hyprland decided on may not be on the screen yet.
const SETTLED: Duration = Duration::from_millis(250);
/// The longest time between two answers that still counts as no break.
const GAP: Duration = Duration::from_millis(50);
/// Time between two questions while no window is alone. Hyprland answers on
/// the thread that draws, so it is not asked for every frame without need.
const ASK_AGAIN: Duration = Duration::from_millis(200);
/// How long `Alone::held` waits for Hyprland's answer.
const ANSWER_WITHIN: Duration = Duration::from_millis(4);

/// The monitors with the window each one draws alone and with their colors,
/// and the two settings that change the picture of the screen but not that
/// of a window. Nothing
/// here changes anything in Hyprland.
const QUESTION: &str = "[[BATCH]]j/monitors;j/getoption decoration:screen_shader;j/getoption cursor:zoom_factor";
/// What Hyprland puts between the answers of a batch.
const BETWEEN_ANSWERS: &str = "\n\n\n";

/// Events that leave the picture of every monitor as it is.
const SAME_PICTURE: [&str; 10] =
    ["activewindow", "activewindowv2", "windowtitle", "windowtitlev2", "activelayout", "submap", "bell", "urgent", "screencast", "screencastv2"];

/// One entry of Hyprland's monitor list.
#[derive(Deserialize)]
struct Monitor {
    name: String,
    /// Address of the window that is drawn alone, in hexadecimal. 0 for none.
    solitary: String,
    /// 0 for a monitor that is not turned or mirrored.
    transform: i64,
    /// The colors Hyprland turns the picture into for this monitor: "srgb",
    /// "wide", "hdr" and more. "auto" in the config shows here as what it
    /// became.
    #[serde(rename = "colorManagementPreset")]
    colors: String,
    #[serde(rename = "sdrBrightness")]
    brightness: f64,
    #[serde(rename = "sdrSaturation")]
    saturation: f64,
}

impl Monitor {
    /// Whether the buffer of the screen holds the colors that a window's
    /// picture holds. With another preset, or with brightness or saturation
    /// set, it holds what the monitor needs.
    fn shows_plain_colors(&self) -> bool {
        self.colors == "srgb" && self.brightness == 1.0 && self.saturation == 1.0
    }
}

/// The answer to `j/getoption`.
#[derive(Deserialize)]
struct Setting {
    #[serde(default, rename = "str")]
    text: Option<String>,
    #[serde(default, rename = "float")]
    number: Option<f64>,
}

/// The window that Hyprland draws alone on monitor `name`, from its answer
/// to `QUESTION`. `None` also when the screen does not show the window as it
/// is, or when any part of the answer is not understood.
fn alone_on(answer: &str, name: &str) -> Option<u64> {
    let mut answers = answer.split(BETWEEN_ANSWERS);
    let monitors: Vec<Monitor> = serde_json::from_str(answers.next()?).ok()?;
    let shader: Setting = serde_json::from_str(answers.next()?).ok()?;
    let zoom: Setting = serde_json::from_str(answers.next()?).ok()?;
    if !matches!(shader.text.as_deref(), Some("" | "[[EMPTY]]")) || zoom.number != Some(1.0) {
        return None;
    }
    // The picture of a turned monitor lies on its side in the screen's buffer.
    let monitor = monitors.iter().find(|monitor| monitor.name == name && monitor.transform == 0 && monitor.shows_plain_colors())?;
    u64::from_str_radix(monitor.solitary.trim_start_matches("0x"), 16).ok().filter(|window| *window != 0)
}

/// Whether the line `event` of Hyprland's event socket tells of something
/// that can change what a monitor shows. An unknown event can.
fn changes_picture(event: &str) -> bool {
    !SAME_PICTURE.contains(&event.split(">>").next().unwrap_or(event))
}

/// Takes the whole lines out of `unread`, and says whether one of them
/// changes the picture.
fn lines_change_picture(unread: &mut Vec<u8>) -> bool {
    let Some(end) = unread.iter().rposition(|byte| *byte == b'\n') else { return false };
    let whole: Vec<u8> = unread.drain(..=end).collect();
    String::from_utf8_lossy(&whole).lines().any(changes_picture)
}

/// Hyprland's event socket.
struct Events {
    path: PathBuf,
    socket: Option<UnixStream>,
    /// The start of a line whose end has not come yet.
    unread: Vec<u8>,
}

impl Events {
    /// Whether nothing happened since the last call that can change a
    /// picture. False also when that is not known: at the first call, and
    /// when the socket broke.
    fn quiet(&mut self) -> bool {
        let Some(socket) = &mut self.socket else {
            self.unread.clear();
            self.socket = UnixStream::connect(&self.path).ok().filter(|socket| socket.set_nonblocking(true).is_ok());
            return false;
        };
        let mut buffer = [0u8; 4096];
        loop {
            match socket.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => self.unread.extend_from_slice(&buffer[..count]),
                Err(error) if error.kind() == ErrorKind::WouldBlock => return !lines_change_picture(&mut self.unread),
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        // Hyprland closes the socket of a reader that fell behind.
        self.socket = None;
        false
    }
}

/// The time over which Hyprland said without a break that it draws one
/// window alone.
#[derive(Default)]
struct Span {
    window: u64,
    /// When the first answer of the span had come.
    since: Option<Instant>,
    /// When the last question of the span was asked.
    until: Option<Instant>,
    /// When the last question with any answer was asked.
    asked: Option<Instant>,
}

impl Span {
    /// Takes the answer to the question of `asked` that came at `answered`:
    /// the window that is alone, `None` for none or for an answer that
    /// cannot be relied on.
    fn answer(&mut self, asked: Instant, answered: Instant, alone: Option<u64>) {
        self.asked = Some(asked);
        let goes_on = self.window == alone.unwrap_or(0) && self.until.is_some_and(|until| asked.saturating_duration_since(until) <= GAP);
        match alone {
            Some(_) if goes_on => self.until = Some(asked),
            Some(window) => (self.window, self.since, self.until) = (window, Some(answered), Some(asked)),
            None => (self.since, self.until) = (None, None),
        }
    }

    /// Whether it is time for another question. While a window is alone, a
    /// pause between two would end the span.
    fn is_due(&self, now: Instant) -> bool {
        self.until.is_some() || self.asked.is_none_or(|asked| now.saturating_duration_since(asked) >= ASK_AGAIN)
    }

    /// Whether `window` was alone from `SETTLED` before `from` until `to`.
    fn covers(&self, window: u64, from: Instant, to: Instant) -> bool {
        self.window == window && self.since.is_some_and(|since| since + SETTLED <= from) && self.until.is_some_and(|until| until >= to)
    }
}

/// Asks Hyprland on a thread of its own, so that a slow answer holds up no
/// frame for longer than `ANSWER_WITHIN`. The thread ends when this is
/// dropped.
pub struct Alone {
    span: Arc<(Mutex<Span>, Condvar)>,
    ask: Sender<()>,
}

impl Alone {
    /// Watches the monitor `name` of the Hyprland this process runs under.
    pub fn watch(name: String) -> Option<Self> {
        let folder = ipc::hyprland_dir()?;
        let (ask, asked) = mpsc::channel::<()>();
        let span = Arc::new((Mutex::new(Span::default()), Condvar::new()));
        let theirs = span.clone();
        std::thread::spawn(move || {
            let requests = folder.join(".socket.sock");
            let mut events = Events { path: folder.join(".socket2.sock"), socket: None, unread: Vec::new() };
            while asked.recv().is_ok() {
                // One answer serves all who asked before the question.
                while asked.try_recv().is_ok() {}
                let before = Instant::now();
                let answer = ipc::exchange(&requests, QUESTION).ok();
                let after = Instant::now();
                // Hyprland writes an event before it draws what the event
                // tells of, so it is here before an answer from after that.
                let quiet = events.quiet();
                let alone = answer.filter(|_| quiet).and_then(|answer| alone_on(&answer, &name));
                theirs.0.lock().unwrap().answer(before, after, alone);
                theirs.1.notify_all();
            }
        });
        Some(Self { span, ask })
    }

    /// Asks Hyprland once more. Without questions nothing is known.
    pub fn ask(&self) {
        if self.span.0.lock().unwrap().is_due(Instant::now()) {
            let _ = self.ask.send(());
        }
    }

    /// Whether `window` has been alone long enough that pictures of the
    /// screen can stand in for it.
    pub fn settled(&self, window: u64) -> bool {
        let span = self.span.0.lock().unwrap();
        span.until.is_some_and(|until| until.elapsed() <= GAP && span.covers(window, until, until))
    }

    /// Whether a picture of the screen shows `window` and nothing else, else
    /// why that is not known. The picture was read from `from` on and is a
    /// copy of the caller's own by now. Asks Hyprland and waits a moment for
    /// the answer.
    pub fn held(&self, window: u64, from: Instant) -> Result<(), &'static str> {
        let to = Instant::now();
        let _ = self.ask.send(());
        let waiting = |span: &mut Span| span.asked.is_none_or(|asked| asked < to);
        let (mut span, _) = self.span.1.wait_timeout_while(self.span.0.lock().unwrap(), ANSWER_WITHIN, waiting).unwrap();
        if span.covers(window, from, to) {
            return Ok(());
        }
        let late = waiting(&mut span);
        // Also after a late answer the window has to settle again.
        (span.since, span.until) = (None, None);
        Err(if late { "Hyprland did not answer in time" } else { "Hyprland draws more than the game" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONITORS: &str = r#"[{"id": 0, "name": "HDMI-A-3", "transform": 0, "solitary": "55707806e560", "solitaryBlockedBy": null, "colorManagementPreset": "srgb", "sdrBrightness": 1.00, "sdrSaturation": 1.00}, {"id": 1, "name": "eDP-1", "transform": 0, "solitary": "0", "solitaryBlockedBy": ["WINDOWED", "CANDIDATE"], "colorManagementPreset": "srgb", "sdrBrightness": 1.00, "sdrSaturation": 1.00}]"#;
    const NO_SHADER: &str = r#"{"option": "decoration:screen_shader", "str": "[[EMPTY]]", "set": false }"#;
    const NO_ZOOM: &str = r#"{"option": "cursor:zoom_factor", "float": 1.000000, "set": false }"#;

    fn answer(parts: [&str; 3]) -> String {
        parts.join(BETWEEN_ANSWERS)
    }

    #[test]
    fn the_window_that_is_alone_is_read_from_the_answer() {
        let whole = answer([MONITORS, NO_SHADER, NO_ZOOM]);
        assert_eq!(alone_on(&whole, "HDMI-A-3"), Some(0x55707806e560));
        assert_eq!(alone_on(&whole, "eDP-1"), None);
        assert_eq!(alone_on(&whole, "DP-1"), None);
    }

    #[test]
    fn a_shader_a_zoom_or_an_odd_answer_means_not_alone() {
        let shader = r#"{"option": "decoration:screen_shader", "str": "/home/me/night.frag", "set": true }"#;
        let zoom = r#"{"option": "cursor:zoom_factor", "float": 1.500000, "set": true }"#;
        assert_eq!(alone_on(&answer([MONITORS, shader, NO_ZOOM]), "HDMI-A-3"), None);
        assert_eq!(alone_on(&answer([MONITORS, NO_SHADER, zoom]), "HDMI-A-3"), None);
        assert_eq!(alone_on(&answer([MONITORS, "no such option", NO_ZOOM]), "HDMI-A-3"), None);
        assert_eq!(alone_on(&answer([MONITORS, NO_ZOOM, NO_SHADER]), "HDMI-A-3"), None);
        assert_eq!(alone_on(MONITORS, "HDMI-A-3"), None);
        assert_eq!(alone_on("unknown request", "HDMI-A-3"), None);
        // A Hyprland from before it told which window is alone.
        assert_eq!(alone_on(&answer([r#"[{"id": 0, "name": "HDMI-A-3", "transform": 0, "colorManagementPreset": "srgb", "sdrBrightness": 1.00, "sdrSaturation": 1.00}]"#, NO_SHADER, NO_ZOOM]), "HDMI-A-3"), None);
        let turned = MONITORS.replacen(r#""transform": 0"#, r#""transform": 1"#, 1);
        assert_eq!(alone_on(&answer([&turned, NO_SHADER, NO_ZOOM]), "HDMI-A-3"), None);
    }

    #[test]
    fn other_colors_on_the_monitor_mean_not_alone() {
        let plain = r#""colorManagementPreset": "srgb", "sdrBrightness": 1.00, "sdrSaturation": 1.00"#;
        for other in [
            r#""colorManagementPreset": "hdr", "sdrBrightness": 1.00, "sdrSaturation": 1.00"#,
            r#""colorManagementPreset": "wide", "sdrBrightness": 1.00, "sdrSaturation": 1.00"#,
            r#""colorManagementPreset": "srgb", "sdrBrightness": 1.20, "sdrSaturation": 1.00"#,
            r#""colorManagementPreset": "srgb", "sdrBrightness": 1.00, "sdrSaturation": 0.90"#,
            // A Hyprland that does not tell the colors.
            r#""sdrBrightness": 1.00, "sdrSaturation": 1.00"#,
            r#""colorManagementPreset": "srgb""#,
        ] {
            let monitors = MONITORS.replacen(plain, other, 1);
            assert_eq!(alone_on(&answer([&monitors, NO_SHADER, NO_ZOOM]), "HDMI-A-3"), None, "{other}");
        }
    }

    #[test]
    fn only_events_that_draw_nothing_keep_the_picture() {
        for event in ["windowtitle>>55707806e560", "activewindowv2>>55707806e560", "activelayout>>keyboard,English (US)", "screencast>>1,1"] {
            assert!(!changes_picture(event), "{event}");
        }
        for event in ["openlayer>>notifications", "closelayer>>notifications", "openwindow>>1,2,chat,Chat", "workspace>>2", "fullscreen>>0", "activespecial>>special,HDMI-A-3", "something new>>1", ""] {
            assert!(changes_picture(event), "{event}");
        }
    }

    #[test]
    fn events_are_read_line_by_line() {
        let mut unread = b"windowtitle>>1\nopenla".to_vec();
        assert!(!lines_change_picture(&mut unread));
        assert_eq!(unread, b"openla");
        unread.extend_from_slice(b"yer>>notifications\nbell");
        assert!(lines_change_picture(&mut unread));
        assert_eq!(unread, b"bell");
        assert!(!lines_change_picture(&mut unread));
    }

    #[test]
    fn questions_are_rare_until_a_window_is_alone() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut span = Span::default();
        assert!(span.is_due(at(0)));
        span.answer(at(0), at(1), None);
        assert!(!span.is_due(at(16)));
        assert!(span.is_due(at(200)));
        span.answer(at(200), at(201), Some(7));
        assert!(span.is_due(at(216)));
        span.answer(at(216), at(217), None);
        assert!(!span.is_due(at(232)));
    }

    #[test]
    fn a_picture_counts_only_inside_a_span_without_a_break() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut span = Span::default();
        // Asked every 16 ms, answered 1 ms later, alone from the start.
        for ms in (0..=320).step_by(16) {
            span.answer(at(ms), at(ms + 1), Some(7));
        }
        // Not before the window was alone for `SETTLED`.
        assert!(!span.covers(7, at(200), at(204)));
        assert!(span.covers(7, at(251), at(320)));
        // Not another window, and not past the last question.
        assert!(!span.covers(8, at(251), at(320)));
        assert!(!span.covers(7, at(251), at(321)));

        // Something else was drawn: the time starts over.
        span.answer(at(336), at(337), None);
        assert!(!span.covers(7, at(251), at(320)));
        span.answer(at(352), at(353), Some(7));
        assert!(!span.covers(7, at(352), at(352)));
        for ms in (368..=640).step_by(16) {
            span.answer(at(ms), at(ms + 1), Some(7));
        }
        assert!(!span.covers(7, at(600), at(640)));
        assert!(span.covers(7, at(603), at(640)));

        // So it does after a time without questions, and for another window.
        span.answer(at(700), at(701), Some(7));
        assert!(!span.covers(7, at(700), at(700)));
        for ms in (716..=1100).step_by(16) {
            span.answer(at(ms), at(ms + 1), Some(7));
        }
        assert!(span.covers(7, at(1000), at(1100)));
        span.answer(at(1116), at(1117), Some(9));
        assert!(!span.covers(7, at(1000), at(1100)));
        assert!(!span.covers(9, at(1116), at(1116)));
    }
}
