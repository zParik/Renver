//! The pictures of the strip: frames of the video, and how loud it is.

use std::collections::HashMap;

use nvr_core::compress::cut::Mute;
use nvr_core::compress::preview::{COLUMNS, HEIGHT, PER_SEC, PICTURES, WIDTH};
use nvr_core::overlay::canvas::Color;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// Height of the frames and of the curve, before the scale of the screen.
const FRAMES: f32 = 60.0;
const CURVE: f32 = 52.0;
/// Height of the curve of a single track.
const LANE: f32 = 30.0;
/// About how wide a frame is.
const FRAME: f32 = 107.0;
const GREY: Rgba8Pixel = Rgba8Pixel { r: 0x6a, g: 0x6a, b: 0x73, a: 0xff };
const PALE: Rgba8Pixel = Rgba8Pixel { r: 0xda, g: 0xda, b: 0xde, a: 0xff };
/// A track that is off still shows a little, so that the curve stays of use.
const OFF: f32 = 0.35;

/// What part of the video is seen, and how large the strip is on the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub from: f64,
    pub to: f64,
    pub width: f32,
    pub scale: f32,
}

impl View {
    fn frames(&self) -> usize {
        ((self.width / FRAME).round() as usize).max(1)
    }

    /// The moments, in tenths of a second, of which the sheet has no picture
    /// near enough.
    pub fn missing(&self, secs: f64, have: &HashMap<u32, Pixels>) -> Vec<u32> {
        let step = (self.to - self.from) / self.frames() as f64;
        if step >= secs / PICTURES as f64 {
            return Vec::new();
        }
        let middle = |i| ((self.from + (i as f64 + 0.5) * step) * 10.0) as u32;
        (0..self.frames()).map(middle).filter(|at| nearest(have, *at, step).is_none()).collect()
    }
}

fn nearest(have: &HashMap<u32, Pixels>, at: u32, step: f64) -> Option<&Pixels> {
    have.iter().map(|(time, pixels)| (time.abs_diff(at), pixels)).filter(|(away, _)| *away as f64 <= step * 5.0).min_by_key(|(away, _)| *away).map(|(_, pixels)| pixels)
}

/// Copies the part of `from` that starts at `left` and `top` and is as large as
/// a picture into a place of `to`, smaller.
fn place(from: &Pixels, (left, top): (u32, u32), to: &mut Pixels, start: u32, end: u32) {
    let (width, height) = (to.width(), to.height());
    let (wide, source) = (from.width(), from.as_slice());
    let pixels = to.make_mut_slice();
    for y in 0..height {
        for x in start..end.min(width) {
            // The mean of four points is smooth enough for this size.
            let mut sum = [0u32; 3];
            for (dx, dy) in [(1, 1), (3, 1), (1, 3), (3, 3)] {
                let at_x = left + ((x - start) * 4 + dx) * WIDTH / ((end - start) * 4);
                let at_y = top + (y * 4 + dy) * HEIGHT / (height * 4);
                let pixel = source.get((at_y * wide + at_x) as usize).copied().unwrap_or_default();
                sum = [sum[0] + pixel.r as u32, sum[1] + pixel.g as u32, sum[2] + pixel.b as u32];
            }
            pixels[(y * width + x) as usize] = Rgba8Pixel { r: (sum[0] / 4) as u8, g: (sum[1] / 4) as u8, b: (sum[2] / 4) as u8, a: 0xff };
        }
    }
}

pub fn frames(view: View, secs: f64, sheet: &Pixels, closer: &HashMap<u32, Pixels>) -> Image {
    let (width, height) = ((view.width * view.scale).max(1.0) as u32, (FRAMES * view.scale) as u32);
    let mut strip = Pixels::new(width, height);
    let count = view.frames() as u32;
    let step = (view.to - view.from) / count as f64;
    for i in 0..count {
        let (start, end) = (i * width / count, (i + 1) * width / count);
        let at = view.from + (i as f64 + 0.5) * step;
        match nearest(closer, (at * 10.0) as u32, step).filter(|_| step < secs / PICTURES as f64) {
            Some(picture) => place(picture, (0, 0), &mut strip, start, end),
            None => {
                let number = ((at / secs * PICTURES as f64) as u32).min(PICTURES - 1);
                place(sheet, (number % COLUMNS * WIDTH, number / COLUMNS * HEIGHT), &mut strip, start, end);
            }
        }
    }
    Image::from_rgba8(strip)
}

/// The curve in grey, and in `accent` for the part that is kept.
pub fn curves(view: View, loudness: &[Vec<u8>], volumes: &[f32], mutes: &[Mute], accent: Color) -> [Image; 2] {
    let level = |at: f64| (0..loudness.len().min(volumes.len())).map(|track| level(loudness, volumes, mutes, track, at)).fold(0.0, f32::max);
    draw(view, CURVE, level, [GREY, pixel(accent)])
}

fn pixel(Color(color): Color) -> Rgba8Pixel {
    let [_, r, g, b] = color.to_be_bytes();
    Rgba8Pixel { r, g, b, a: 0xff }
}

/// The curve of one track.
pub fn lane(view: View, loudness: &[Vec<u8>], volumes: &[f32], mutes: &[Mute], track: usize) -> Image {
    let [picture] = draw(view, LANE, |at| level(loudness, volumes, mutes, track, at), [PALE]);
    picture
}

/// How high a track is in the curve at a moment, from 0 to 100.
fn level(loudness: &[Vec<u8>], volumes: &[f32], mutes: &[Mute], track: usize, at: f64) -> f32 {
    if mutes.iter().any(|mute| mute.track == track && (mute.from..=mute.to).contains(&at)) {
        return 0.0;
    }
    let loud = loudness[track].get((at * PER_SEC as f64) as usize).copied().unwrap_or(0);
    loud as f32 * (OFF + (1.0 - OFF) * volumes[track])
}

fn draw<const N: usize>(view: View, tall: f32, level: impl Fn(f64) -> f32, colors: [Rgba8Pixel; N]) -> [Image; N] {
    let (width, height) = ((view.width * view.scale).max(1.0) as u32, (tall * view.scale) as u32);
    let mut bars = Vec::new();
    let (step, thick) = ((4.0 * view.scale).max(2.0), (2.5 * view.scale).max(1.0) as u32);
    let mut x = 0.0;
    while x < width as f32 {
        let at = view.from + (x / width as f32) as f64 * (view.to - view.from);
        bars.push((x as u32, ((level(at) / 100.0 * (tall - 10.0)).max(2.0) * view.scale) as u32));
        x += step;
    }
    colors.map(|color| {
        let mut picture = Pixels::new(width, height);
        let pixels = picture.make_mut_slice();
        for &(x, tall) in &bars {
            let top = (height - tall.min(height)) / 2;
            for y in top..top + tall.min(height) {
                pixels[(y * width + x) as usize..(y * width + (x + thick).min(width)) as usize].fill(color);
            }
        }
        Image::from_rgba8(picture)
    })
}

/// Round times under the strip, each with how far along it is.
pub fn marks(view: View) -> Vec<(String, f64)> {
    let span = view.to - view.from;
    let most = (view.width / 75.0).max(1.0) as f64;
    let step = [1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0].into_iter().find(|step| span / step <= most).unwrap_or(3600.0);
    let first = (view.from / step).ceil() as u32;
    (first..).map(|i| i as f64 * step).take_while(|at| *at <= view.to).map(|at| (crate::library::length(at), (at - view.from) / span)).collect()
}

/// `4:16.3`
pub fn tenths(secs: f64) -> String {
    let tenths = (secs.max(0.0) * 10.0).round() as u64;
    format!("{}.{}", crate::library::length((tenths / 10) as f64), tenths % 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: View = View { from: 0.0, to: 300.0, width: 856.0, scale: 1.0 };

    #[test]
    fn a_closer_look_asks_for_the_pictures_it_lacks() {
        let mut have = HashMap::new();
        assert!(VIEW.missing(300.0, &have).is_empty());
        let close = View { from: 100.0, to: 140.0, ..VIEW };
        let missing = close.missing(300.0, &have);
        assert_eq!((missing.len(), missing[0]), (8, 1025));
        have.insert(1030, Pixels::new(1, 1));
        assert_eq!(close.missing(300.0, &have).len(), 7);
    }

    #[test]
    fn the_strip_is_as_large_as_the_screen_wants_it() {
        let sheet = Pixels::new(WIDTH * COLUMNS, HEIGHT * 4);
        let view = View { scale: 1.5, ..VIEW };
        let size = frames(view, 300.0, &sheet, &HashMap::new()).size();
        assert_eq!((size.width, size.height), (1284, 90));
        for loudness in [vec![], vec![vec![100, 0]]] {
            let [grey, pink] = curves(view, &loudness, &[1.0], &[], nvr_core::overlay::canvas::PINK);
            assert_eq!((grey.size().width, pink.size().height), (1284, 78));
        }
    }

    #[test]
    fn a_track_is_flat_where_it_is_muted() {
        let (loudness, mutes) = ([vec![80; 100], vec![60; 100]], [Mute { track: 0, from: 1.0, to: 2.0 }]);
        let at = |track, at| level(&loudness, &[1.0, 1.0], &mutes, track, at);
        assert_eq!([at(0, 0.5), at(0, 1.5), at(1, 1.5)], [80.0, 0.0, 60.0]);
        assert_eq!(lane(VIEW, &loudness, &[1.0, 1.0], &mutes, 0).size().height, 30);
    }

    #[test]
    fn times_are_written_as_needed() {
        assert_eq!([0.0, 256.32, 59.96].map(tenths), ["0:00.0", "4:16.3", "1:00.0"]);
        let texts = |view| marks(view).into_iter().map(|(text, _)| text).collect::<Vec<_>>();
        assert_eq!(texts(VIEW), ["0:00", "0:30", "1:00", "1:30", "2:00", "2:30", "3:00", "3:30", "4:00", "4:30", "5:00"]);
        assert_eq!(marks(View { from: 9.0, to: 13.0, ..VIEW })[1], ("0:10".to_string(), 0.25));
    }
}
