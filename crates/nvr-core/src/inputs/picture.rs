//! What the input overlay looks like: the keys of a layout and a mouse, with
//! the held inputs filled in.

use std::sync::Arc;

use nvr_input_helper::{WHEEL_DOWN, WHEEL_UP, bit};

use super::Shown;
use super::layout::{Key, Layout};
use crate::config::Colors;
use crate::overlay::canvas::{BLACK, Canvas, Color, Face, Fonts, Rect};

/// The height of the video that the units are made for.
pub const FRAME_HEIGHT: f32 = 1080.0;

const CORNER: f32 = 8.0;
/// How much of the game an input that is not held covers, of 255.
pub const COVER: u32 = 158;

/// The mouse, drawn in units of its own, 100 wide and 170 high: where its top
/// left corner goes, and the size of one of its units.
#[derive(Clone, Copy)]
struct Mouse(f32, f32, f32);

/// The parts of the mouse. The right button mirrors the left one.
const LEFT_BUTTON: [(f32, f32); 6] = [(17.0, 0.0), (47.5, 0.0), (47.5, 22.0), (38.0, 30.0), (38.0, 72.0), (0.0, 72.0)];
const FORWARD: [(f32, f32); 4] = [(1.0, 91.0), (12.5, 91.0), (13.5, 111.0), (2.7, 111.0)];
const BACK: [(f32, f32); 4] = [(3.2, 116.0), (13.7, 116.0), (15.0, 136.0), (8.0, 136.0)];
/// The part under the palm, with a notch for the two thumb buttons.
const PALM: [(f32, f32); 9] = [(0.0, 77.0), (100.0, 77.0), (96.0, 124.0), (81.0, 170.0), (19.0, 170.0), (9.7, 141.0), (20.0, 141.0), (18.0, 86.0), (0.7, 86.0)];

/// Where the line that shows movement starts, and how long it gets.
const CENTRE: (f32, f32) = (57.0, 122.0);
const REACH: f32 = 32.0;
/// The value of a movement that gives a line of full length.
pub const FULL: f32 = 64.0;

/// The kernel's code for a press on the wheel.
const WHEEL_PRESS: u16 = 0x112;

impl Mouse {
    /// The one of `layout`, if it has one.
    fn of(layout: &Layout) -> Option<Self> {
        layout.mouse.map(|(x, y, scale)| Self(x, y, scale))
    }

    /// A point of the mouse in units of the overlay.
    fn at(self, (x, y): (f32, f32)) -> (f32, f32) {
        (self.0 + x * self.2, self.1 + y * self.2)
    }

    /// The wheel, which a step or a press lights up.
    fn wheel(self) -> Rect {
        let (x, y) = self.at((43.0, 30.0));
        Rect::new(x, y, 14.0 * self.2, 38.0 * self.2)
    }
}

enum Shape {
    Key(Rect),
    /// A part of the mouse, with the radius of its corners.
    Part(Vec<(f32, f32)>, f32),
}

impl Shape {
    /// Fills the shape, or draws its outline `thickness` wide.
    fn draw(&self, canvas: &mut Canvas, thickness: Option<f32>, color: Color) {
        match (self, thickness) {
            (Shape::Key(rect), None) => canvas.pill(*rect, CORNER, color),
            (Shape::Key(rect), Some(thickness)) => canvas.ring(*rect, CORNER, thickness, color),
            (Shape::Part(corners, radius), _) => canvas.polygon(corners, *radius, thickness, color),
        }
    }
}

/// Whether the input with the kernel's `code` is held in `state`.
fn held(state: u128, code: u16) -> bool {
    bit(code).is_some_and(|bit| state & bit != 0)
}

/// Every shape and whether it is held in `state`.
fn shapes(layout: &Layout, state: u128) -> Vec<(Shape, bool)> {
    let mut shapes: Vec<_> = layout.keys.iter().map(|key| (Shape::Key(key.rect), state & key.input != 0)).collect();
    if let Some(mouse) = Mouse::of(layout) {
        let held = |code| held(state, code);
        let part = |corners: &[(f32, f32)], radius: f32| Shape::Part(corners.iter().map(|corner| mouse.at(*corner)).collect(), radius * mouse.2);
        shapes.extend([
            (part(&LEFT_BUTTON, 8.0), held(0x110)),
            (part(&LEFT_BUTTON.map(|(x, y)| (100.0 - x, y)), 8.0), held(0x111)),
            (part(&FORWARD, 3.6), held(0x114)),
            (part(&BACK, 3.6), held(0x113)),
            (part(&PALM, 8.0), false),
        ]);
    }
    shapes
}

/// Pixels of the overlay in a video of `frame_height` pixels.
pub fn size(layout: &Layout, frame_height: u32) -> (usize, usize) {
    let scale = frame_height as f32 / FRAME_HEIGHT;
    ((layout.width * scale).ceil() as usize, (layout.height * scale).ceil() as usize)
}

/// The overlay in a video of `frame_height` pixels, without the mouse's
/// movement. `paint` takes milliseconds, and it would run on the video thread
/// for every key. An input changes the same pixels whatever else is held, as
/// long as the keys of a layout do not overlap. Those are painted once and
/// then copied.
pub struct Still {
    frame_height: u32,
    layout: Arc<Layout>,
    fonts: Fonts,
    colors: Colors,
    /// The picture while nothing is held.
    rest: Vec<u32>,
    /// The pixels that each input changes when it is held, by its bit, with
    /// their place in the picture. Filled in when the input is first held.
    changes: Vec<Option<Vec<(u32, u32)>>>,
    /// The part of the picture that the mouse's movement can reach: its left
    /// and top edge, its width and its height. Nothing without a mouse.
    reach: [usize; 4],
    /// That part of the last picture, without the movement.
    under: Vec<u32>,
}

impl Still {
    pub fn new(layout: Arc<Layout>, frame_height: u32, colors: Colors) -> Self {
        let reach = reach(&layout, frame_height);
        let mut still = Self { frame_height, layout, fonts: Fonts::new(), colors, rest: Vec::new(), changes: Vec::new(), reach, under: Vec::new() };
        still.forget();
        still
    }

    /// Starts over, for new colors.
    fn forget(&mut self) {
        self.rest = self.painted(0);
        self.changes = vec![None; u128::BITS as usize];
    }

    pub fn size(&self) -> (usize, usize) {
        size(&self.layout, self.frame_height)
    }

    fn painted(&mut self, state: u128) -> Vec<u32> {
        let (width, height) = self.size();
        let mut pixels = vec![0; width * height];
        paint(&mut pixels, &self.layout, self.frame_height, state, self.colors, &mut self.fonts);
        pixels
    }

    /// Makes `pixels` the whole overlay with what `shown` says.
    pub fn picture(&mut self, pixels: &mut Vec<u32>, shown: Shown, colors: Colors) {
        self.show(pixels, shown.inputs, colors);
        self.under.clear();
        for row in rows(self.reach, self.size().0) {
            self.under.extend_from_slice(&pixels[row]);
        }
        paint_motion(pixels, &self.layout, self.frame_height, shown.motion, colors);
    }

    /// Gives `pixels`, which `picture` made last, another movement of the
    /// mouse. A mouse moves in most frames of a game, and the whole picture
    /// costs several times as much. Returns the part of `pixels` that can
    /// differ now, as `reach` has it.
    pub fn moved(&self, pixels: &mut [u32], motion: [i8; 2]) -> [usize; 4] {
        for (row, under) in rows(self.reach, self.size().0).zip(self.under.chunks_exact(self.reach[2].max(1))) {
            pixels[row].copy_from_slice(under);
        }
        paint_motion(pixels, &self.layout, self.frame_height, motion, self.colors);
        self.reach
    }

    /// Makes `pixels` what `paint` draws for `state` and `colors`.
    fn show(&mut self, pixels: &mut Vec<u32>, state: u128, colors: Colors) {
        if colors != self.colors {
            self.colors = colors;
            self.forget();
        }
        // The wheel shows one of its three states at a time.
        let hidden = match state {
            _ if held(state, WHEEL_PRESS) => WHEEL_UP | WHEEL_DOWN,
            _ if state & WHEEL_UP != 0 => WHEEL_DOWN,
            _ => 0,
        };
        pixels.clone_from(&self.rest);
        for index in (0..u128::BITS).filter(|index| (state & !hidden) >> index & 1 != 0) {
            if self.changes[index as usize].is_none() {
                let painted = self.painted(1 << index);
                let changes = painted.into_iter().zip(&self.rest).enumerate().filter(|(_, (new, rest))| new != *rest);
                self.changes[index as usize] = Some(changes.map(|(at, (new, _))| (at as u32, new)).collect());
            }
            for (at, pixel) in self.changes[index as usize].iter().flatten() {
                pixels[*at as usize] = *pixel;
            }
        }
    }
}

/// Draws the overlay in `colors` with the inputs in `state` held. `pixels` holds
/// `size(layout, frame_height)` pixels, premultiplied, blue in the lowest byte.
fn paint(pixels: &mut [u32], layout: &Layout, frame_height: u32, state: u128, colors: Colors, fonts: &mut Fonts) {
    let (width, height) = size(layout, frame_height);
    let scale = frame_height as f32 / FRAME_HEIGHT;
    let shapes = shapes(layout, state);

    pixels.fill(0);
    let mut canvas = Canvas::new(pixels, width, height);
    canvas.place(scale, (0.0, 0.0));
    for (shape, _) in shapes.iter().filter(|(_, held)| !held) {
        shape.draw(&mut canvas, None, BLACK);
    }
    // The game shows through what is not held. Text and outlines come after
    // this, so they stay solid.
    for pixel in pixels.iter_mut().filter(|pixel| **pixel != 0) {
        let fade = |shift: u32| (((*pixel >> shift & 0xff) * COVER + 127) / 255) << shift;
        *pixel = fade(24) | fade(16) | fade(8) | fade(0);
    }

    let mut canvas = Canvas::new(pixels, width, height);
    canvas.place(scale, (0.0, 0.0));
    for (shape, held) in &shapes {
        match held {
            true => shape.draw(&mut canvas, None, if matches!(shape, Shape::Key(_)) { colors.held } else { colors.mouse }),
            false => shape.draw(&mut canvas, Some(1.5), colors.idle),
        }
    }

    if let Some(mouse) = Mouse::of(layout) {
        let wheel = mouse.wheel();
        let round = wheel.w / 2.0;
        canvas.pill(wheel, round, colors.wheel);
        let part = Rect::new(wheel.x, wheel.y, wheel.w, wheel.h / 2.0);
        if held(state, WHEEL_PRESS) {
            canvas.pill(wheel, round, colors.mouse);
        } else if state & WHEEL_UP != 0 {
            canvas.pill(part, round, colors.mouse);
        } else if state & WHEEL_DOWN != 0 {
            canvas.pill(Rect::new(part.x, part.bottom(), part.w, part.h), round, colors.mouse);
        }
        canvas.ring(wheel, round, 1.5, colors.idle);
    }

    for key in &layout.keys {
        let Key { input, text, rect, .. } = key;
        // The font lacks some signs, such as the arrow on Shift.
        let text = if fonts.has(Face::SemiBold, text) { text } else { key.usual_text() };
        // As large as the key allows, down to letters that can still be read.
        let size = (rect.h * 0.45).min(if text.chars().count() <= 1 { 18.0 } else { 14.0 });
        let size = (size * ((rect.w - 4.0) / fonts.width(Face::SemiBold, size, text)).min(1.0)).max(6.0);
        let ink: Color = if state & input != 0 { colors.held_letter } else { colors.letter };
        let x = rect.x + (rect.w - fonts.width(Face::SemiBold, size, text)) / 2.0;
        let baseline = rect.middle() + fonts.cap_height(Face::SemiBold, size) / 2.0;
        canvas.text(fonts, Face::SemiBold, size, x, baseline, ink, text);
    }
}

/// The pixels that `paint_motion` can change, whatever the movement: their
/// left and top edge, their width and their height.
fn reach(layout: &Layout, frame_height: u32) -> [usize; 4] {
    let Some(mouse) = Mouse::of(layout) else { return [0; 4] };
    let ((width, height), scale) = (size(layout, frame_height), frame_height as f32 / FRAME_HEIGHT);
    // The tip of the longest line that the numbers allow, and half of the
    // dot's width.
    let far = (i8::MIN as f32 / FULL * REACH).abs() * mouse.2 + 3.5 * mouse.2 / 1.12;
    let centre = mouse.at(CENTRE);
    // A pixel more on each side, for what rounding does.
    let side = |centre: f32, most: usize| {
        let first = (((centre - far) * scale).floor() - 1.0).clamp(0.0, most as f32) as usize;
        (first, (((centre + far) * scale).ceil() + 1.0).clamp(0.0, most as f32) as usize - first)
    };
    let ((left, width), (top, height)) = (side(centre.0, width), side(centre.1, height));
    [left, top, width, height]
}

/// Where the rows of `part` are in a picture with rows of `row` pixels.
fn rows([left, top, width, height]: [usize; 4], row: usize) -> impl Iterator<Item = std::ops::Range<usize>> {
    (top..top + height).map(move |y| y * row + left..y * row + left + width)
}

/// Adds the line that shows where the mouse is going to a picture that
/// `paint` made. `motion` goes right and down, up to `FULL` in length.
fn paint_motion(pixels: &mut [u32], layout: &Layout, frame_height: u32, motion: [i8; 2], colors: Colors) {
    let Some(mouse) = Mouse::of(layout) else { return };
    let (width, height) = size(layout, frame_height);
    let mut canvas = Canvas::new(pixels, width, height);
    canvas.place(frame_height as f32 / FRAME_HEIGHT, (0.0, 0.0));
    let (centre, wide) = (mouse.at(CENTRE), mouse.2 / 1.12);
    canvas.line(centre, centre, 7.0 * wide, colors.idle);
    if motion != [0, 0] {
        let tip = motion.map(|steps| steps as f32 / FULL * REACH);
        canvas.line(centre, mouse.at((CENTRE.0 + tip[0], CENTRE.1 + tip[1])), 5.0 * wide, colors.mouse);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::canvas::{GREY, LINE, PINK, WHITE};

    const ALL: [Colors; 2] = [Colors::STANDARD, Colors { held: PINK, held_letter: BLACK, idle: GREY, letter: WHITE, mouse: PINK, wheel: LINE }];
    /// All that the built-in keyboard shows.
    const INPUTS: [u16; 28] = [2, 3, 4, 5, 15, 16, 17, 18, 19, 20, 29, 30, 31, 32, 33, 34, 42, 44, 45, 46, 47, 56, 57, 0x110, 0x111, 0x112, 0x113, 0x114];

    fn built_in_size(frame_height: u32) -> (usize, usize) {
        size(&Layout::built_in(), frame_height)
    }

    fn painted(frame_height: u32, state: u128, colors: Colors) -> Vec<u32> {
        let (width, height) = built_in_size(frame_height);
        let mut pixels = vec![0; width * height];
        paint(&mut pixels, &Layout::built_in(), frame_height, state, colors, &mut Fonts::new());
        paint_motion(&mut pixels, &Layout::built_in(), frame_height, if state == 0 { [0, 0] } else { [-40, 34] }, colors);
        pixels
    }

    /// The pixels that a fill of `shape` touches.
    fn filled(shape: &Shape) -> Vec<bool> {
        let (width, height) = built_in_size(1080);
        let mut pixels = vec![0; width * height];
        shape.draw(&mut Canvas::new(&mut pixels, width, height), None, WHITE);
        pixels.iter().map(|pixel| *pixel != 0).collect()
    }

    /// A number for a picture: FNV-1a over the bytes of its pixels.
    fn print_of(pixels: &[u32]) -> u64 {
        pixels.iter().flat_map(|pixel| pixel.to_le_bytes()).fold(0xcbf2_9ce4_8422_2325, |print, byte| (print ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3))
    }

    #[test]
    fn the_key_picture_is_painted_as_before() {
        const PRINTS: [u64; 2] = [0x5c99_6c99_2b03_e2fc, 0xa5fa_9971_7bf8_e344];
        let found = [0, 0b1011].map(|state| print_of(&painted(1080, state, Colors::STANDARD)));
        assert_eq!(found, PRINTS, "{found:#x?}");
    }

    #[test]
    fn every_shape_is_inside_the_overlay_and_apart_from_the_others() {
        let (width, height) = built_in_size(1080);
        let mut taken = vec![false; width * height];
        let shapes = shapes(&Layout::built_in(), 0).into_iter().map(|(shape, _)| shape).chain([Shape::Key(Mouse::of(&Layout::built_in()).unwrap().wheel())]);
        for (index, shape) in shapes.enumerate() {
            let corners = match &shape {
                Shape::Key(rect) => vec![(rect.x, rect.y), (rect.right(), rect.bottom())],
                Shape::Part(corners, _) => corners.clone(),
            };
            assert!(corners.iter().all(|(x, y)| (0.0..=width as f32).contains(x) && (0.0..=height as f32).contains(y)), "shape {index} leaves the overlay");
            for (taken, filled) in taken.iter_mut().zip(filled(&shape)) {
                assert!(!(*taken && filled), "shape {index} overlaps another one");
                *taken |= filled;
            }
        }
    }

    #[test]
    fn the_line_follows_the_mouse_and_stays_on_the_palm() {
        let palm = shapes(&Layout::built_in(), 0).into_iter().map(|(shape, _)| shape).nth_back(0).map(|shape| filled(&shape)).unwrap();
        let (width, _) = built_in_size(1080);
        let still = {
            let mut pixels = vec![0; palm.len()];
            paint_motion(&mut pixels, &Layout::built_in(), 1080, [0, 0], Colors::STANDARD);
            pixels
        };
        for (x, y) in [(64, 0), (-64, 0), (0, 64), (0, -64), (45, 45), (-45, 45), (-45, -45), (45, -45)] {
            let mut pixels = vec![0; palm.len()];
            paint_motion(&mut pixels, &Layout::built_in(), 1080, [x, y], Colors::STANDARD);
            let changed: Vec<usize> = (0..pixels.len()).filter(|at| pixels[*at] != still[*at]).collect();
            assert!(changed.iter().all(|at| palm[*at]), "the line leaves the palm at {x}, {y}");
            // Its middle lies on the side that the mouse moves to.
            let centre = Mouse::of(&Layout::built_in()).unwrap().at(CENTRE);
            let mean = |axis: &dyn Fn(usize) -> usize| changed.iter().map(|at| axis(*at) as f32 + 0.5).sum::<f32>() / changed.len() as f32;
            let off = (mean(&|at| at % width) - centre.0, mean(&|at| at / width) - centre.1);
            for (off, went) in [(off.0, x), (off.1, y)] {
                assert!(if went == 0 { off.abs() < 1.0 } else { off * went as f32 > 0.0 && off.abs() > 5.0 }, "{off} for {went}");
            }
        }
    }

    #[test]
    fn every_input_shows_when_it_is_held() {
        let mut seen = Vec::new();
        for colors in ALL {
            for state in INPUTS.iter().map(|code| bit(*code).unwrap()).chain([0, WHEEL_UP, WHEEL_DOWN]) {
                let picture = painted(1080, state, colors);
                assert!(!seen.contains(&picture), "state {state:#x} in {colors:?} looks like another one");
                seen.push(picture);
            }
        }
    }

    #[test]
    fn the_copied_picture_is_the_painted_one() {
        for frame_height in [720, 1080] {
            let mut still = Still::new(Arc::new(Layout::built_in()), frame_height, Colors::STANDARD);
            let mut pixels = Vec::new();
            for colors in ALL {
                let mut state = 0x9e37_79b9_7f4a_7c15_f39c_c060_5ced_c835_u128;
                for state in std::iter::repeat_with(|| {
                    state = state.wrapping_mul(0x2360_ed05_1fc6_5da4_4385_df64_9fcc_f645).wrapping_add(1_013_904_223);
                    state.rotate_left(64)
                }).take(6).chain([0, u128::MAX, WHEEL_UP, WHEEL_DOWN, WHEEL_UP | WHEEL_DOWN]) {
                    let (width, height) = built_in_size(frame_height);
                    let mut painted = vec![0; width * height];
                    paint(&mut painted, &Layout::built_in(), frame_height, state, colors, &mut still.fonts);
                    still.show(&mut pixels, state, colors);
                    assert!(pixels == painted, "state {state:#x} in {colors:?} at {frame_height}");
                }
            }
        }
    }

    #[test]
    fn a_movement_alone_changes_its_part_into_the_whole_picture() {
        let state = [17, 0x110, 0x113].iter().map(|code| bit(*code).unwrap()).sum::<u128>();
        let layouts = [Layout::built_in(), Layout::parse("[mouse]\nx = 0\ny = 0\nscale = 2").unwrap(), Layout::parse("[[key]]\nkey = \"W\"\nx = 0\ny = 0").unwrap()];
        for (layout, frame_height) in layouts.into_iter().flat_map(|layout| [720, 1080, 1440].map(|frame_height| (Arc::new(layout.clone()), frame_height))) {
            let (mut still, mut whole) = (Still::new(layout.clone(), frame_height, Colors::STANDARD), Still::new(layout.clone(), frame_height, ALL[1]));
            let (mut pixels, mut expected) = (Vec::new(), Vec::new());
            still.picture(&mut pixels, Shown { inputs: state, motion: [9, -9] }, ALL[1]);
            // The longest lines that the numbers allow, and short ones after them.
            for motion in [[i8::MIN; 2], [i8::MAX; 2], [i8::MIN, i8::MAX], [i8::MAX, i8::MIN], [0, 0], [64, 0], [-45, 45], [3, -1], [0, 0]] {
                let before = pixels.clone();
                let [left, top, width, height] = still.moved(&mut pixels, motion);
                whole.picture(&mut expected, Shown { inputs: state, motion }, ALL[1]);
                assert!(pixels == expected, "{motion:?} at {frame_height}");
                let row = still.size().0;
                let outside = (0..pixels.len()).filter(|at| !(left..left + width).contains(&(at % row)) || !(top..top + height).contains(&(at / row)));
                assert!(outside.into_iter().all(|at| pixels[at] == before[at]), "{motion:?} at {frame_height} changes more than its part");
            }
            assert_eq!(still.reach == [0; 4], layout.mouse.is_none());
        }
    }

    #[test]
    fn the_standard_theme_has_no_colour_in_it() {
        let state = INPUTS.iter().fold(WHEEL_UP, |all, code| all | bit(*code).unwrap() & (u128::MAX / 3));
        for pixel in painted(1080, state, Colors::STANDARD) {
            let [blue, green, red, _] = pixel.to_le_bytes();
            assert!(red.abs_diff(green) <= 2 && green.abs_diff(blue) <= 2, "{pixel:#x}");
        }
    }

    #[test]
    fn the_overlay_grows_with_the_video() {
        assert_eq!(built_in_size(1080), (440, 220));
        assert_eq!(built_in_size(2160), (880, 440));
        assert_eq!(painted(1440, 1, Colors::STANDARD).len(), 587 * 294);
    }

    /// Says how long the picture of a frame takes while the mouse moves, with
    /// `cargo test -- --ignored`.
    #[test]
    #[ignore = "measures"]
    fn a_picture_with_a_moving_mouse_is_measured() {
        let state = [17, 0x110].iter().map(|code| bit(*code).unwrap()).sum::<u128>();
        for frame_height in [1080, 1440, 2160] {
            let mut still = Still::new(Arc::new(Layout::built_in()), frame_height, Colors::STANDARD);
            let mut pixels = Vec::new();
            still.picture(&mut pixels, Shown { inputs: state, motion: [0, 0] }, Colors::STANDARD);
            let start = std::time::Instant::now();
            for step in 0..1000 {
                still.picture(&mut pixels, Shown { inputs: state, motion: [(step % 120 - 60) as i8, 20] }, Colors::STANDARD);
            }
            let whole = start.elapsed() / 1000;
            let start = std::time::Instant::now();
            for step in 0..1000 {
                still.moved(&mut pixels, [(step % 120 - 60) as i8, 20]);
            }
            eprintln!("{frame_height}: {} pixels, {whole:?} a picture, {:?} for a movement alone in {:?}", pixels.len(), start.elapsed() / 1000, still.reach);
        }
    }

    /// Writes the picture named by `NVR_OVERLAY_PICTURE`, to look at it.
    #[test]
    fn write_a_picture_to_look_at() {
        let Ok(path) = std::env::var("NVR_OVERLAY_PICTURE") else { return };
        let state = [17, 42, 57, 0x110, 0x113].iter().map(|code| bit(*code).unwrap()).sum::<u128>() | WHEEL_UP;
        let (width, height) = built_in_size(2160);
        let mut out = format!("P6 {width} {} 255\n", height * 3).into_bytes();
        for (state, colors) in [(0, Colors::STANDARD), (state, Colors::STANDARD), (state, ALL[1])] {
            for pixel in painted(2160, state, colors) {
                // Over a mid green, as a stand-in for a game.
                let rest = 255 - (pixel >> 24);
                out.extend([(16, 90), (8, 130), (0, 80)].map(|(shift, under)| ((pixel >> shift & 0xff) + under * rest / 255) as u8));
            }
        }
        std::fs::write(path, out).unwrap();
    }
}
