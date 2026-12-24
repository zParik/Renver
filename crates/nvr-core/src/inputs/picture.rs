//! What the input overlay looks like: the left half of a keyboard and a
//! mouse, with the held inputs filled in.

use nvr_input_helper::{WHEEL_DOWN, WHEEL_UP, bit};

use crate::config::Colors;
use crate::overlay::canvas::{BLACK, Canvas, Color, Face, Fonts, Rect};

/// Size of the overlay in its own units. One unit is one pixel of a video
/// that is 1080 pixels high.
pub const WIDTH: f32 = 440.0;
pub const HEIGHT: f32 = 220.0;
/// The height of the video that the units are made for.
pub const FRAME_HEIGHT: f32 = 1080.0;

/// From one key to the next, and the space between two keys.
const PITCH: f32 = 45.0;
const GAP: f32 = 5.0;
const CORNER: f32 = 8.0;
/// How much of the game an input that is not held covers, of 255.
pub const COVER: u32 = 158;

/// The kernel's code, the text, and the left edge and width in key widths,
/// by row. The keys sit where they do on a keyboard.
#[rustfmt::skip]
const ROWS: [&[(u16, &str, f32, f32)]; 5] = [
    &[(2, "1", 1.0, 1.0), (3, "2", 2.0, 1.0), (4, "3", 3.0, 1.0), (5, "4", 4.0, 1.0)],
    &[(15, "Tab", 0.0, 1.5), (16, "Q", 1.5, 1.0), (17, "W", 2.5, 1.0), (18, "E", 3.5, 1.0), (19, "R", 4.5, 1.0), (20, "T", 5.5, 1.0)],
    &[(30, "A", 1.75, 1.0), (31, "S", 2.75, 1.0), (32, "D", 3.75, 1.0), (33, "F", 4.75, 1.0), (34, "G", 5.75, 1.0)],
    &[(42, "Shift", 0.0, 2.25), (44, "Z", 2.25, 1.0), (45, "X", 3.25, 1.0), (46, "C", 4.25, 1.0), (47, "V", 5.25, 1.0)],
    &[(29, "Ctrl", 0.0, 1.5), (56, "Alt", 1.5, 1.5), (57, "Space", 3.0, 3.75)],
];

/// The mouse is drawn in units of its own, 100 wide and 170 high: where its
/// top left corner goes, and the size of one of its units.
const MOUSE: (f32, f32) = (328.0, 14.0);
const MOUSE_SCALE: f32 = 1.12;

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

/// A point of the mouse in units of the overlay.
fn on_mouse((x, y): (f32, f32)) -> (f32, f32) {
    (MOUSE.0 + x * MOUSE_SCALE, MOUSE.1 + y * MOUSE_SCALE)
}

/// The kernel's code for a press on the wheel.
const WHEEL_PRESS: u16 = 0x112;

/// The wheel, which a step or a press lights up.
fn wheel() -> Rect {
    let (x, y) = on_mouse((43.0, 30.0));
    Rect::new(x, y, 14.0 * MOUSE_SCALE, 38.0 * MOUSE_SCALE)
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
fn held(state: u32, code: u16) -> bool {
    bit(code).is_some_and(|bit| state & bit != 0)
}

/// Every shape and whether it is held in `state`.
fn shapes(state: u32) -> Vec<(Shape, bool)> {
    let held = |code| held(state, code);
    let mut shapes = Vec::new();
    for (row, keys) in ROWS.iter().enumerate() {
        for (code, _, left, width) in *keys {
            shapes.push((Shape::Key(key_rect(row, *left, *width)), held(*code)));
        }
    }
    let part = |corners: &[(f32, f32)], radius: f32| Shape::Part(corners.iter().copied().map(on_mouse).collect(), radius);
    shapes.extend([
        (part(&LEFT_BUTTON, 9.0), held(0x110)),
        (part(&LEFT_BUTTON.map(|(x, y)| (100.0 - x, y)), 9.0), held(0x111)),
        (part(&FORWARD, 4.0), held(0x114)),
        (part(&BACK, 4.0), held(0x113)),
        (part(&PALM, 9.0), false),
    ]);
    shapes
}

fn key_rect(row: usize, left: f32, width: f32) -> Rect {
    Rect::new(left * PITCH, row as f32 * PITCH, width * PITCH - GAP, PITCH - GAP)
}

/// Pixels of the overlay in a video of `frame_height` pixels.
pub fn size(frame_height: u32) -> (usize, usize) {
    let scale = frame_height as f32 / FRAME_HEIGHT;
    ((WIDTH * scale).ceil() as usize, (HEIGHT * scale).ceil() as usize)
}

/// The overlay in a video of `frame_height` pixels, without the mouse's
/// movement. `paint` takes milliseconds, and it would run on the video thread
/// for every key. The shapes do not overlap, so an input changes the same
/// pixels whatever else is held. Those are painted once and then copied.
pub struct Still {
    frame_height: u32,
    fonts: Fonts,
    colors: Colors,
    /// The picture while nothing is held.
    rest: Vec<u32>,
    /// The pixels that each input changes when it is held, by its bit, with
    /// their place in the picture. Filled in when the input is first held.
    changes: [Option<Vec<(u32, u32)>>; u32::BITS as usize],
}

impl Still {
    pub fn new(frame_height: u32, colors: Colors) -> Self {
        let mut still = Self { frame_height, fonts: Fonts::new(), colors, rest: Vec::new(), changes: Default::default() };
        still.rest = still.painted(0);
        still
    }

    fn painted(&mut self, state: u32) -> Vec<u32> {
        let (width, height) = size(self.frame_height);
        let mut pixels = vec![0; width * height];
        paint(&mut pixels, self.frame_height, state, self.colors, &mut self.fonts);
        pixels
    }

    /// Makes `pixels` what `paint` draws for `state` and `colors`.
    pub fn show(&mut self, pixels: &mut Vec<u32>, state: u32, colors: Colors) {
        if colors != self.colors {
            self.colors = colors;
            self.rest = self.painted(0);
            self.changes = Default::default();
        }
        // The wheel shows one of its three states at a time.
        let hidden = match state {
            _ if held(state, WHEEL_PRESS) => WHEEL_UP | WHEEL_DOWN,
            _ if state & WHEEL_UP != 0 => WHEEL_DOWN,
            _ => 0,
        };
        pixels.clone_from(&self.rest);
        for index in (0..u32::BITS).filter(|index| (state & !hidden) >> index & 1 != 0) {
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
/// `size(frame_height)` pixels, premultiplied, blue in the lowest byte.
fn paint(pixels: &mut [u32], frame_height: u32, state: u32, colors: Colors, fonts: &mut Fonts) {
    let (width, height) = size(frame_height);
    let scale = frame_height as f32 / FRAME_HEIGHT;
    let shapes = shapes(state);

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

    let wheel = wheel();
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

    for (row, keys) in ROWS.iter().enumerate() {
        for (code, text, left, width) in *keys {
            let rect = key_rect(row, *left, *width);
            let size = if text.len() == 1 { 18.0 } else { 14.0 };
            let ink: Color = if held(state, *code) { colors.held_letter } else { colors.letter };
            let x = rect.x + (rect.w - fonts.width(Face::SemiBold, size, text)) / 2.0;
            let baseline = rect.middle() + fonts.cap_height(Face::SemiBold, size) / 2.0;
            canvas.text(fonts, Face::SemiBold, size, x, baseline, ink, text);
        }
    }
}

/// Adds the line that shows where the mouse is going to a picture that
/// `paint` made. `motion` goes right and down, up to `FULL` in length.
pub fn paint_motion(pixels: &mut [u32], frame_height: u32, motion: [i8; 2], colors: Colors) {
    let (width, height) = size(frame_height);
    let mut canvas = Canvas::new(pixels, width, height);
    canvas.place(frame_height as f32 / FRAME_HEIGHT, (0.0, 0.0));
    let centre = on_mouse(CENTRE);
    canvas.line(centre, centre, 7.0, colors.idle);
    if motion != [0, 0] {
        let tip = motion.map(|steps| steps as f32 / FULL * REACH);
        canvas.line(centre, on_mouse((CENTRE.0 + tip[0], CENTRE.1 + tip[1])), 5.0, colors.mouse);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::canvas::{GREY, LINE, PINK, WHITE};

    const ALL: [Colors; 2] = [Colors::STANDARD, Colors { held: PINK, held_letter: BLACK, idle: GREY, letter: WHITE, mouse: PINK, wheel: LINE }];
    use nvr_input_helper::INPUTS;

    fn painted(frame_height: u32, state: u32, colors: Colors) -> Vec<u32> {
        let (width, height) = size(frame_height);
        let mut pixels = vec![0; width * height];
        paint(&mut pixels, frame_height, state, colors, &mut Fonts::new());
        paint_motion(&mut pixels, frame_height, if state == 0 { [0, 0] } else { [-40, 34] }, colors);
        pixels
    }

    /// The pixels that a fill of `shape` touches.
    fn filled(shape: &Shape) -> Vec<bool> {
        let (width, height) = size(1080);
        let mut pixels = vec![0; width * height];
        shape.draw(&mut Canvas::new(&mut pixels, width, height), None, WHITE);
        pixels.iter().map(|pixel| *pixel != 0).collect()
    }

    #[test]
    fn every_shape_is_inside_the_overlay_and_apart_from_the_others() {
        let mut taken = vec![false; (WIDTH * HEIGHT) as usize];
        let shapes = shapes(0).into_iter().map(|(shape, _)| shape).chain([Shape::Key(wheel())]);
        for (index, shape) in shapes.enumerate() {
            let corners = match &shape {
                Shape::Key(rect) => vec![(rect.x, rect.y), (rect.right(), rect.bottom())],
                Shape::Part(corners, _) => corners.clone(),
            };
            assert!(corners.iter().all(|(x, y)| (0.0..=WIDTH).contains(x) && (0.0..=HEIGHT).contains(y)), "shape {index} leaves the overlay");
            for (taken, filled) in taken.iter_mut().zip(filled(&shape)) {
                assert!(!(*taken && filled), "shape {index} overlaps another one");
                *taken |= filled;
            }
        }
    }

    #[test]
    fn the_line_follows_the_mouse_and_stays_on_the_palm() {
        let palm = shapes(0).into_iter().map(|(shape, _)| shape).nth_back(0).map(|shape| filled(&shape)).unwrap();
        let (width, _) = size(1080);
        let still = {
            let mut pixels = vec![0; palm.len()];
            paint_motion(&mut pixels, 1080, [0, 0], Colors::STANDARD);
            pixels
        };
        for (x, y) in [(64, 0), (-64, 0), (0, 64), (0, -64), (45, 45), (-45, 45), (-45, -45), (45, -45)] {
            let mut pixels = vec![0; palm.len()];
            paint_motion(&mut pixels, 1080, [x, y], Colors::STANDARD);
            let changed: Vec<usize> = (0..pixels.len()).filter(|at| pixels[*at] != still[*at]).collect();
            assert!(changed.iter().all(|at| palm[*at]), "the line leaves the palm at {x}, {y}");
            // Its middle lies on the side that the mouse moves to.
            let centre = on_mouse(CENTRE);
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
            let mut still = Still::new(frame_height, Colors::STANDARD);
            let mut pixels = Vec::new();
            for colors in ALL {
                let mut state = 0x9e37_79b9_u32;
                for state in std::iter::repeat_with(|| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    state.rotate_left(16)
                }).take(6).chain([0, u32::MAX, WHEEL_UP, WHEEL_DOWN, WHEEL_UP | WHEEL_DOWN]) {
                    let (width, height) = size(frame_height);
                    let mut painted = vec![0; width * height];
                    paint(&mut painted, frame_height, state, colors, &mut still.fonts);
                    still.show(&mut pixels, state, colors);
                    assert!(pixels == painted, "state {state:#x} in {colors:?} at {frame_height}");
                }
            }
        }
    }

    #[test]
    fn the_standard_theme_has_no_colour_in_it() {
        let state = INPUTS.iter().fold(WHEEL_UP, |all, code| all | bit(*code).unwrap() & 0x5555_5555);
        for pixel in painted(1080, state, Colors::STANDARD) {
            let [blue, green, red, _] = pixel.to_le_bytes();
            assert!(red.abs_diff(green) <= 2 && green.abs_diff(blue) <= 2, "{pixel:#x}");
        }
    }

    #[test]
    fn the_overlay_grows_with_the_video() {
        assert_eq!(size(1080), (440, 220));
        assert_eq!(size(2160), (880, 440));
        assert_eq!(painted(1440, 1, Colors::STANDARD).len(), 587 * 294);
    }

    /// Writes the picture named by `NVR_OVERLAY_PICTURE`, to look at it.
    #[test]
    fn write_a_picture_to_look_at() {
        let Ok(path) = std::env::var("NVR_OVERLAY_PICTURE") else { return };
        let state = [17, 42, 57, 0x110, 0x113].iter().map(|code| bit(*code).unwrap()).sum::<u32>() | WHEEL_UP;
        let (width, height) = size(2160);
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
