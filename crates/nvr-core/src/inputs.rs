//! The input overlay: the keys and mouse buttons the player holds, drawn into
//! the recorded picture. The screen never shows it.
//!
//! On Linux the inputs come from `nvr-input-helper`, on Windows from Raw Input.
//! Both are read only while a recording runs with the overlay on.

pub mod layout;
pub mod picture;
pub mod track;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nvr_input_helper::{Message, WHEEL_DOWN, WHEEL_UP};

use crate::config::{Colors, InputOverlay};
use layout::Layout;

/// What reads the inputs on this system, until it is dropped.
pub trait Reader {
    fn state(&self) -> &Mutex<State>;
}

/// The frame that is being put together, on the graphics card.
pub trait Compositor {
    /// Draws `size` pixels over the frame, with their corner `at`. Without
    /// `pixels` it draws the ones from the last call again. With them comes
    /// the part that differs from the last call: its left and top edge, its
    /// width and its height.
    fn draw_over(&mut self, pixels: Option<(&Vec<u32>, [usize; 4])>, size: (i32, i32), at: (i32, i32));
}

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
pub struct Shown {
    /// Held ones, and steps of the wheel, as the bits of a [`Message`].
    pub inputs: u128,
    /// Where the mouse is going, up to `picture::FULL` to the right and down.
    pub motion: [i8; 2],
}

/// What the reader has reported.
#[derive(Default)]
pub struct State {
    /// Messages that no frame has shown yet, with the time they came in.
    waiting: VecDeque<(Message, Instant)>,
    held: u128,
    /// Inputs that went down since the last frame, so that a press shorter
    /// than a frame still shows in one.
    tapped: u128,
    wheel: Option<(u128, Instant)>,
    /// The latest movement of the mouse, and when it was last counted. It
    /// fades with time, which makes it follow the speed of the mouse.
    motion: (f32, f32),
    moved: Option<Instant>,
    /// Why nothing is reported any more.
    problem: Option<String>,
}

impl State {
    /// The state of a reader that reports nothing any more.
    pub fn failed(problem: String) -> Self {
        Self { problem: Some(problem), ..Self::default() }
    }

    fn fade(&mut self, now: Instant) {
        let since = self.moved.map_or(Duration::ZERO, |moved| now.saturating_duration_since(moved));
        self.moved = self.moved.max(Some(now));
        let left = (-since.as_secs_f32() / MOTION_FADE.as_secs_f32()).exp();
        self.motion = (self.motion.0 * left, self.motion.1 * left);
    }

    /// Keeps a message until the frame that it belongs to.
    pub fn queue(&mut self, message: Message, now: Instant) {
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
    pub fn frame(&mut self, now: Instant) -> Shown {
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
pub struct Overlay<R> {
    frame: (u32, u32),
    /// The keys that are shown and read. Empty while the overlay is off.
    layout: Option<Arc<Layout>>,
    /// The reader, or why there is none. Empty while the overlay is off.
    reader: Option<Result<R, String>>,
    /// The overlay without the mouse's movement. Empty until the first frame
    /// that shows the overlay.
    still: Option<picture::Still>,
    pixels: Vec<u32>,
    /// What `pixels` and the compositor's copy of them show.
    painted: Option<(Shown, Colors)>,
}

impl<R: Reader> Overlay<R> {
    pub fn new(width: u32, height: u32) -> Self {
        Self { frame: (width, height), layout: None, reader: None, still: None, pixels: Vec::new(), painted: None }
    }

    /// Starts the reader with `start`, which gets the inputs to read, or stops
    /// it, to match the setting. Returns why there is no overlay although it is
    /// on. The reader is not started again until the overlay is turned off and
    /// on or gets another layout, or a new recording starts.
    pub fn follow(&mut self, setting: Option<&InputOverlay>, start: impl FnOnce(u128) -> Result<R, String>) -> Option<String> {
        let layout = setting.and_then(|overlay| overlay.layout.as_ref().ok());
        if self.layout.as_ref() != layout {
            // The old reader is gone before the next one starts.
            (self.reader, self.still, self.painted) = (None, None, None);
            self.layout = layout.cloned();
        }
        let Some(layout) = layout else { return setting.and_then(|overlay| overlay.layout.as_ref().err().cloned()) };
        let start = || start(layout.inputs());
        let reader = self.reader.get_or_insert_with(start);
        if let Some(problem) = reader.as_ref().ok().and_then(|reader| reader.state().lock().unwrap().problem.take()) {
            *reader = Err(problem);
        }
        reader.as_ref().err().cloned()
    }

    /// What the overlay shows in the next frame, if there is one. `taken` says
    /// when the picture in the frame was taken, if that was not now.
    pub fn shown(&self, taken: Option<Instant>) -> Option<Shown> {
        let (layout, reader) = (self.layout.as_ref()?, self.reader.as_ref()?.as_ref().ok()?);
        Some(layout.seen(reader.state().lock().unwrap().frame(moment(taken, Instant::now()))))
    }

    /// Draws the overlay at `position` over the frame that `compositor` holds.
    /// `taken` is as for `shown`.
    pub fn draw(&mut self, compositor: &mut impl Compositor, position: [u8; 2], colors: Colors, taken: Option<Instant>) {
        self.lay(compositor, position, colors, self.shown(taken));
    }

    /// Whether `shown` differs from what was drawn last.
    pub fn is_news(&self, shown: Option<Shown>, colors: Colors) -> bool {
        shown.is_some_and(|shown| self.painted != Some((shown, colors)))
    }

    /// Draws the overlay as `draw` does, with `shown` in it.
    pub fn lay(&mut self, compositor: &mut impl Compositor, position: [u8; 2], colors: Colors, shown: Option<Shown>) {
        let fresh = self.is_news(shown, colors);
        let (Some(shown), Some(layout)) = (shown, &self.layout) else { return };
        let (width, height) = picture::size(layout, self.frame.1);
        let mut part = [0, 0, width, height];
        if fresh {
            let still = self.still.get_or_insert_with(|| picture::Still::new(layout.clone(), self.frame.1, colors));
            match self.painted {
                Some((last, same)) if (last.inputs, same) == (shown.inputs, colors) => part = still.moved(&mut self.pixels, shown.motion),
                _ => still.picture(&mut self.pixels, shown, colors),
            }
            self.painted = Some((shown, colors));
        }
        let at = (offset(self.frame.0, width, position[0]), offset(self.frame.1, height, position[1]));
        compositor.draw_over(fresh.then_some((&self.pixels, part)), (width as i32, height as i32), at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(state: u128) -> Message {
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

    struct Fake(Mutex<State>);

    impl Reader for Fake {
        fn state(&self) -> &Mutex<State> {
            &self.0
        }
    }

    /// Keeps the pixels as a graphics card does: only the part that it is told
    /// of replaces what it holds.
    #[derive(Default)]
    struct Card(Vec<u32>);

    impl Compositor for Card {
        fn draw_over(&mut self, pixels: Option<(&Vec<u32>, [usize; 4])>, size: (i32, i32), _: (i32, i32)) {
            let Some((pixels, [left, top, width, height])) = pixels else { return };
            self.0.resize(pixels.len(), 0);
            for row in (top..top + height).map(|y| y * size.0 as usize + left..y * size.0 as usize + left + width) {
                self.0[row.clone()].copy_from_slice(&pixels[row]);
            }
        }
    }

    #[test]
    fn the_card_holds_the_whole_overlay_whatever_changed() {
        let pink = Colors { mouse: crate::overlay::canvas::PINK, ..Colors::STANDARD };
        let setting = InputOverlay { position: [0, 0], colors: Colors::STANDARD, own_track: false, layout: Ok(Arc::new(Layout::built_in())) };
        let (mut overlay, mut card) = (Overlay::new(1920, 1080), Card::default());
        assert_eq!(overlay.follow(Some(&setting), |_| Ok(Fake(Mutex::default()))), None);
        let (w, left) = (nvr_input_helper::bit(17).unwrap(), nvr_input_helper::bit(0x110).unwrap());
        // A movement alone, one with a key, one with other colours, and each again.
        let steps = [(0, [0, 0], pink), (0, [40, -20], pink), (0, [-64, 0], pink), (w, [-64, 0], pink), (w, [5, 5], pink), (w | left, [0, 9], pink)];
        let steps = steps.into_iter().chain([(w | left, [0, 9], Colors::STANDARD), (w | left, [30, 9], Colors::STANDARD), (w | left, [30, 9], Colors::STANDARD), (0, [0, 0], pink)]);
        for (inputs, motion, colors) in steps {
            let shown = Shown { inputs, motion };
            overlay.lay(&mut card, [0, 0], colors, Some(shown));
            let mut whole = Vec::new();
            picture::Still::new(Arc::new(Layout::built_in()), 1080, colors).picture(&mut whole, shown, colors);
            assert!(card.0 == whole, "{inputs:#x} {motion:?} {colors:?}");
        }
        // Another layout starts over, also when the old one's size is its own.
        let keys = InputOverlay { layout: Ok(Arc::new(Layout { mouse: None, ..Layout::built_in() })), ..setting };
        assert_eq!(overlay.follow(Some(&keys), |_| Ok(Fake(Mutex::default()))), None);
        overlay.lay(&mut card, [0, 0], pink, Some(Shown { inputs: w, motion: [0, 0] }));
        let mut whole = Vec::new();
        picture::Still::new(keys.layout.clone().unwrap(), 1080, pink).picture(&mut whole, Shown { inputs: w, motion: [0, 0] }, pink);
        assert!(card.0 == whole);
    }

    #[test]
    fn another_layout_starts_the_reader_again_and_a_wrong_one_stops_it() {
        let setting = |layout: Result<&str, &str>| {
            let layout = layout.map(|text| Arc::new(Layout::parse(text).unwrap())).map_err(str::to_string);
            InputOverlay { position: [0, 0], colors: Colors::STANDARD, own_track: false, layout }
        };
        let (w, up) = (setting(Ok("[[key]]\nkey = \"W\"\nx = 0\ny = 0")), setting(Ok("[[key]]\nkey = \"Up\"\nx = 0\ny = 0")));
        let mut overlay = Overlay::new(1920, 1080);
        let mut started = Vec::new();
        let mut follow = |overlay: &mut Overlay<Fake>, setting: Option<&InputOverlay>| {
            overlay.follow(setting, |wanted| {
                started.push(wanted);
                Ok(Fake(Mutex::new(State { held: u128::MAX, ..State::default() })))
            })
        };
        assert_eq!(follow(&mut overlay, Some(&w)), None);
        assert_eq!(follow(&mut overlay, Some(&w.clone())), None);
        assert_eq!(overlay.shown(None).unwrap().inputs, nvr_input_helper::bit(17).unwrap());
        assert_eq!(follow(&mut overlay, Some(&up)), None);
        assert_eq!(overlay.shown(None).unwrap().inputs, nvr_input_helper::bit(103).unwrap());
        assert_eq!(follow(&mut overlay, Some(&setting(Err("line 3")))), Some("line 3".to_string()));
        assert_eq!(overlay.shown(None), None);
        assert_eq!(follow(&mut overlay, Some(&up)), None);
        assert_eq!(follow(&mut overlay, None), None);
        assert_eq!(overlay.shown(None), None);
        assert_eq!(started, [17, 103, 103].map(|code| nvr_input_helper::bit(code).unwrap()));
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
