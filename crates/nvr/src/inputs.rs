//! The input overlay: the keys and mouse buttons the player holds, drawn into
//! the recorded picture. The screen never shows it.
//!
//! On Linux the inputs come from `nvr-input-helper`, on Windows from Raw Input.
//! Both are read only while a recording runs with the overlay on.

#[cfg(not(windows))]
mod helper;
// Windows compiles this file from another folder, so each path is spelled out.
#[cfg_attr(windows, path = "inputs/picture.rs")]
pub mod picture;
#[cfg(windows)]
#[path = "../../nvr-windows/src/inputs.rs"]
pub mod raw;

use std::collections::VecDeque;
#[cfg(windows)]
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nvr_input_helper::{Message, WHEEL_DOWN, WHEEL_UP};

use crate::config::Theme;
#[cfg(not(windows))]
use crate::gl::Compositor;
#[cfg(windows)]
use crate::scale::Scaler as Compositor;
#[cfg(not(windows))]
use helper::Reader;
#[cfg(not(windows))]
pub use helper::installed;
#[cfg(windows)]
use raw::Reader;

/// How long a step of the wheel stays lit.
const WHEEL_GLOW: Duration = Duration::from_millis(150);

/// How long a movement of the mouse keeps showing, and the amount of it, in
/// the mouse's own steps, that gives a line of half the full length.
const MOTION_FADE: Duration = Duration::from_millis(30);
const MOTION_HALF: f32 = 60.0;
/// The overlay follows the time of the game's picture up to this age. The
/// picture of a window that stands still gets older and older.
const MAX_AGE: Duration = Duration::from_millis(100);
/// Messages that wait for their frame. More than this pile up only while no
/// frame is drawn.
const MAX_WAITING: usize = 1024;

/// What the overlay shows in one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Shown {
    inputs: u32,
    /// Where the mouse is going, as `picture::paint_motion` takes it.
    motion: [i8; 2],
}

/// What the reader has reported.
#[derive(Default)]
struct State {
    /// Messages that no frame has shown yet, with the time they came in.
    waiting: VecDeque<(Message, Instant)>,
    held: u32,
    /// Inputs that went down since the last frame, so that a press shorter
    /// than a frame still shows in one.
    tapped: u32,
    wheel: Option<(u32, Instant)>,
    /// The latest movement of the mouse, and when it was last counted. It
    /// fades with time, which makes it follow the speed of the mouse.
    motion: (f32, f32),
    moved: Option<Instant>,
    /// Why nothing is reported any more.
    problem: Option<String>,
}

impl State {
    fn fade(&mut self, now: Instant) {
        let since = self.moved.map_or(Duration::ZERO, |moved| now.saturating_duration_since(moved));
        self.moved = self.moved.max(Some(now));
        let left = (-since.as_secs_f32() / MOTION_FADE.as_secs_f32()).exp();
        self.motion = (self.motion.0 * left, self.motion.1 * left);
    }

    /// Keeps a message until the frame that it belongs to.
    fn queue(&mut self, message: Message, now: Instant) {
        self.waiting.push_back((message, now));
        if self.waiting.len() > MAX_WAITING
            && let Some((message, at)) = self.waiting.pop_front()
        {
            self.take(message, at);
        }
    }

    fn take(&mut self, message: Message, now: Instant) {
        self.fade(now);
        self.motion = (self.motion.0 + message.motion.0 as f32, self.motion.1 + message.motion.1 as f32);
        let wheel = message.state & (WHEEL_UP | WHEEL_DOWN);
        self.held = message.state & !wheel;
        self.tapped |= self.held;
        if wheel != 0 {
            self.wheel = Some((wheel, now));
        }
    }

    /// What to show in a frame whose picture is from `now`.
    fn frame(&mut self, now: Instant) -> Shown {
        while let Some((message, at)) = self.waiting.pop_front_if(|(_, at)| *at <= now) {
            self.take(message, at);
        }
        let wheel = self.wheel.filter(|(_, at)| now.saturating_duration_since(*at) < WHEEL_GLOW).map_or(0, |(wheel, _)| wheel);
        self.fade(now);
        // Grows ever slower, so that no mouse is too fast for it.
        let share = picture::FULL / (self.motion.0.hypot(self.motion.1) + MOTION_HALF);
        let motion = [self.motion.0, self.motion.1].map(|steps| (steps * share).round() as i8);
        Shown { inputs: self.held | std::mem::take(&mut self.tapped) | wheel, motion }
    }
}

/// The time whose inputs a frame shows.
fn moment(taken: Option<Instant>, now: Instant) -> Instant {
    taken.map_or(now, |taken| taken.min(now).max(now.checked_sub(MAX_AGE).unwrap_or(now)))
}

/// Where the overlay's corner goes on an axis of `frame` pixels, for a
/// position between 0 (left or top edge) and 100 (right or bottom edge).
fn offset(frame: u32, overlay: usize, position: u8) -> i32 {
    ((frame as f32 - overlay as f32).max(0.0) * position as f32 / 100.0).round() as i32
}

/// The overlay of one recording. It belongs to the video thread.
pub struct Overlay {
    frame: (u32, u32),
    /// The reader, or why there is none. Empty while the overlay is off.
    reader: Option<Result<Reader, String>>,
    /// The overlay without the mouse's movement. Empty until the first frame
    /// that shows the overlay.
    still: Option<picture::Still>,
    pixels: Vec<u32>,
    /// What `pixels` and the compositor's copy of them show.
    painted: Option<(Shown, Theme)>,
}

impl Overlay {
    pub fn new(width: u32, height: u32) -> Self {
        Self { frame: (width, height), reader: None, still: None, pixels: Vec::new(), painted: None }
    }

    /// Starts or stops the reader to match the setting. Returns why there is
    /// no overlay although it is on. The reader is not started again until
    /// the overlay is turned off and on, or a new recording starts.
    pub fn follow(&mut self, on: bool, #[cfg(windows)] game: &Arc<Mutex<Vec<u32>>>) -> Option<String> {
        if !on {
            self.reader = None;
            return None;
        }
        let reader = self.reader.get_or_insert_with(|| {
            Reader::start(
                #[cfg(windows)]
                game.clone(),
            )
        });
        if let Some(problem) = reader.as_ref().ok().and_then(|reader| reader.state.lock().unwrap().problem.take()) {
            *reader = Err(problem);
        }
        reader.as_ref().err().cloned()
    }

    /// Draws the overlay at `position` over the frame that `compositor` holds.
    /// `taken` says when the picture in it was taken, if that was not now.
    pub fn draw(&mut self, compositor: &mut Compositor, position: [u8; 2], theme: Theme, taken: Option<Instant>) {
        let Some(Ok(reader)) = &self.reader else { return };
        let shown = reader.state.lock().unwrap().frame(moment(taken, Instant::now()));
        let (width, height) = picture::size(self.frame.1);
        let fresh = self.painted != Some((shown, theme));
        if fresh {
            let still = self.still.get_or_insert_with(|| picture::Still::new(self.frame.1, theme));
            still.show(&mut self.pixels, shown.inputs, theme);
            picture::paint_motion(&mut self.pixels, self.frame.1, shown.motion, theme);
            self.painted = Some((shown, theme));
        }
        let at = (offset(self.frame.0, width, position[0]), offset(self.frame.1, height, position[1]));
        compositor.draw_over(fresh.then_some(&self.pixels), (width as i32, height as i32), at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(state: u32) -> Message {
        Message { state, motion: (0, 0) }
    }

    #[test]
    fn movement_points_the_right_way_and_fades() {
        let (mut state, now) = (State::default(), Instant::now());
        for step in 0..50 {
            state.take(Message { state: 0, motion: (-40, 20) }, now + Duration::from_millis(4 * step));
        }
        let end = now + Duration::from_millis(200);
        let [x, y] = state.frame(end).motion;
        assert!(x < -30 && y > 15 && (x as f32).hypot(y as f32) <= picture::FULL, "{x} {y}");
        assert_eq!(state.frame(end + Duration::from_millis(600)).motion, [0, 0]);
        // The fastest mouse there can be stays in range.
        state.take(Message { state: 0, motion: (i16::MIN, 0) }, end);
        state.take(Message { state: 0, motion: (i16::MIN, 0) }, end);
        assert_eq!(state.frame(end).motion, [-64, 0]);
    }

    #[test]
    fn a_frame_shows_what_was_held_when_its_picture_was_taken() {
        let (mut state, start) = (State::default(), Instant::now());
        let at = |ms: u64| start + Duration::from_millis(ms);
        state.queue(held(0b1), at(10));
        state.queue(held(0b10), at(30));
        assert_eq!(state.frame(at(5)).inputs, 0);
        assert_eq!(state.frame(at(20)).inputs, 0b1);
        assert_eq!(state.frame(at(30)).inputs, 0b10);
        // Nothing is lost when no frame is drawn for long.
        for _ in 0..3 * MAX_WAITING {
            state.queue(held(0b100), at(40));
        }
        assert_eq!(state.waiting.len(), MAX_WAITING);
        assert_eq!(state.frame(at(50)).inputs, 0b100);
    }

    #[test]
    fn an_old_picture_does_not_hold_the_overlay_back() {
        let now = Instant::now() + Duration::from_secs(10);
        let ago = |ms: u64| now - Duration::from_millis(ms);
        assert_eq!(moment(None, now), now);
        assert_eq!(moment(Some(ago(12)), now), ago(12));
        assert_eq!(moment(Some(ago(5000)), now), ago(100));
        assert_eq!(moment(Some(now + Duration::from_millis(3)), now), now);
    }

    #[test]
    fn a_press_shorter_than_a_frame_shows_in_one_frame() {
        let (mut state, now) = (State::default(), Instant::now());
        state.take(held(0b10), now);
        state.take(held(0), now);
        assert_eq!(state.frame(now).inputs, 0b10);
        assert_eq!(state.frame(now).inputs, 0);
        state.take(held(0b01), now);
        assert_eq!((state.frame(now).inputs, state.frame(now).inputs), (0b01, 0b01));
    }

    #[test]
    fn a_wheel_step_glows_for_a_moment_and_releases_nothing() {
        let (mut state, now) = (State::default(), Instant::now());
        state.take(held(0b1 | WHEEL_DOWN), now);
        assert_eq!(state.frame(now + Duration::from_millis(100)).inputs, 0b1 | WHEEL_DOWN);
        assert_eq!(state.frame(now + Duration::from_millis(200)).inputs, 0b1);
    }

    #[test]
    fn the_overlay_reaches_every_edge_and_never_leaves_the_frame() {
        assert_eq!((offset(1920, 440, 0), offset(1920, 440, 50), offset(1920, 440, 100)), (0, 740, 1480));
        assert_eq!(offset(400, 440, 100), 0);
    }
}
