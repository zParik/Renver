//! What is changed in the picture of a part: areas that nobody can read any
//! more, a crop, another size and a mark in the corner.

use std::ffi::OsString;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::{run, system};

/// A blurred area is made of so many blocks for the height of the picture.
/// Text of a game is lower than one block, so nothing of it is left.
const BLOCKS: f64 = 24.0;
/// The shorter side of a cropped picture, at least. Players show a smaller one
/// as a stamp.
const LEAST: f64 = 720.0;
/// Height of the mark and its distance from the edges, for the shorter side.
const MARK: f64 = 0.05;
const MARK_GAP: f64 = 0.03;

/// A part of the picture. All numbers go from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// A small picture, four bytes for each pixel: red, green, blue, opacity.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The changes, in the order in which they are made.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    pub blurs: Vec<Area>,
    pub crop: Option<Area>,
    /// The shorter side of the picture, in pixels. Without one it stays.
    pub side: Option<u32>,
    pub mark: Option<Mark>,
}

/// The crop in pixels, on even numbers. Its size counts more than its place, so
/// that a shape such as 9:16 is met.
fn cropped(area: Area, (width, height): (u32, u32)) -> (u32, u32, u32, u32) {
    let line = |from: f64, long: f64, all: u32| {
        let all = all & !1;
        let even = |share: f64| (share.clamp(0.0, 1.0) * f64::from(all) / 2.0).round() as u32 * 2;
        let long = even(long).max(2);
        (even(from).min(all - long), long)
    };
    let ((x, w), (y, h)) = (line(area.x, area.w, width), line(area.y, area.h, height));
    (x, y, w, h)
}

/// All pixels that a blurred area touches, on even numbers.
fn pixels(area: Area, (width, height): (u32, u32)) -> (u32, u32, u32, u32) {
    let line = |from: f64, long: f64, all: u32| {
        let all = all & !1;
        let start = ((from.clamp(0.0, 1.0) * f64::from(all)) as u32 & !1).min(all.saturating_sub(2));
        let end = (((from + long).clamp(0.0, 1.0) * f64::from(all)).ceil() as u32).next_multiple_of(2);
        (start, end.clamp(start + 2, all.max(2)) - start)
    };
    let ((x, w), (y, h)) = (line(area.x, area.w, width), line(area.y, area.h, height));
    (x, y, w, h)
}

/// The filter that blurs these areas of a picture, without names for what goes
/// in and out. Empty when there are none.
pub fn blur(areas: &[Area], size: (u32, u32)) -> String {
    let block = (f64::from(size.1) / BLOCKS).max(2.0);
    let blocks = |long: u32| (f64::from(long) / block).round().max(1.0);
    let each = areas.iter().enumerate().map(|(i, area)| {
        let (x, y, w, h) = pixels(*area, size);
        // The few blocks are all that is left of it, so nobody gets it back.
        format!("split[a{i}][b{i}];[b{i}]crop={w}:{h}:{x}:{y},scale={}:{}:flags=area,scale={w}:{h}:flags=bilinear,gblur=sigma={:.0}:steps=2[c{i}];[a{i}][c{i}]overlay={x}:{y}", blocks(w), blocks(h), block / 3.0)
    });
    each.collect::<Vec<_>>().join(",")
}

impl Look {
    /// Whether the picture stays as it is.
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }

    /// How large the picture becomes.
    fn result(&self, size: (u32, u32)) -> (u32, u32) {
        let (_, _, w, h) = self.crop.map_or((0, 0, size.0 & !1, size.1 & !1), |area| cropped(area, size));
        let short = f64::from(w.min(h));
        let wanted = match self.side {
            Some(side) => f64::from(side),
            None if self.crop.is_some() => short.max(LEAST.min(f64::from(size.0.min(size.1)))),
            None => short,
        };
        let even = |long: u32| ((f64::from(long) * wanted / short / 2.0).round() as u32 * 2).max(2);
        (even(w), even(h))
    }

    /// The filter from the picture of the first input, and the mark in the
    /// second, to `[pic]`.
    fn filter(&self, size: (u32, u32)) -> String {
        let mut steps = Vec::new();
        if !self.blurs.is_empty() {
            steps.push(blur(&self.blurs, size));
        }
        if let Some(crop) = self.crop {
            let (x, y, w, h) = cropped(crop, size);
            steps.push(format!("crop={w}:{h}:{x}:{y}"));
        }
        let (width, height) = self.result(size);
        steps.push(format!("scale={width}:{height}:flags=lanczos,setsar=1"));
        let picture = format!("[0:V:0]{}", steps.join(","));
        if self.mark.is_none() {
            return format!("{picture},format=yuv420p[pic]");
        }
        let short = f64::from(width.min(height));
        let (high, gap) = ((short * MARK).round().max(8.0), (short * MARK_GAP).round());
        format!("{picture}[plain];[1:v]scale=-1:{high}:flags=area[mark];[plain][mark]overlay=W-w-{gap}:H-h-{gap},format=yuv420p[pic]")
    }

    /// The arguments for all of it: more inputs, the filter, and what to take.
    /// The mark is put into `folder`.
    pub(super) fn args(&self, size: (u32, u32), folder: &Path) -> Result<(Vec<OsString>, String), String> {
        let mut inputs = Vec::new();
        if let Some(mark) = &self.mark {
            let path = folder.join("mark.rgba");
            std::fs::write(&path, &mark.rgba).map_err(|e| format!("cannot write the watermark: {e}"))?;
            inputs.extend(["-f", "rawvideo", "-pixel_format", "rgba", "-video_size", &format!("{}x{}", mark.width, mark.height), "-i"].map(OsString::from));
            inputs.push(path.into());
        }
        Ok((inputs, self.filter(size)))
    }
}

/// How to encode the picture so that nobody sees that it was: on the graphics
/// card, and on the processor where that does not work.
pub(super) const ENCODERS: [&str; 2] = ["-c:v h264_nvenc -preset p5 -tune hq -rc vbr -cq 19 -b:v 0 -spatial-aq 1", "-c:v libx264 -preset veryfast -crf 18"];

/// Width and height of the picture in pixels.
pub(super) fn size(path: &Path, stop: &AtomicBool) -> Result<(u32, u32), String> {
    let mut command = system::tool("ffprobe");
    command.args(["-v", "error", "-select_streams", "V:0", "-of", "csv=p=0:s=x", "-show_entries", "stream=width,height"]).arg(path);
    let text = run(command, false, stop)?.text;
    let (width, height) = text.trim().lines().next().and_then(|line| line.trim_end_matches('x').split_once('x')).ok_or("the video has no picture")?;
    width.parse().ok().zip(height.parse().ok()).ok_or_else(|| "the video has no picture".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const QHD: (u32, u32) = (2560, 1440);

    fn area(x: f64, y: f64, w: f64, h: f64) -> Area {
        Area { x, y, w, h }
    }

    #[test]
    fn areas_stay_inside_and_on_even_pixels() {
        assert_eq!(pixels(area(0.0, 0.0, 1.0, 1.0), QHD), (0, 0, 2560, 1440));
        assert_eq!(pixels(area(0.9, 0.9, 0.5, 0.5), QHD), (2304, 1296, 256, 144));
        assert_eq!(pixels(area(1.0, 1.0, 0.0, 0.0), QHD), (2558, 1438, 2, 2));
        let (x, y, w, h) = pixels(area(0.3333, 0.1111, 0.2, 0.2), (1279, 719));
        assert!([x, y, w, h].iter().all(|n| n % 2 == 0) && x + w <= 1278 && y + h <= 718);
    }

    #[test]
    fn the_result_has_the_size_that_was_asked_for() {
        let tall = area(0.3, 0.0, 9.0 / 16.0 * 1440.0 / 2560.0, 1.0);
        let size = |crop, side| Look { crop, side, ..Look::default() }.result(QHD);
        assert_eq!(size(None, None), QHD);
        assert_eq!(size(None, Some(1080)), (1920, 1080));
        assert_eq!(size(Some(tall), None), (810, 1440));
        assert_eq!(size(Some(tall), Some(1080)), (1080, 1920));
        // In the middle, where it would start on an odd pixel.
        assert_eq!(size(Some(Area { x: (1.0 - tall.w) / 2.0, ..tall }), Some(720)), (720, 1280));
        assert_eq!(cropped(area(0.5, 0.5, 0.500_001, 0.5), QHD), (1280, 720, 1280, 720));
        // A close look is not a stamp.
        assert_eq!(size(Some(area(0.4, 0.4, 0.25, 0.25)), None), (1280, 720));
        assert_eq!(Look { crop: Some(area(0.0, 0.0, 0.5, 0.5)), ..Look::default() }.result((640, 360)), (640, 360));
    }

    #[test]
    fn a_blur_leaves_only_a_few_blocks() {
        assert_eq!(blur(&[], QHD), "");
        let one = blur(&[area(0.0, 0.0, 0.1, 0.05)], QHD);
        assert_eq!(one, "split[a0][b0];[b0]crop=256:72:0:0,scale=4:1:flags=area,scale=256:72:flags=bilinear,gblur=sigma=20:steps=2[c0];[a0][c0]overlay=0:0");
        assert!(blur(&[area(0.0, 0.0, 0.1, 0.1); 2], QHD).contains("overlay=0:0,split[a1][b1]"));
    }

    #[test]
    fn nothing_changed_is_plain() {
        assert!(Look::default().is_plain());
        assert!(!Look { side: Some(720), ..Look::default() }.is_plain());
    }
}
