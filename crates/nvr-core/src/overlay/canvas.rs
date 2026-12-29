//! Drawing for the settings panel: pills, rings, text and pictures, into a
//! buffer of 32-bit pixels with premultiplied alpha.

use std::cell::OnceCell;
use std::collections::HashMap;

use fontdue::{Font, FontSettings, Metrics};

/// A colour as 0xRRGGBB. The config file has it as `"#rrggbb"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct Color(pub u32);

impl TryFrom<String> for Color {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let digits = text.strip_prefix('#').filter(|digits| digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let value = digits.and_then(|digits| u32::from_str_radix(digits, 16).ok());
        value.map(Self).ok_or_else(|| format!("a color is written like \"#ff2e88\", not \"{text}\""))
    }
}

impl std::fmt::Display for Color {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "#{:06x}", self.0)
    }
}

pub const BLACK: Color = Color(0x050505);
pub const PINK: Color = Color(0xff2e88);
pub const DEEP_PINK: Color = Color(0xa80f55);
pub const PALE_PINK: Color = Color(0xffc2dd);
pub const WHITE: Color = Color(0xf7f7f8);
pub const GREY: Color = Color(0xa0a0a8);
/// Hairlines and the outlines of controls that are off.
pub const LINE: Color = Color(0x2c2c31);

/// A rectangle in panel units.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub fn middle(self) -> f32 {
        self.y + self.h / 2.0
    }

    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// The rectangle grown by `by` on every side; shrunk when negative.
    pub fn grown(self, by: f32) -> Self {
        Self::new(self.x - by, self.y - by, self.w + 2.0 * by, self.h + 2.0 * by)
    }
}

/// The cuts of Archivo that ship inside the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Face {
    Regular,
    SemiBold,
    /// Semi-condensed extra bold, for the wordmark.
    Wordmark,
}

/// The writing systems that Archivo has no letters for. Cut-down Noto fonts,
/// made by `packaging/fonts.sh`, ship inside the program for them.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Cyrillic,
    Chinese,
    Japanese,
    Korean,
    Arabic,
}

#[cfg(test)]
impl Family {
    /// The font that stands for `face`. Noto Sans CJK has no semi-bold, so
    /// its medium stands for that one.
    pub fn bytes(self, face: Face) -> &'static [u8] {
        let regular = face == Face::Regular;
        match self {
            Self::Cyrillic if regular => include_bytes!("../../assets/NotoSans-Cyrillic-Regular.ttf"),
            Self::Cyrillic => include_bytes!("../../assets/NotoSans-Cyrillic-SemiBold.ttf"),
            Self::Chinese if regular => include_bytes!("../../assets/NotoSansSC-Regular.otf"),
            Self::Chinese => include_bytes!("../../assets/NotoSansSC-Medium.otf"),
            Self::Japanese if regular => include_bytes!("../../assets/NotoSansJP-Regular.otf"),
            Self::Japanese => include_bytes!("../../assets/NotoSansJP-Medium.otf"),
            Self::Korean if regular => include_bytes!("../../assets/NotoSansKR-Regular.otf"),
            Self::Korean => include_bytes!("../../assets/NotoSansKR-Medium.otf"),
            Self::Arabic if regular => include_bytes!("../../assets/NotoSansArabic-Regular.ttf"),
            Self::Arabic => include_bytes!("../../assets/NotoSansArabic-SemiBold.ttf"),
        }
    }
}

/// Added to every space, the no-break one too, as a share of the font size.
/// Archivo's own space is so narrow that at the panel's sizes, where letters
/// start on whole pixels, words run together.
const WIDER_SPACE: f32 = 0.08;

/// Whether a line may end at `character`. It may at white space, but not at the
/// spaces that are there to keep their two sides together, such as the one
/// that French sets before a question mark.
pub(super) fn may_end_a_line(character: char) -> bool {
    character.is_whitespace() && !holds_words(character)
}

/// Whether `character` is such a space.
fn holds_words(character: char) -> bool {
    matches!(character, '\u{a0}' | '\u{202f}' | '\u{2007}')
}

pub struct Fonts {
    /// The fonts, and the height of their capital letters as a share of the
    /// font size. Read when needed first, as that takes milliseconds.
    faces: [OnceCell<(Font, f32)>; 3],
    /// Rendered glyphs by face, character and pixel size.
    glyphs: HashMap<(Face, char, u32), (Metrics, Vec<u8>)>,
}

fn font(faces: &[OnceCell<(Font, f32)>; 3], face: Face) -> &(Font, f32) {
    faces[face as usize].get_or_init(|| {
        let bytes: &[u8] = match face {
            Face::Regular => include_bytes!("../../assets/Archivo-Regular.ttf"),
            Face::SemiBold => include_bytes!("../../assets/Archivo-SemiBold.ttf"),
            Face::Wordmark => include_bytes!("../../assets/ArchivoSemiCondensed-ExtraBold.ttf"),
        };
        let font = Font::from_bytes(bytes, FontSettings::default()).expect("the built-in font is valid");
        let capital = font.metrics('H', 1000.0).height as f32 / 1000.0;
        (font, capital)
    })
}

impl Fonts {
    pub fn new() -> Self {
        Self { faces: [const { OnceCell::new() }; 3], glyphs: HashMap::new() }
    }

    fn face(&self, face: Face) -> &(Font, f32) {
        font(&self.faces, face)
    }

    /// How far `character` moves the pen at `size`.
    fn advance(&self, face: Face, size: f32, character: char) -> f32 {
        let wider = if matches!(character, ' ' | '\u{a0}') { WIDER_SPACE * size } else { 0.0 };
        self.face(face).0.metrics(character, size).advance_width + wider
    }

    /// Width of `text` set at `size`.
    pub fn width(&self, face: Face, size: f32, text: &str) -> f32 {
        text.chars().map(|character| self.advance(face, size, character)).sum()
    }

    /// Whether `face` has a sign for all of `text`.
    pub fn has(&self, face: Face, text: &str) -> bool {
        text.chars().all(|character| self.face(face).0.lookup_glyph_index(character) != 0)
    }

    /// Height of a capital letter at `size`.
    pub fn cap_height(&self, face: Face, size: f32) -> f32 {
        self.face(face).1 * size
    }

    /// Breaks `text` at spaces into at most `lines` lines no wider than
    /// `width`. A no-break space is part of the word around it. What does not
    /// fit is cut, and the last line then ends in three dots. A no-break space
    /// that `face` has no sign for becomes the one it has, U+00A0, so that a
    /// name of a window never shows a box for it.
    pub fn wrap(&self, face: Face, size: f32, text: &str, width: f32, lines: usize) -> Vec<String> {
        let drawn = |character: char| if holds_words(character) && !self.has(face, character.encode_utf8(&mut [0; 4])) { '\u{a0}' } else { character };
        let text: String = text.chars().map(drawn).collect();
        let advance = |character: char| self.advance(face, size, character);
        let add = |start: f32, text: &str| text.chars().fold(start, |sum, character| sum + advance(character));
        let mut out: Vec<String> = Vec::new();
        // Width of the last line, added to as the line grows.
        let mut last = 0.0;
        let mut words = text.split(may_end_a_line).filter(|word| !word.is_empty());
        while let Some(word) = words.next() {
            let longer = add(last + advance(' '), word);
            let fits = !out.is_empty() && longer <= width;
            let full = out.len() >= lines;
            match out.last_mut() {
                Some(line) if fits => {
                    line.push(' ');
                    line.push_str(word);
                    last = longer;
                }
                Some(line) if full => {
                    // Out of lines: `word` and the rest are dropped.
                    line.push_str(" …");
                    words.by_ref().for_each(drop);
                }
                _ => {
                    out.push(word.to_string());
                    last = add(0.0, word);
                }
            }
        }
        let dots = advance('…');
        for line in &mut out {
            // A single word longer than the line, or a line the dots pushed over.
            if self.width(face, size, line) > width {
                let kept = line.trim_end_matches('…').trim_end();
                // The longest beginning that fits with the dots after it.
                let (mut end, mut sum) = (0, 0.0);
                for (at, character) in kept.char_indices() {
                    sum += advance(character);
                    if sum + dots <= width {
                        end = at + character.len_utf8();
                    }
                }
                *line = kept[..end].trim_end().to_string() + "…";
            }
        }
        out
    }

    fn glyph(&mut self, face: Face, character: char, pixels: f32) -> &(Metrics, Vec<u8>) {
        let font = &font(&self.faces, face).0;
        self.glyphs.entry((face, character, pixels.to_bits())).or_insert_with(|| font.rasterize(character, pixels))
    }
}

/// A picture in one colour: how much of each of its pixels is covered, of 255.
pub struct Stencil {
    width: usize,
    height: usize,
    cover: &'static [u8],
}

impl Stencil {
    /// The horse of Renver's mark. `horse.pgm` is `horse.svg` drawn 330 pixels
    /// wide, with the black around it cut off.
    pub fn horse() -> Self {
        Self::read(include_bytes!("../../assets/horse.pgm")).expect("the built-in picture is valid")
    }

    /// The two letters 文 and A of the button for the languages.
    /// `translate.pgm` is `translate.svg` drawn 96 pixels high in white on
    /// black. The letters are the outlines of 文 in the bold Noto Sans CJK SC,
    /// which is as heavy as the other one, and of A in `Archivo-SemiBold.ttf`.
    pub fn translate() -> Self {
        Self::read(include_bytes!("../../assets/translate.pgm")).expect("the built-in picture is valid")
    }

    /// Reads a binary PGM file: "P5", the width, the height and 255, each with
    /// a space or a line end after it, then one byte per pixel.
    fn read(file: &'static [u8]) -> Option<Self> {
        let mut parts = file.splitn(5, u8::is_ascii_whitespace);
        let mut word = || std::str::from_utf8(parts.next()?).ok();
        let (kind, width, height, most) = (word()?, word()?.parse().ok()?, word()?.parse().ok()?, word()?);
        let cover = parts.next()?;
        (kind == "P5" && most == "255" && cover.len() == width * height).then_some(Self { width, height, cover })
    }

    /// Its width for each unit of its height.
    pub fn aspect(&self) -> f32 {
        self.width as f32 / self.height as f32
    }
}

/// A pixel buffer to draw the panel into. Shapes are given in panel units and
/// placed by `scale` and `origin`.
pub struct Canvas<'a> {
    pixels: &'a mut [u32],
    width: usize,
    height: usize,
    /// Buffer pixels per panel unit.
    scale: f32,
    /// Buffer position of the panel's top left corner.
    origin: (f32, f32),
}

/// Lays `color`, seen through `alpha` of 255, over the pixel.
#[inline]
fn blend(pixel: &mut u32, color: Color, alpha: u32) {
    if alpha >= 255 {
        *pixel = 0xff00_0000 | color.0;
        return;
    }
    let (under, rest) = (*pixel, 255 - alpha);
    let mix = |shift: u32, source: u32| ((source * alpha + (under >> shift & 0xff) * rest + 127) / 255) << shift;
    *pixel = mix(24, 255) | mix(16, color.0 >> 16 & 0xff) | mix(8, color.0 >> 8 & 0xff) | mix(0, color.0 & 0xff);
}

/// How far `point` is from the line between `from` and `to`.
#[inline]
fn from_line(point: (f32, f32), from: (f32, f32), to: (f32, f32)) -> f32 {
    let (along, off) = ((to.0 - from.0, to.1 - from.1), (point.0 - from.0, point.1 - from.1));
    let length = along.0 * along.0 + along.1 * along.1;
    let share = if length > 0.0 { ((off.0 * along.0 + off.1 * along.1) / length).clamp(0.0, 1.0) } else { 0.0 };
    ((off.0 - along.0 * share).powi(2) + (off.1 - along.1 * share).powi(2)).sqrt()
}

/// The outline through `corners` with a curve in place of each corner. The
/// curve starts `radius` before the corner, or halfway along a shorter side.
fn rounded(corners: &[(f32, f32)], radius: f32) -> Vec<(f32, f32)> {
    const STEPS: usize = 5;
    let count = corners.len();
    let mut points = Vec::with_capacity(count * (STEPS + 1));
    for (index, corner) in corners.iter().enumerate() {
        let towards = |other: (f32, f32)| {
            let (x, y) = (other.0 - corner.0, other.1 - corner.1);
            let share = (radius / (x * x + y * y).sqrt().max(f32::EPSILON)).min(0.5);
            (corner.0 + x * share, corner.1 + y * share)
        };
        let (start, end) = (towards(corners[(index + count - 1) % count]), towards(corners[(index + 1) % count]));
        for step in 0..=STEPS {
            let t = step as f32 / STEPS as f32;
            let mix = |a: f32, b: f32, c: f32| (1.0 - t).powi(2) * a + 2.0 * t * (1.0 - t) * b + t * t * c;
            points.push((mix(start.0, corner.0, end.0), mix(start.1, corner.1, end.1)));
        }
    }
    points
}

impl<'a> Canvas<'a> {
    pub fn new(pixels: &'a mut [u32], width: usize, height: usize) -> Self {
        assert_eq!(pixels.len(), width * height);
        Self { pixels, width, height, scale: 1.0, origin: (0.0, 0.0) }
    }

    /// Places the panel: `scale` buffer pixels per unit, top left at `origin`.
    pub fn place(&mut self, scale: f32, origin: (f32, f32)) {
        (self.scale, self.origin) = (scale, origin);
    }

    /// Replaces every pixel with `color` at `alpha` of 1.
    pub fn clear(&mut self, color: Color, alpha: f32) {
        let mut pixel = 0;
        blend(&mut pixel, color, (alpha * 255.0).round() as u32);
        self.pixels.fill(pixel);
    }

    /// A filled rectangle with rounded corners. A radius of half the height
    /// or more gives a pill.
    pub fn pill(&mut self, rect: Rect, radius: f32, color: Color) {
        self.shape(rect, radius, None, color);
    }

    /// The outline of a pill, `thickness` wide, inside `rect`.
    pub fn ring(&mut self, rect: Rect, radius: f32, thickness: f32, color: Color) {
        self.shape(rect, radius, Some(thickness), color);
    }

    fn shape(&mut self, rect: Rect, radius: f32, thickness: Option<f32>, color: Color) {
        let scale = self.scale;
        let (w, h) = (rect.w * scale, rect.h * scale);
        let (left, top) = (rect.x * scale + self.origin.0, rect.y * scale + self.origin.1);
        let radius = (radius * scale).min(w / 2.0).min(h / 2.0).max(0.0);
        let (center_x, center_y) = (left + w / 2.0, top + h / 2.0);
        // The straight part: the rectangle with the corner radius taken off.
        let (inner_x, inner_y) = (w / 2.0 - radius, h / 2.0 - radius);
        self.cover([left, top, left + w, top + h], thickness, color, |x, y| {
            let (off_x, off_y) = ((x - center_x).abs() - inner_x, (y - center_y).abs() - inner_y);
            let outside = (off_x.max(0.0).powi(2) + off_y.max(0.0).powi(2)).sqrt();
            outside + off_x.max(off_y).min(0.0) - radius
        });
    }

    /// A filled shape with straight sides, or its outline `thickness` wide.
    /// `corners` go around it, and `radius` rounds them.
    pub fn polygon(&mut self, corners: &[(f32, f32)], radius: f32, thickness: Option<f32>, color: Color) {
        let points: Vec<(f32, f32)> = rounded(corners, radius).into_iter().map(|(x, y)| (x * self.scale + self.origin.0, y * self.scale + self.origin.1)).collect();
        let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for (x, y) in &points {
            bounds = [bounds[0].min(*x), bounds[1].min(*y), bounds[2].max(*x), bounds[3].max(*y)];
        }
        self.cover(bounds, thickness, color, |x, y| {
            let (mut nearest, mut inside) = (f32::MAX, false);
            for (index, from) in points.iter().enumerate() {
                let to = points[(index + 1) % points.len()];
                nearest = nearest.min(from_line((x, y), *from, to));
                // A line to the far left crosses the edge.
                if (from.1 > y) != (to.1 > y) && x > from.0 + (y - from.1) / (to.1 - from.1) * (to.0 - from.0) {
                    inside = !inside;
                }
            }
            if inside { -nearest } else { nearest }
        });
    }

    /// A line with round ends, `width` wide.
    pub fn line(&mut self, from: (f32, f32), to: (f32, f32), width: f32, color: Color) {
        let place = |(x, y): (f32, f32)| (x * self.scale + self.origin.0, y * self.scale + self.origin.1);
        let (from, to, half) = (place(from), place(to), width * self.scale / 2.0);
        let bounds = [from.0.min(to.0) - half, from.1.min(to.1) - half, from.0.max(to.0) + half, from.1.max(to.1) + half];
        self.cover(bounds, None, color, |x, y| from_line((x, y), from, to) - half);
    }

    /// Colours the pixels inside a shape, or those of its outline. `bounds`
    /// are its left, top, right and bottom in the buffer, and `distance`
    /// gives how far a point is from its edge, negative inside.
    fn cover(&mut self, bounds: [f32; 4], thickness: Option<f32>, color: Color, distance: impl Fn(f32, f32) -> f32) {
        let thickness = thickness.map(|t| t * self.scale);
        let [left, top, right, bottom] = bounds;
        let columns = (left.floor().max(0.0) as usize)..(right.ceil().clamp(0.0, self.width as f32) as usize);
        let rows = (top.floor().max(0.0) as usize)..(bottom.ceil().clamp(0.0, self.height as f32) as usize);
        for y in rows {
            let row = &mut self.pixels[y * self.width..(y + 1) * self.width];
            let mut x = columns.start;
            while x < columns.end {
                let distance = distance(x as f32 + 0.5, y as f32 + 0.5);
                let mut cover = (0.5 - distance).clamp(0.0, 1.0);
                if let Some(thickness) = thickness {
                    cover *= (0.5 + distance + thickness).clamp(0.0, 1.0);
                }
                // The distance changes by 1 per pixel at most, so this far
                // from the edge the next pixels are covered like this one.
                let alike = (distance.abs() - thickness.unwrap_or(0.0) - 1.0).max(0.0) as usize;
                let end = (x + 1 + alike).min(columns.end);
                if cover > 0.0 {
                    let alpha = (cover * 255.0).round() as u32;
                    row[x..end].iter_mut().for_each(|pixel| blend(pixel, color, alpha));
                }
                x = end;
            }
        }
    }

    /// A picture in `color`, stretched over `rect`.
    pub fn stencil(&mut self, stencil: &Stencil, rect: Rect, color: Color) {
        let (left, top) = (rect.x * self.scale + self.origin.0, rect.y * self.scale + self.origin.1);
        let (right, bottom) = (left + rect.w * self.scale, top + rect.h * self.scale);
        // Pixels of the picture per pixel of the buffer.
        let (step_x, step_y) = (stencil.width as f32 / (right - left), stencil.height as f32 / (bottom - top));
        // The part of the picture under the buffer pixel `at`, along one axis.
        let under = |at: usize, start: f32, step: f32, size: usize| (((at as f32 - start) * step).max(0.0), ((at as f32 + 1.0 - start) * step).min(size as f32));
        let columns = (left.floor().max(0.0) as usize)..(right.ceil().clamp(0.0, self.width as f32) as usize);
        let rows = (top.floor().max(0.0) as usize)..(bottom.ceil().clamp(0.0, self.height as f32) as usize);
        for y in rows {
            let (from_y, to_y) = under(y, top, step_y, stencil.height);
            for x in columns.clone() {
                let (from_x, to_x) = under(x, left, step_x, stencil.width);
                // Each pixel of the picture counts by the share of it that is
                // under this pixel of the buffer.
                let mut sum = 0.0;
                for row in from_y as usize..to_y.ceil() as usize {
                    let tall = to_y.min(row as f32 + 1.0) - from_y.max(row as f32);
                    for column in from_x as usize..to_x.ceil() as usize {
                        let wide = to_x.min(column as f32 + 1.0) - from_x.max(column as f32);
                        sum += stencil.cover[row * stencil.width + column] as f32 * wide * tall;
                    }
                }
                let alpha = (sum / (step_x * step_y)).round() as u32;
                if alpha > 0 {
                    blend(&mut self.pixels[y * self.width + x], color, alpha);
                }
            }
        }
    }

    /// Text with its left end at `x` and its baseline at `baseline`.
    #[allow(clippy::too_many_arguments)]
    pub fn text(&mut self, fonts: &mut Fonts, face: Face, size: f32, x: f32, baseline: f32, color: Color, text: &str) {
        let pixels = size * self.scale;
        let mut pen = x * self.scale + self.origin.0;
        let base = (baseline * self.scale + self.origin.1).round() as i64;
        for character in text.chars() {
            let advance = fonts.advance(face, pixels, character);
            let (metrics, cover) = fonts.glyph(face, character, pixels);
            let left = pen.round() as i64 + metrics.xmin as i64;
            let top = base - metrics.ymin as i64 - metrics.height as i64;
            for row in 0..metrics.height {
                let y = top + row as i64;
                if y < 0 || y >= self.height as i64 {
                    continue;
                }
                for column in 0..metrics.width {
                    let x = left + column as i64;
                    if x >= 0 && x < self.width as i64 {
                        blend(&mut self.pixels[y as usize * self.width + x as usize], color, cover[row * metrics.width + column] as u32);
                    }
                }
            }
            pen += advance;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pill_is_solid_inside_and_leaves_its_corners_out() {
        let mut pixels = vec![0u32; 40 * 20];
        let mut canvas = Canvas::new(&mut pixels, 40, 20);
        canvas.pill(Rect::new(0.0, 0.0, 40.0, 20.0), 10.0, PINK);
        assert_eq!(pixels[10 * 40 + 20], 0xffff2e88);
        assert_eq!(pixels[0], 0, "the corner is outside the rounding");
        assert_eq!(pixels[10 * 40 + 1], 0xffff2e88, "the middle row is solid one pixel in from its left end");
        assert!(pixels[10 * 40] >> 24 > 0xf0, "and its first pixel is nearly so");
    }

    #[test]
    fn a_ring_is_hollow() {
        let mut pixels = vec![0u32; 40 * 20];
        let mut canvas = Canvas::new(&mut pixels, 40, 20);
        canvas.ring(Rect::new(0.0, 0.0, 40.0, 20.0), 10.0, 2.0, WHITE);
        assert_eq!(pixels[10 * 40 + 20], 0);
        assert_eq!(pixels[20], 0xfff7f7f8, "top edge");
        assert_eq!(pixels[19 * 40 + 20], 0xfff7f7f8, "bottom edge");
    }

    #[test]
    fn scale_and_origin_place_the_shape() {
        let mut pixels = vec![0u32; 40 * 40];
        let mut canvas = Canvas::new(&mut pixels, 40, 40);
        canvas.place(2.0, (10.0, 20.0));
        canvas.pill(Rect::new(0.0, 0.0, 10.0, 5.0), 0.0, WHITE);
        assert_eq!(pixels[20 * 40 + 10], 0xfff7f7f8);
        assert_eq!(pixels[29 * 40 + 29], 0xfff7f7f8);
        assert_eq!(pixels[19 * 40 + 10], 0);
        assert_eq!(pixels[30 * 40 + 29], 0);
    }

    #[test]
    fn half_covered_pixels_are_blended_with_premultiplied_alpha() {
        let mut pixel = 0;
        blend(&mut pixel, Color(0xffffff), 128);
        assert_eq!(pixel, 0x80808080);
        blend(&mut pixel, Color(0x000000), 255);
        assert_eq!(pixel, 0xff000000);
    }

    #[test]
    fn a_picture_is_read_and_drawn_at_any_size() {
        // Two pixels: the left one covered, the right one not.
        let stencil = Stencil::read(b"P5\n2 1\n255\n\xff\x00").unwrap();
        assert_eq!(stencil.aspect(), 2.0);
        let mut pixels = vec![0u32; 8 * 4];
        Canvas::new(&mut pixels, 8, 4).stencil(&stencil, Rect::new(1.0, 1.0, 6.0, 2.0), PINK);
        assert_eq!(pixels[8..16], [0, 0xffff2e88, 0xffff2e88, 0xffff2e88, 0, 0, 0, 0], "larger than the picture");
        assert_eq!(pixels[..8], [0; 8], "nothing above it");
        let mut pixels = vec![0u32; 2];
        Canvas::new(&mut pixels, 2, 1).stencil(&stencil, Rect::new(0.0, 0.0, 1.0, 1.0), Color(0xffffff));
        assert_eq!(pixels, [0x80808080, 0], "smaller: one pixel holds both, half covered");
        assert!(Stencil::read(b"P5\n2 2\n255\n\xff\x00").is_none(), "too few pixels");
        let horse = Stencil::horse();
        assert!((1.5..1.8).contains(&horse.aspect()), "the horse is wider than tall");
        assert_eq!(Stencil::translate().aspect(), 1.0);
    }

    #[test]
    fn the_built_in_fonts_are_read_and_small() {
        for (family, sample, most) in [
            (Family::Cyrillic, 'Я', 40_000),
            (Family::Chinese, '录', 900_000),
            (Family::Japanese, 'あ', 800_000),
            (Family::Korean, '한', 400_000),
            (Family::Arabic, 'ب', 250_000),
        ] {
            for face in [Face::Regular, Face::SemiBold] {
                let bytes = family.bytes(face);
                assert!(bytes.len() <= most, "{family:?} {face:?}: {}", bytes.len());
                let font = Font::from_bytes(bytes, FontSettings::default()).unwrap();
                assert_ne!(font.lookup_glyph_index(sample), 0, "{family:?} {face:?}");
            }
        }
    }

    #[test]
    fn text_has_width_and_leaves_ink() {
        let mut fonts = Fonts::new();
        let width = fonts.width(Face::SemiBold, 16.0, "Renver");
        assert!((35.0..70.0).contains(&width), "width {width}");
        assert_eq!(fonts.width(Face::SemiBold, 32.0, "Renver"), 2.0 * width);
        let cap = fonts.cap_height(Face::Regular, 100.0);
        assert!((60.0..80.0).contains(&cap), "cap height {cap}");
        let mut pixels = vec![0u32; 100 * 30];
        Canvas::new(&mut pixels, 100, 30).text(&mut fonts, Face::SemiBold, 16.0, 2.0, 20.0, WHITE, "Renver");
        assert!(pixels.contains(&0xfff7f7f8));
        assert!(pixels[25 * 100..].iter().all(|pixel| *pixel == 0), "nothing far below the baseline");
    }

    #[test]
    fn long_text_wraps_at_spaces_and_is_cut_with_dots() {
        let fonts = Fonts::new();
        let text = "not registered, add to your Sway config: bindsym Mod1+F10 exec nvr save";
        let lines = fonts.wrap(Face::Regular, 13.0, text, 300.0, 2);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines.join(" "), text);
        assert!(lines.iter().all(|line| fonts.width(Face::Regular, 13.0, line) <= 300.0));
        let cut = fonts.wrap(Face::Regular, 13.0, text, 300.0, 1);
        assert_eq!(cut.len(), 1);
        assert!(cut[0].ends_with('…') && fonts.width(Face::Regular, 13.0, &cut[0]) <= 300.0, "{cut:?}");
        assert_eq!(fonts.wrap(Face::Regular, 13.0, "short", 300.0, 2), ["short"]);
        assert!(fonts.wrap(Face::Regular, 13.0, "", 300.0, 2).is_empty());
    }

    #[test]
    fn a_no_break_space_holds_its_words_together() {
        let fonts = Fonts::new();
        let wrap = |text: &str, held: &str| fonts.wrap(Face::Regular, 13.0, text, fonts.width(Face::Regular, 13.0, held) + 1.0, 3);
        for space in ['\u{a0}', '\u{202f}', '\u{2007}'] {
            let lines = wrap(&format!("Démarrez-le avec{space}: nvr daemon"), "Démarrez-le avec");
            assert_eq!(lines[0], "Démarrez-le");
            // Neither face has a sign for the other two.
            assert!(lines[1].starts_with("avec\u{a0}:"), "{space:?}: {lines:?}");
        }
        let question = "Une mise à jour est prête. Continuer\u{a0}?";
        assert_eq!(wrap(question, "Une mise à jour est prête. Continuer"), ["Une mise à jour est prête.", "Continuer\u{a0}?"]);
    }

    #[test]
    fn a_held_space_without_a_glyph_is_drawn_as_one_the_font_has() {
        let fonts = Fonts::new();
        for face in [Face::Regular, Face::SemiBold] {
            // The narrow one, the one as wide as a figure, and the plain
            // no-break space, which the font has and which stays.
            for space in ['\u{202f}', '\u{2007}', '\u{a0}'] {
                let title = format!("Session 10:30{space}AM");
                let wide = fonts.wrap(face, 13.0, &title, 300.0, 2);
                assert_eq!(wide, ["Session 10:30\u{a0}AM"]);
                assert!(fonts.has(face, &wide[0]));
                let narrow = fonts.wrap(face, 13.0, &title, fonts.width(face, 13.0, "10:30\u{a0}AM") + 1.0, 2);
                assert_eq!(narrow, ["Session", "10:30\u{a0}AM"]);
            }
        }
    }

    #[test]
    fn a_no_break_space_is_as_wide_as_a_plain_one() {
        let fonts = Fonts::new();
        for face in [Face::Regular, Face::SemiBold] {
            for size in [13.0, 15.0] {
                assert_eq!(fonts.width(face, size, "750\u{a0}Mo"), fonts.width(face, size, "750 Mo"), "{face:?} at {size}");
            }
        }
    }

    #[test]
    fn a_plain_space_still_ends_a_line() {
        let fonts = Fonts::new();
        let wrap = |text: &str, held: &str| fonts.wrap(Face::Regular, 13.0, text, fonts.width(Face::Regular, 13.0, held) + 1.0, 3);
        assert_eq!(wrap("Démarrez-le avec : nvr daemon", "Démarrez-le avec"), ["Démarrez-le avec", ": nvr daemon"]);
        assert_eq!(wrap("Une mise à jour est prête. Continuer ?", "Une mise à jour est prête. Continuer"), ["Une mise à jour est prête. Continuer", "?"]);
    }

    #[test]
    fn words_held_together_are_cut_like_one_word() {
        let fonts = Fonts::new();
        let width = |text: &str| fonts.width(Face::Regular, 13.0, text);
        // One word too long for its line.
        let held = "Clip\u{a0}de\u{a0}30\u{a0}s\u{a0}enregistré";
        let cut = fonts.wrap(Face::Regular, 13.0, held, width("Clip\u{a0}de\u{a0}30") + 1.0, 2);
        assert_eq!(cut.len(), 1, "{cut:?}");
        assert!(cut[0].ends_with('…') && held.starts_with(cut[0].trim_end_matches('…')), "{cut:?}");
        assert!(width(&cut[0]) <= width("Clip\u{a0}de\u{a0}30") + 1.0, "{cut:?}");
        // Out of lines: the held words are dropped together.
        let room = width("Durée de 30 …") + 1.0;
        assert_eq!(fonts.wrap(Face::Regular, 13.0, "Durée de 30\u{a0}secondes", room, 1), ["Durée de …"]);
    }

    #[test]
    fn a_text_without_such_spaces_wraps_as_before() {
        let fonts = Fonts::new();
        let wrap = |text: &str, width: f32| fonts.wrap(Face::Regular, 13.0, text, width, 3);
        // Notes of the panel in English, at widths that it has.
        assert_eq!(wrap("Drag to move it. Only your clips show it, not your screen.", 146.0), ["Drag to move it. Only", "your clips show it, not", "your screen."]);
        assert_eq!(wrap("Say your phrase to save a clip. Renver uses the microphone for it while it records.", 320.0), ["Say your phrase to save a clip. Renver uses the", "microphone for it while it records."]);
        assert_eq!(wrap("Picking a color turns on the custom theme. The config file takes any other color too.", 468.0), ["Picking a color turns on the custom theme. The config file takes any other color", "too."]);
    }

    /// Says how long a font takes, with `cargo test -- --ignored`.
    #[test]
    #[ignore = "measures"]
    fn reading_a_font_is_measured() {
        for face in [Face::Regular, Face::SemiBold, Face::Wordmark] {
            let (fonts, start) = (Fonts::new(), std::time::Instant::now());
            fonts.face(face);
            eprintln!("{face:?}: {:?}", start.elapsed());
        }
    }
}
