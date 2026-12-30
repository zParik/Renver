//! Drawing for the settings panel: pills, rings, text and pictures, into a
//! buffer of 32-bit pixels with premultiplied alpha.

use std::cell::{Cell, OnceCell};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;

use fontdue::{Font, FontSettings, Metrics};
use harfrust::{Buffer, ShapeOptions, ShapePlan, ShaperFont};
use ttf_parser::{RawFace, Tag, cmap};
pub use unicode_bidi::Level;
use unicode_bidi::{BidiInfo, Direction};

use crate::lang::{Lang, runs_from_the_right};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    Cyrillic,
    Chinese,
    Japanese,
    Korean,
    Arabic,
}

impl Family {
    pub const ALL: [Family; 5] = [Self::Cyrillic, Self::Chinese, Self::Japanese, Self::Korean, Self::Arabic];

    /// The one that `lang` is written in, if that is not Archivo.
    pub fn of(lang: Lang) -> Option<Family> {
        match lang {
            Lang::Ru => Some(Self::Cyrillic),
            Lang::ZhHans => Some(Self::Chinese),
            Lang::Ja => Some(Self::Japanese),
            Lang::Ko => Some(Self::Korean),
            Lang::Ar => Some(Self::Arabic),
            Lang::En | Lang::Es | Lang::De | Lang::Fr | Lang::PtBr | Lang::It | Lang::Pl | Lang::Tr => None,
        }
    }

    /// The font that stands for `face`. Noto Sans CJK has no semi-bold, so
    /// its bold stands for that one: its medium looks light beside Archivo.
    pub fn bytes(self, face: Face) -> &'static [u8] {
        let regular = face == Face::Regular;
        match self {
            Self::Cyrillic if regular => include_bytes!("../../assets/NotoSans-Cyrillic-Regular.ttf"),
            Self::Cyrillic => include_bytes!("../../assets/NotoSans-Cyrillic-SemiBold.ttf"),
            Self::Chinese if regular => include_bytes!("../../assets/NotoSansSC-Regular.otf"),
            Self::Chinese => include_bytes!("../../assets/NotoSansSC-Bold.otf"),
            Self::Japanese if regular => include_bytes!("../../assets/NotoSansJP-Regular.otf"),
            Self::Japanese => include_bytes!("../../assets/NotoSansJP-Bold.otf"),
            Self::Korean if regular => include_bytes!("../../assets/NotoSansKR-Regular.otf"),
            Self::Korean => include_bytes!("../../assets/NotoSansKR-Bold.otf"),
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

/// Whether `character` is of Chinese or Japanese, which put no spaces between
/// their words. The signs and the wide letters that go with them are too, but
/// Hangul is not: Korean has spaces.
fn is_wide(character: char) -> bool {
    matches!(character, '\u{3000}'..='\u{303f}' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}')
}

/// Whether a line may end between `before` and `after`, which have no space
/// between them. It may beside a wide character, but a sign that closes
/// something never starts a line, and one that opens something never ends one.
pub(super) fn may_part(before: char, after: char) -> bool {
    // Asked first, because it says no to every pair of a Latin text.
    let wide = is_wide(before) || is_wide(after);
    // Nobody sees a mark for the order, so it stays with what it is beside.
    wide && !(steers(before) || steers(after) || holds_words(before) || holds_words(after) || "（「『【〈《“‘".contains(before) || "。，、．！？：；）」』】〉》”’…ー".contains(after))
}

/// Whether `character` is a kana, which only Japanese has.
fn is_kana(character: char) -> bool {
    matches!(character, '\u{3040}'..='\u{30ff}')
}

/// Whether `character` is a mark that steers the order of a text from both
/// sides. It is never drawn and has no width.
pub(super) fn steers(character: char) -> bool {
    matches!(character, '\u{2066}'..='\u{2069}' | '\u{202a}'..='\u{202e}' | '\u{200e}' | '\u{200f}' | '\u{61c}')
}

/// Whether `text` could have a character of one of these two kinds. It says no
/// at once to the many texts whose characters all come before U+0590.
fn may_run_both_ways(text: &str) -> bool {
    // The first byte of U+0590. Those that go on with a character are lower.
    text.bytes().any(|byte| byte >= 0xd6)
}

/// Whether `character` is a letter of Arabic, or a mark over or under one. The
/// digits and the signs between the words are not.
fn joins(character: char) -> bool {
    matches!(character, '\u{610}'..='\u{61a}' | '\u{620}'..='\u{65f}' | '\u{66e}'..='\u{6d3}' | '\u{6d5}'..='\u{6dc}' | '\u{6df}'..='\u{6e8}' | '\u{6ea}'..='\u{6ef}' | '\u{6fa}'..='\u{6fc}' | '\u{6ff}')
}

/// What is drawn for `character` where the text runs from the right: for a
/// bracket its partner, so that it still opens towards what it holds.
fn turned(character: char) -> char {
    const BRACKETS: [char; 10] = ['(', ')', '[', ']', '{', '}', '<', '>', '«', '»'];
    BRACKETS.iter().position(|bracket| *bracket == character).map_or(character, |at| BRACKETS[at ^ 1])
}

/// A line of a longer text, or what was left of one that was cut. It is set in
/// the fonts that the whole text is set in, also where it has no kana itself,
/// and in the order that it has as a part of the whole.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Line {
    pub text: String,
    /// Whether the whole text has kana.
    kana: bool,
    /// As in `Piece`.
    levels: Option<Vec<Level>>,
}

impl From<String> for Line {
    fn from(text: String) -> Self {
        Self { kana: text.contains(is_kana), text, levels: None }
    }
}

/// A text to measure or to draw: a whole one, or a `Line`.
#[derive(Debug, Clone, Copy)]
pub struct Piece<'a> {
    pub text: &'a str,
    /// Whether the whole text has kana.
    pub kana: bool,
    /// How deep each byte of a line lies in the runs from the left and from the
    /// right of the whole text (UAX 9). A whole text has none here, and nor has
    /// a line of one without a character that runs from the right.
    pub levels: Option<&'a [Level]>,
}

impl Piece<'_> {
    /// This part of it, and three dots if `dots`. They stand where the text
    /// would go on.
    fn line(self, part: Range<usize>, dots: bool) -> Line {
        let mut line = Line { text: self.text[part.clone()].to_string(), kana: self.kana, levels: self.levels.map(|levels| levels[part.clone()].to_vec()) };
        if dots {
            line.text.push('…');
            if let (Some(levels), Some(whole)) = (&mut line.levels, self.levels) {
                let next = whole.get(part.end).or(whole.last()).copied().unwrap_or(Level::ltr());
                levels.resize(line.text.len(), next);
            }
        }
        line
    }
}

impl<'a> From<&'a str> for Piece<'a> {
    fn from(text: &'a str) -> Self {
        Self { text, kana: text.contains(is_kana), levels: None }
    }
}

impl<'a> From<&'a String> for Piece<'a> {
    fn from(text: &'a String) -> Self {
        text.as_str().into()
    }
}

impl<'a> From<&'a Line> for Piece<'a> {
    fn from(line: &'a Line) -> Self {
        Self { text: &line.text, kana: line.kana, levels: line.levels.as_deref() }
    }
}

/// Which font a glyph is from: Archivo for `None`.
pub type Source = (Option<Family>, Face);

/// The file of `source`.
fn file(source: Source) -> &'static [u8] {
    match source {
        (Some(family), face) => family.bytes(face),
        (None, Face::Regular) => include_bytes!("../../assets/Archivo-Regular.ttf"),
        (None, Face::SemiBold) => include_bytes!("../../assets/Archivo-SemiBold.ttf"),
        (None, Face::Wordmark) => include_bytes!("../../assets/ArchivoSemiCondensed-ExtraBold.ttf"),
    }
}

/// The number that the glyph for `character` has in the font of `source`, by
/// the table of characters in its file. That takes well under a microsecond,
/// and reading the font up to 25 milliseconds.
fn listed(source: Source, character: char) -> Option<u16> {
    // Ends such a table and is no character.
    if character == '\u{ffff}' {
        return None;
    }
    let table = RawFace::parse(file(source), 0).ok()?.table(Tag::from_bytes(b"cmap"))?;
    // `Font` takes the last one that has the character, too.
    cmap::Table::parse(table)?.subtables.into_iter().filter_map(|subtable| subtable.glyph_index(character.into())).last().map(|glyph| glyph.0)
}

/// One `T` for each font that ships inside the program: a row for Archivo and
/// for each family, with a place for each face.
type PerFont<T> = [[T; 3]; Family::ALL.len() + 1];

/// The place of `source` in its `PerFont`.
fn place<T>(all: &PerFont<T>, (family, face): Source) -> &T {
    &all[family.map_or(0, |family| family as usize + 1)][face as usize]
}

/// The fonts that are read. Reading one takes milliseconds and up to 17
/// megabytes, so all `Fonts` that need it at the same time share it, and it is
/// freed with the last of them. On Windows the panel opens inside the recorder,
/// where nothing of it may stay after it closed.
struct Shelf {
    fonts: PerFont<Mutex<Weak<Font>>>,
    #[cfg(test)]
    gate: gate::Gate,
}

static SHELF: Shelf = Shelf::new();

/// The tests make hundreds of panels, so for them the fonts on `SHELF` stay.
/// Those on a shelf of their own are freed as they are for the user.
#[cfg(test)]
static KEPT: Mutex<Vec<Arc<Font>>> = Mutex::new(Vec::new());

impl Shelf {
    const fn new() -> Self {
        Self {
            fonts: [const { [const { Mutex::new(Weak::new()) }; 3] }; Family::ALL.len() + 1],
            #[cfg(test)]
            gate: gate::Gate::new(),
        }
    }

    /// The font of `source`, read if nobody has it now. Who asks while it is
    /// being read waits for it.
    fn font(&self, source: Source) -> Arc<Font> {
        let mut shared = place(&self.fonts, source).lock().unwrap();
        if let Some(font) = shared.upgrade() {
            return font;
        }
        #[cfg(test)]
        let _reading = self.gate.pass();
        let font = Arc::new(Font::from_bytes(file(source), FontSettings::default()).expect("the built-in font is valid"));
        *shared = Arc::downgrade(&font);
        #[cfg(test)]
        if std::ptr::eq(self, &SHELF) {
            KEPT.lock().unwrap().push(font.clone());
        }
        font
    }

    /// The font of `source` if somebody has it, without waiting for it.
    fn at_hand(&self, source: Source) -> Option<Arc<Font>> {
        place(&self.fonts, source).try_lock().ok()?.upgrade()
    }
}

/// The fonts that a `Fonts` has needed so far.
struct Held {
    shelf: &'static Shelf,
    fonts: PerFont<OnceCell<Arc<Font>>>,
    /// Those that are being read, each on a thread of its own. A thread that
    /// nobody waits for any more frees its font when it is done.
    coming: PerFont<Cell<Option<JoinHandle<Arc<Font>>>>>,
    /// The height of their capital letters as a share of the font size.
    capitals: PerFont<OnceCell<f32>>,
    /// What joins the letters of the Arabic font, for each face.
    joiners: [OnceCell<Joiner>; 3],
}

/// The Arabic font as the crate reads it that joins letters.
struct Joiner {
    font: harfrust::Font,
    /// The rules of the font for Arabic, for text from the left and from the
    /// right. Letters only ever run from the left where a mark forces them to.
    plans: [ShapePlan; 2],
}

impl Held {
    fn font(&self, source: Source) -> &Font {
        place(&self.fonts, source).get_or_init(|| match place(&self.coming, source).take() {
            Some(reading) => reading.join().expect("the built-in font is valid"),
            None => self.shelf.font(source),
        })
    }

    /// Begins to read the font of `source` and does not wait for it.
    fn begin(&self, source: Source) {
        let (font, coming) = (place(&self.fonts, source), place(&self.coming, source));
        if font.get().is_some() {
            return;
        }
        if let Some(shared) = self.shelf.at_hand(source) {
            let _ = font.set(shared);
            return;
        }
        let shelf = self.shelf;
        // Without a thread the font is read when it is needed.
        let begin = || std::thread::Builder::new().name("font".to_string()).spawn(move || shelf.font(source)).ok();
        coming.set(coming.take().or_else(begin));
    }

    /// The number of the glyph for `character` in the font of `source`, if it
    /// has one. No font is read for the answer.
    fn index(&self, source: Source, character: char) -> Option<u16> {
        match place(&self.fonts, source).get() {
            Some(font) => Some(font.lookup_glyph_index(character)).filter(|index| *index != 0),
            None => listed(source, character),
        }
    }

    /// Of Archivo, or of the Cyrillic font. The others have no such letters.
    fn capital(&self, source: Source) -> f32 {
        let letter = if source.0 == Some(Family::Cyrillic) { 'Н' } else { 'H' };
        *place(&self.capitals, source).get_or_init(|| self.font(source).metrics(letter, 1000.0).height as f32 / 1000.0)
    }

    fn joiner(&self, face: Face) -> &Joiner {
        self.joiners[face as usize].get_or_init(|| {
            let font = harfrust::Font::new(Family::Arabic.bytes(face), 0).expect("the built-in font is valid");
            let plans = [harfrust::Direction::LeftToRight, harfrust::Direction::RightToLeft].map(|direction| ShapePlan::new(&font, direction, Some(harfrust::Script::ARABIC), None, &[]));
            Joiner { font, plans }
        })
    }

    /// How large the glyphs of `source` are drawn, as a share of the size asked
    /// for. The capital letters of the Cyrillic font are taller than those of
    /// Archivo, which stand beside them.
    fn scale(&self, source: Source) -> f32 {
        match source {
            (Some(Family::Cyrillic), face) => self.capital((None, face)) / self.capital(source),
            _ => 1.0,
        }
    }
}

/// Glyphs that stay beside each other in a row: one, or a stretch of joined
/// letters. Their places count from where the stretch starts.
struct Unit {
    level: Level,
    glyphs: Vec<Glyph>,
    advance: f32,
}

/// A glyph with its place in a row, counted from where the row starts on its
/// baseline, to the right and down, in units of the size asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glyph {
    pub source: Source,
    /// Its number in that font.
    pub index: u16,
    pub x: f32,
    pub y: f32,
    /// The byte of the text at which the character that it stands for begins,
    /// or the first of them: a letter and the marks on it count as one.
    pub at: usize,
}

/// A text as the glyphs that show it, in the order in which they are seen.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub glyphs: Vec<Glyph>,
    pub width: f32,
}

pub struct Fonts {
    held: Held,
    /// The fonts for what Archivo lacks, in the order in which they are asked.
    others: Vec<Family>,
    /// The same for a text with kana. It is Japanese whatever the panel speaks,
    /// so the Japanese font comes before the Chinese one.
    others_with_kana: Vec<Family>,
    /// Whether the language runs from the right.
    rtl: bool,
    /// Rendered glyphs by font, number and the size asked for.
    pictures: HashMap<(Source, u16, u32), (Metrics, Vec<u8>)>,
}

impl Fonts {
    /// Archivo alone. The recorder has these.
    pub fn new() -> Self {
        Self::on(&SHELF)
    }

    /// Archivo, then the font that `lang` is written in, then the others: a
    /// name of a game can be in any script. Archivo and the font of the
    /// language are read from here on, every file on a thread of its own. Only
    /// who needs the width of a text waits for them.
    pub fn for_lang(lang: Lang) -> Self {
        Self::new().speaking(lang)
    }

    /// As `for_lang`, to take the place of these. What both need is not read
    /// again as long as these are there.
    pub fn followed_by(&self, lang: Lang) -> Self {
        Self::on(self.held.shelf).speaking(lang)
    }

    /// Archivo from a shelf that no other test has, and that keeps no font.
    #[cfg(test)]
    pub(super) fn on_a_shelf_of_their_own() -> Self {
        Self::on(Box::leak(Box::new(Shelf::new())))
    }

    /// Where the readings for these pass.
    #[cfg(test)]
    pub(super) fn gate(&self) -> &'static gate::Gate {
        &self.held.shelf.gate
    }

    /// Where each font is that these have needed. A font that was freed and
    /// read again is at another place: its shelf holds the old one until then.
    #[cfg(test)]
    pub(super) fn places(&self) -> Vec<(Source, *const Font)> {
        let families = std::iter::once(None).chain(Family::ALL.map(Some));
        let sources = families.flat_map(|family| [Face::Regular, Face::SemiBold, Face::Wordmark].map(|face| (family, face)));
        let font = |source: Source| {
            // One that is being read counts, and is waited for.
            if let Some(reading) = place(&self.held.coming, source).take() {
                let _ = place(&self.held.fonts, source).set(reading.join().unwrap());
            }
            place(&self.held.fonts, source).get()
        };
        sources.filter_map(|source| font(source).map(|font| (source, Arc::as_ptr(font)))).collect()
    }

    fn on(shelf: &'static Shelf) -> Self {
        let held = Held { shelf, fonts: Default::default(), coming: Default::default(), capitals: Default::default(), joiners: Default::default() };
        Self { held, others: Vec::new(), others_with_kana: Vec::new(), rtl: false, pictures: HashMap::new() }
    }

    fn speaking(mut self, lang: Lang) -> Self {
        let own = Family::of(lang);
        self.rtl = lang.rtl();
        self.others = own.into_iter().chain(Family::ALL.into_iter().filter(|family| Some(*family) != own)).collect();
        // Japanese goes to where Chinese is, unless it is before that anyway.
        let mut with_kana: Vec<Family> = self.others.iter().copied().filter(|family| *family != Family::Japanese).collect();
        let first = self.others.iter().position(|family| matches!(family, Family::Chinese | Family::Japanese)).unwrap_or_default();
        with_kana.insert(first, Family::Japanese);
        self.others_with_kana = with_kana;
        // The language's own first: they take longest.
        for source in [(own, Face::Regular), (own, Face::SemiBold), (None, Face::Regular), (None, Face::SemiBold), (None, Face::Wordmark)] {
            self.held.begin(source);
        }
        self
    }

    /// Begins to read every font that `texts` need in `face`, all at the same
    /// time. Their widths would read them one after another.
    pub fn begin(&self, face: Face, texts: &[&str]) {
        for text in texts {
            text.chars().filter(|character| !steers(*character)).filter_map(|character| self.find(face, character, self.others_for((*text).into()))).for_each(|(source, _)| self.held.begin(source));
        }
    }

    /// The fonts for what Archivo lacks of `text`, in the order in which they
    /// are asked.
    fn others_for(&self, text: Piece) -> &[Family] {
        if text.kana { &self.others_with_kana } else { &self.others }
    }

    /// The families beside Archivo that these have needed so far.
    #[cfg(test)]
    fn read(&self) -> Vec<Family> {
        let places = self.places();
        Family::ALL.into_iter().filter(|family| places.iter().any(|(source, _)| source.0 == Some(*family))).collect()
    }

    /// The glyph for `character`: the one of Archivo, or else of the first of
    /// `others` that has one. No font is read for the answer.
    fn find(&self, face: Face, character: char, others: &[Family]) -> Option<(Source, u16)> {
        let others = others.iter().filter(|_| face != Face::Wordmark);
        std::iter::once(None).chain(others.copied().map(Some)).find_map(|family| self.held.index((family, face), character).map(|index| ((family, face), index)))
    }

    /// The glyph that is drawn for `character` at `size`, and how far it moves
    /// the pen. A character that neither Archivo nor one of `others` has is
    /// Archivo's box.
    fn set(&self, face: Face, size: f32, character: char, others: &[Family]) -> (Source, u16, f32) {
        let (source, index) = self.find(face, character, others).unwrap_or(((None, face), 0));
        let wider = if matches!(character, ' ' | '\u{a0}') { WIDER_SPACE * size } else { 0.0 };
        (source, index, self.held.font(source).metrics_indexed(index, size * self.held.scale(source)).advance_width + wider)
    }

    /// The glyphs for `piece` with the first at `start`, and where they end.
    fn glyphs(&self, face: Face, size: f32, piece: Piece, start: f32) -> (Vec<Glyph>, f32) {
        let own = if piece.levels.is_none() { self.levels(piece.text) } else { None };
        if let Some(levels) = piece.levels.or(own.as_deref()) {
            return self.ordered(face, size, piece, levels, start);
        }
        let mut pen = start;
        let others = self.others_for(piece);
        let place = |(at, character)| {
            let (source, index, advance) = self.set(face, size, character, others);
            let x = pen;
            pen += advance;
            Glyph { source, index, x, y: 0.0, at }
        };
        let mut glyphs = Vec::with_capacity(piece.text.len());
        if may_run_both_ways(piece.text) {
            glyphs.extend(piece.text.char_indices().filter(|(_, character)| !steers(*character)).map(place));
        } else {
            glyphs.extend(piece.text.char_indices().map(place));
        }
        (glyphs, pen)
    }

    /// How deep each byte of the whole `text` lies in its runs from the left
    /// and from the right, by UAX 9. None for a text that has nothing from the
    /// right, which is set as it is written. Archivo alone sets every text so.
    fn levels(&self, text: &str) -> Option<Vec<Level>> {
        if self.others.is_empty() || !may_run_both_ways(text) || !text.contains(runs_from_the_right) {
            return None;
        }
        let base = match unicode_bidi::get_base_direction_full(text) {
            Direction::Ltr => Level::ltr(),
            Direction::Rtl => Level::rtl(),
            // It has no letter that says so.
            Direction::Mixed if self.rtl => Level::rtl(),
            Direction::Mixed => Level::ltr(),
        };
        Some(BidiInfo::new(text, Some(base)).levels)
    }

    /// `glyphs` for a text that has `levels`.
    fn ordered(&self, face: Face, size: f32, piece: Piece, levels: &[Level], start: f32) -> (Vec<Glyph>, f32) {
        let others = self.others_for(piece);
        let is_joined = |character: char| joins(character) && matches!(self.find(face, character, others), Some(((Some(Family::Arabic), _), _)));
        let mut units: Vec<Unit> = Vec::new();
        let mut rest = piece.text.char_indices().filter(|(_, character)| !steers(*character)).peekable();
        while let Some((at, character)) = rest.next() {
            let level = levels[at];
            if is_joined(character) {
                let mut end = at + character.len_utf8();
                // A mark for the order between two letters parts them.
                while let Some((next, character)) = rest.next_if(|(next, character)| *next == end && levels[*next] == level && is_joined(*character)) {
                    end = next + character.len_utf8();
                }
                units.push(self.joined(face, size, piece.text, at..end, level));
            } else {
                let drawn = if level.is_rtl() { turned(character) } else { character };
                let (source, index, advance) = self.set(face, size, drawn, others);
                units.push(Unit { level, glyphs: vec![Glyph { source, index, x: 0.0, y: 0.0, at }], advance });
            }
        }
        let mut pen = start;
        let mut glyphs = Vec::with_capacity(piece.text.len());
        for unit in BidiInfo::reorder_visual(&units.iter().map(|unit| unit.level).collect::<Vec<_>>()) {
            let unit = &units[unit];
            glyphs.extend(unit.glyphs.iter().map(|glyph| Glyph { x: pen + glyph.x, ..*glyph }));
            pen += unit.advance;
        }
        // Added up as it is written, so that the same text is as wide in every
        // order.
        (glyphs, units.iter().fold(start, |sum, unit| sum + unit.advance))
    }

    /// The letters of Arabic in this `part` of `text`, joined.
    fn joined(&self, face: Face, size: f32, text: &str, part: Range<usize>, level: Level) -> Unit {
        let source = (Some(Family::Arabic), face);
        let Joiner { font, plans } = self.held.joiner(face);
        let plan = &plans[usize::from(level.is_rtl())];
        let mut buffer = Buffer::new();
        buffer.push_str(&text[part.clone()]);
        buffer.set_direction(plan.direction());
        buffer.set_script(plan.script());
        harfrust::shape(&ShaperFont::new(font), &mut buffer, ShapeOptions::new().plan(Some(plan))).expect("the plan is for this text");
        // It counts in the units of the font, and up from the baseline.
        let unit = size * self.held.scale(source) / self.held.font(source).units_per_em();
        let mut pen = 0;
        let place = |(info, position): (&harfrust::GlyphInfo, &harfrust::GlyphPosition)| {
            let (x, y) = ((pen + position.x_offset) as f32 * unit, -position.y_offset as f32 * unit);
            pen += position.x_advance;
            // The cluster is the first byte of what the glyph stands for.
            Glyph { source, index: info.glyph_id as u16, x, y, at: part.start + info.cluster as usize }
        };
        let glyphs = buffer.glyph_infos().iter().zip(buffer.glyph_positions()).map(place).collect();
        Unit { level, glyphs, advance: pen as f32 * unit }
    }

    /// `text` set at `size`.
    pub fn row<'a>(&self, face: Face, size: f32, text: impl Into<Piece<'a>>) -> Row {
        let (glyphs, width) = self.glyphs(face, size, text.into(), 0.0);
        Row { glyphs, width }
    }

    /// Whether every character of `text` is in one of these fonts, in both of
    /// the weights that texts are set in.
    pub fn shows(&self, text: &str) -> bool {
        text.chars().filter(|character| !steers(*character)).all(|character| [Face::Regular, Face::SemiBold].into_iter().all(|face| self.find(face, character, self.others_for(text.into())).is_some()))
    }

    /// Width of `text` set at `size`.
    pub fn width<'a>(&self, face: Face, size: f32, text: impl Into<Piece<'a>>) -> f32 {
        self.row(face, size, text).width
    }

    /// Whether `face` of Archivo has a sign for all of `text`.
    pub fn has(&self, face: Face, text: &str) -> bool {
        text.chars().all(|character| self.held.font((None, face)).has_glyph(character))
    }

    /// Height of a capital letter at `size`.
    pub fn cap_height(&self, face: Face, size: f32) -> f32 {
        self.held.capital((None, face)) * size
    }

    /// `text` with a no-break space in Archivo's sign for it, U+00A0, where
    /// Archivo has none for the one that is there. Spaces come from Archivo in
    /// every language.
    pub(super) fn with_held_spaces(&self, face: Face, text: &str) -> String {
        let drawn = |character: char| if holds_words(character) && !self.has(face, character.encode_utf8(&mut [0; 4])) { '\u{a0}' } else { character };
        text.chars().map(drawn).collect()
    }

    /// `word` in the parts that a line may end between. Archivo alone has no
    /// wide characters, and leaves every word whole, but for a path if
    /// `in_paths`: a line may then end after each `/` and `\`.
    fn parts<'a>(&self, word: &'a str, in_paths: bool) -> Vec<&'a str> {
        let (mut parts, mut start) = (Vec::new(), 0);
        let wide = !self.others.is_empty();
        if wide || in_paths {
            for ((_, before), (at, after)) in word.char_indices().zip(word.char_indices().skip(1)) {
                if wide && may_part(before, after) || in_paths && matches!(before, '/' | '\\') {
                    parts.push(&word[start..at]);
                    start = at;
                }
            }
        }
        parts.push(&word[start..]);
        parts
    }

    /// Breaks `text` into at most `lines` lines no wider than `width`: at
    /// spaces, and between the characters of Chinese and Japanese. A no-break
    /// space is part of the word around it. What does not fit is cut, and the
    /// last line then ends in three dots. A no-break space that Archivo has no
    /// sign for becomes the one it has, U+00A0, so that a name of a window
    /// never shows a box for it.
    pub fn wrap(&self, face: Face, size: f32, text: &str, width: f32, lines: usize) -> Vec<Line> {
        self.broken(face, size, text, width, lines, false).0
    }

    /// The same, but a text that does not fit into its lines is broken inside a
    /// path, too, which has no spaces of its own.
    pub fn wrap_with_paths(&self, face: Face, size: f32, text: &str, width: f32, lines: usize) -> Vec<Line> {
        match self.broken(face, size, text, width, lines, false) {
            (whole, false) => whole,
            _ => self.broken(face, size, text, width, lines, true).0,
        }
    }

    /// The lines of `wrap`, and whether any of them was cut.
    fn broken(&self, face: Face, size: f32, text: &str, width: f32, lines: usize, in_paths: bool) -> (Vec<Line>, bool) {
        // With one space between its words, every line is a part of the text.
        let text = self.with_held_spaces(face, text).split(may_end_a_line).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ");
        // The fonts and the order are chosen once, for the whole text.
        let levels = self.levels(&text);
        let whole = Piece { levels: levels.as_deref(), ..text.as_str().into() };
        let others = self.others_for(whole);
        let advance = |character: char| if steers(character) { 0.0 } else { self.set(face, size, character, others).2 };
        // Letters that join are only as wide as the line that they are in.
        let measured = |line: Range<usize>, dots: bool| self.width(face, size, &whole.line(line, dots));
        // Where each line is in the text, and whether three dots follow it.
        let mut out: Vec<(Range<usize>, bool)> = Vec::new();
        // Width of the last line, added to as the line grows. A text with levels
        // is measured by the line and does not need it.
        let mut last = 0.0;
        let mut at = 0;
        // Each part ends where the next one begins, or at the space before it.
        let words = text.split(' ').filter(|word| !word.is_empty());
        let parts = words.flat_map(|word| self.parts(word, in_paths).into_iter().enumerate()).map(|(index, part)| {
            let start = if index == 0 && at > 0 { at + 1 } else { at };
            at = start + part.len();
            start..at
        });
        for part in parts {
            let added = |start: f32, range: Range<usize>| text[range].chars().fold(start, |sum, character| sum + advance(character));
            let longer = match (&levels, out.last()) {
                (Some(_), Some((line, _))) => measured(line.start..part.end, false),
                (None, Some((line, _))) => added(last, line.end..part.end),
                // It begins the first line, however wide it is.
                (_, None) => 0.0,
            };
            let full = out.len() >= lines;
            match out.last_mut() {
                Some((line, _)) if longer <= width => {
                    line.end = part.end;
                    last = longer;
                }
                Some((line, dots)) if full => {
                    // Out of lines: `part` and the rest are dropped. A space
                    // before it stays.
                    line.end = part.start;
                    *dots = true;
                    break;
                }
                _ => {
                    if levels.is_none() {
                        last = added(0.0, part.clone());
                    }
                    out.push((part, false));
                }
            }
        }
        let three = advance('…');
        for (line, dots) in &mut out {
            // A single part longer than the line, or a line the dots pushed over.
            if measured(line.clone(), *dots) > width {
                let kept = text[line.clone()].trim_end_matches('…').trim_end();
                // The longest beginning that fits with the dots after it.
                let end = if levels.is_some() {
                    let ends: Vec<usize> = kept.char_indices().map(|(at, _)| at).chain([kept.len()]).collect();
                    let (mut fits, mut over) = (0, ends.len());
                    while over - fits > 1 {
                        let middle = (fits + over) / 2;
                        if measured(line.start..line.start + ends[middle], true) <= width { fits = middle } else { over = middle }
                    }
                    ends[fits]
                } else {
                    let (mut end, mut sum) = (0, 0.0);
                    for (at, character) in kept.char_indices() {
                        sum += advance(character);
                        if sum + three <= width {
                            end = at + character.len_utf8();
                        }
                    }
                    end
                };
                line.end = line.start + kept[..end].trim_end().len();
                *dots = true;
            }
        }
        let cut = out.iter().any(|(_, dots)| *dots);
        (out.into_iter().map(|(line, dots)| whole.line(line, dots)).collect(), cut)
    }

    fn picture(&mut self, source: Source, index: u16, pixels: f32) -> &(Metrics, Vec<u8>) {
        let held = &self.held;
        self.pictures.entry((source, index, pixels.to_bits())).or_insert_with(|| held.font(source).rasterize_indexed(index, pixels * held.scale(source)))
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
    pub fn text<'t>(&mut self, fonts: &mut Fonts, face: Face, size: f32, x: f32, baseline: f32, color: Color, text: impl Into<Piece<'t>>) {
        let pixels = size * self.scale;
        let start = x * self.scale + self.origin.0;
        let base = (baseline * self.scale + self.origin.1).round() as i64;
        // A row from 0 that is moved to `start` afterwards rounds otherwise, and
        // now and then a letter would be a pixel off.
        for glyph in fonts.glyphs(face, pixels, text.into(), start).0 {
            let (metrics, cover) = fonts.picture(glyph.source, glyph.index, pixels);
            let left = glyph.x.round() as i64 + metrics.xmin as i64;
            let top = base + glyph.y.round() as i64 - metrics.ymin as i64 - metrics.height as i64;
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
        }
    }
}

/// Holds back the readings of fonts in tests.
#[cfg(test)]
mod gate {
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    /// Where a test holds back the readings of its own shelf, and counts them.
    pub struct Gate {
        state: Mutex<Passing>,
        changed: Condvar,
    }

    struct Passing {
        /// The readings that are going on, and the most that ever were at once.
        now: usize,
        most: usize,
        /// How many have to be there at once before any of them goes on.
        wanted: usize,
        /// They did not come. All go on then, so that the test ends.
        gave_up: bool,
    }

    impl Gate {
        pub const fn new() -> Self {
            Self { state: Mutex::new(Passing { now: 0, most: 0, wanted: 0, gave_up: false }), changed: Condvar::new() }
        }

        /// Holds every reading back until `wanted` of them are there at once.
        /// Counts from new.
        pub fn hold_until(&self, wanted: usize) {
            let mut state = self.state.lock().unwrap();
            (state.most, state.wanted, state.gave_up) = (state.now, wanted, false);
        }

        /// Holds every reading back until `open`.
        pub fn close(&self) {
            self.hold_until(usize::MAX);
        }

        pub fn open(&self) {
            self.state.lock().unwrap().wanted = 0;
            self.changed.notify_all();
        }

        /// Whether somebody waited for a font that was held back.
        pub fn gave_up(&self) -> bool {
            self.state.lock().unwrap().gave_up
        }

        /// Whether no reading goes on.
        pub fn is_idle(&self) -> bool {
            self.state.lock().unwrap().now == 0
        }

        /// The most readings that went on at once.
        pub fn most(&self) -> usize {
            self.state.lock().unwrap().most
        }

        /// A reading, which goes on until what this gives is dropped.
        pub fn pass(&self) -> impl Drop + '_ {
            struct Reading<'a>(&'a Gate);
            impl Drop for Reading<'_> {
                fn drop(&mut self) {
                    self.0.state.lock().unwrap().now -= 1;
                    self.0.changed.notify_all();
                }
            }
            let mut state = self.state.lock().unwrap();
            state.now += 1;
            state.most = state.most.max(state.now);
            self.changed.notify_all();
            let (mut state, late) = self.changed.wait_timeout_while(state, Duration::from_secs(5), |state| state.most < state.wanted).unwrap();
            if late.timed_out() {
                (state.wanted, state.gave_up) = (0, true);
                self.changed.notify_all();
            }
            drop(state);
            Reading(self)
        }
    }
}

/// So that tests can name the lines that they expect by their texts.
#[cfg(test)]
impl<T: AsRef<str>> PartialEq<T> for Line {
    fn eq(&self, text: &T) -> bool {
        self.text == text.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::{Lang, Text, Texts};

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
    fn a_glyph_of_every_built_in_font_is_drawn_with_ink() {
        for (lang, sample) in [(Lang::Ru, "Я"), (Lang::ZhHans, "录"), (Lang::Ja, "あ"), (Lang::Ko, "한"), (Lang::Ar, "ب")] {
            let mut fonts = Fonts::for_lang(lang);
            for face in [Face::Regular, Face::SemiBold] {
                for size in [13.0, 14.0, 15.0] {
                    let row = fonts.row(face, size, sample);
                    assert_eq!(row.glyphs[0].source, (Family::of(lang), face), "{sample}");
                    let mut pixels = vec![0u32; 24 * 24];
                    Canvas::new(&mut pixels, 24, 24).text(&mut fonts, face, size, 2.0, 18.0, WHITE, sample);
                    let inked = pixels.iter().filter(|pixel| **pixel >> 24 > 0x80).count();
                    assert!(inked > 10, "{sample} {face:?} at {size}: {inked} pixels");
                }
            }
        }
    }

    #[test]
    fn a_text_in_archivo_gives_the_row_of_today() {
        let (plain, chinese) = (Fonts::new(), Fonts::for_lang(Lang::ZhHans));
        let font = Font::from_bytes(include_bytes!("../../assets/Archivo-SemiBold.ttf") as &[u8], FontSettings::default()).unwrap();
        let today: f32 = "Save clip".chars().map(|character| font.metrics(character, 14.0).advance_width + if character == ' ' { WIDER_SPACE * 14.0 } else { 0.0 }).sum();
        assert_eq!(plain.row(Face::SemiBold, 14.0, "Save clip").width, today);
        assert_eq!(chinese.row(Face::SemiBold, 14.0, "Save clip").width, today);
    }

    #[test]
    fn other_letters_come_from_the_font_of_the_language_first() {
        let sources = |fonts: &Fonts, text: &str| fonts.row(Face::Regular, 14.0, text).glyphs.iter().map(|glyph| glyph.source.0).collect::<Vec<_>>();
        assert_eq!(sources(&Fonts::for_lang(Lang::ZhHans), "保存 clip")[..2], [Some(Family::Chinese); 2]);
        assert_eq!(sources(&Fonts::for_lang(Lang::Ja), "直"), [Some(Family::Japanese)]);
        assert_eq!(sources(&Fonts::for_lang(Lang::En), "直"), [Some(Family::Chinese)]);
        assert_eq!(sources(&Fonts::new(), "直"), [None]);
    }

    #[test]
    fn a_character_that_no_font_has_is_a_box_and_no_crash() {
        for text in ["🎮 Game", "เกม", "𠀀"] {
            let row = Fonts::for_lang(Lang::En).row(Face::Regular, 14.0, text);
            assert!(row.width.is_finite() && row.width > 0.0, "{text}");
            assert!(!Fonts::for_lang(Lang::En).shows(text));
        }
    }

    #[test]
    fn the_plain_fonts_read_nothing_but_archivo() {
        let mut fonts = Fonts::new();
        let text = "保存 Сохранить 저장 حفظ";
        fonts.row(Face::Regular, 14.0, text);
        fonts.width(Face::SemiBold, 14.0, text);
        fonts.wrap(Face::Regular, 14.0, text, 40.0, 2);
        assert!(!fonts.shows(text) && !fonts.has(Face::Regular, text));
        Canvas::new(&mut [0; 40 * 20], 40, 20).text(&mut fonts, Face::SemiBold, 14.0, 0.0, 15.0, WHITE, text);
        assert_eq!(fonts.read(), []);
    }

    #[test]
    fn a_font_is_read_when_a_row_needs_it() {
        assert_eq!(Fonts::for_lang(Lang::Ja).read(), [Family::Japanese], "at once");
        let fonts = Fonts::for_lang(Lang::En);
        assert_eq!(fonts.read(), []);
        // No font has a sign for these, and none is read to find that out.
        fonts.row(Face::Regular, 14.0, "Save clip 🎮 ⚔ เกม │ ─ ► ♫ ☠ ⌘ ⏸");
        assert_eq!(fonts.read(), []);
        // The wordmark stays in Archivo.
        assert_eq!(fonts.row(Face::Wordmark, 14.0, "Я한").glyphs.iter().map(|glyph| (glyph.source, glyph.index)).collect::<Vec<_>>(), [((None, Face::Wordmark), 0); 2]);
        assert_eq!(fonts.read(), []);
        // The Chinese and the Japanese font are before the Korean one, and have
        // neither of these.
        fonts.row(Face::Regular, 14.0, "▶ ♥");
        assert_eq!(fonts.read(), [Family::Korean]);
        fonts.row(Face::Regular, 14.0, "한국어");
        assert_eq!(fonts.read(), [Family::Korean]);
        fonts.row(Face::Regular, 14.0, "Русский");
        assert_eq!(fonts.read(), [Family::Cyrillic, Family::Korean]);
    }

    /// Every font that ships inside the program.
    fn every_source() -> impl Iterator<Item = Source> {
        let others = Family::ALL.into_iter().flat_map(|family| [Face::Regular, Face::SemiBold].map(|face| (Some(family), face)));
        [Face::Regular, Face::SemiBold, Face::Wordmark].map(|face| (None, face)).into_iter().chain(others)
    }

    #[test]
    fn a_font_is_asked_for_every_character_that_it_has() {
        for source in every_source() {
            // By the same number, too.
            let passed: Vec<char> = SHELF.font(source).chars().iter().filter(|(character, index)| listed(source, **character) != Some(index.get())).map(|(character, _)| *character).collect();
            assert!(passed.is_empty(), "{source:?}: {passed:?}");
        }
    }

    #[test]
    fn no_font_is_asked_for_a_sign_that_it_lacks() {
        // All of Unicode for every file, which takes a while for one after
        // another.
        std::thread::scope(|scope| {
            for source in every_source() {
                scope.spawn(move || {
                    let font = SHELF.font(source);
                    let lacked: Vec<char> = ('\0'..=char::MAX).filter(|character| listed(source, *character).is_some() && !font.has_glyph(*character)).collect();
                    assert!(lacked.is_empty(), "{source:?}: {lacked:?}");
                });
            }
        });
    }

    #[test]
    fn russian_takes_its_letters_from_noto_and_the_rest_from_archivo() {
        let fonts = Fonts::for_lang(Lang::Ru);
        for face in [Face::Regular, Face::SemiBold] {
            // Archivo has the sign № itself.
            let text = "Клип: 30\u{a0}с №1";
            let row = fonts.row(face, 14.0, text);
            assert!(fonts.shows(text));
            assert_eq!(row.glyphs.len(), text.chars().count());
            for (glyph, (at, character)) in row.glyphs.iter().zip(text.char_indices()) {
                let noto = matches!(character, '\u{400}'..='\u{45f}');
                assert_eq!((glyph.at, glyph.source), (at, (noto.then_some(Family::Cyrillic), face)), "{character:?}");
            }
            // Each starts where the ones before it end.
            for pair in row.glyphs.windows(2) {
                assert_eq!(pair[1].x, fonts.width(face, 14.0, &text[..pair[1].at]));
            }
            assert_eq!(row.width, fonts.width(face, 14.0, text));
        }
    }

    #[test]
    fn russian_capitals_are_as_tall_as_archivos() {
        let fonts = Fonts::for_lang(Lang::Ru);
        for face in [Face::Regular, Face::SemiBold] {
            let (archivo, noto) = ((None, face), (Some(Family::Cyrillic), face));
            assert!((0.9..1.0).contains(&fonts.held.scale(noto)), "{}", fonts.held.scale(noto));
            let height = |source: Source, character: char| fonts.held.font(source).metrics(character, 100.0 * fonts.held.scale(source)).bounds.height;
            let (own, other) = (height(archivo, 'H'), height(noto, 'Н'));
            assert!((own - other).abs() < 0.1, "{face:?}: {own} and {other}");
        }
        for family in [Family::Chinese, Family::Japanese, Family::Korean, Family::Arabic] {
            assert_eq!(fonts.held.scale((Some(family), Face::Regular)), 1.0);
        }
    }

    #[test]
    fn a_font_is_shared_while_it_is_used_and_then_freed() {
        // A shelf of its own: no other test has its fonts, and it keeps none.
        static OWN: Shelf = Shelf::new();
        let alive = || OWN.fonts.iter().flatten().filter(|shared| shared.lock().unwrap().strong_count() > 0).count();
        // Letters for every font: 込 is not in the Chinese one.
        let use_all = |fonts: &Fonts| {
            fonts.width(Face::Wordmark, 14.0, "Renver");
            [Face::Regular, Face::SemiBold].map(|face| fonts.width(face, 14.0, "Clip Я 录 込 한 ب"))
        };
        assert_eq!(alive(), 0);
        let one = Fonts::on(&OWN).speaking(Lang::Ja);
        assert_eq!(one.places().len(), 5);
        assert_eq!(alive(), 5, "both weights of its own, and Archivo");
        let widths = use_all(&one);
        assert_eq!(alive(), 13, "every file");
        let two = Fonts::on(&OWN).speaking(Lang::Ja);
        assert_eq!(use_all(&two), widths);
        assert_eq!(one.places(), two.places(), "one reading for both");
        drop(one);
        assert_eq!(alive(), 13, "the other still has them");
        drop(two);
        assert_eq!(alive(), 0);
        assert_eq!(use_all(&Fonts::on(&OWN).speaking(Lang::Ja)), widths, "read again");
        assert_eq!(alive(), 0);
    }

    #[test]
    fn the_fonts_of_a_language_are_read_beside_the_rest() {
        static OWN: Shelf = Shelf::new();
        OWN.gate.close();
        let fonts = Fonts::on(&OWN).speaking(Lang::ZhHans);
        assert!(!OWN.gate.gave_up(), "they are there before their files are read");
        let text = "保存 clip";
        let first = std::thread::spawn(move || fonts.width(Face::Regular, 14.0, text));
        assert!(every_source().all(|source| OWN.at_hand(source).is_none()), "no font is there yet, so the first width has to wait");
        OWN.gate.open();
        // The same number as from the files themselves.
        let read = |bytes: &'static [u8]| Font::from_bytes(bytes, FontSettings::default()).unwrap();
        let (archivo, chinese) = (read(include_bytes!("../../assets/Archivo-Regular.ttf")), read(Family::Chinese.bytes(Face::Regular)));
        let of = |character: char| if archivo.has_glyph(character) { &archivo } else { &chinese };
        let expected = text.chars().fold(0.0, |sum: f32, character| sum + (of(character).metrics(character, 14.0).advance_width + if character == ' ' { WIDER_SPACE * 14.0 } else { 0.0 }));
        assert_eq!(first.join().unwrap(), expected);
        assert!(!OWN.gate.gave_up());
    }

    #[test]
    fn the_fonts_of_the_first_frame_are_read_at_once() {
        // Archivo, and both weights of what the language needs beside it.
        for (lang, files) in [(Lang::En, 3), (Lang::ZhHans, 5)] {
            let fonts = Fonts::on_a_shelf_of_their_own();
            fonts.gate().hold_until(files);
            let fonts = fonts.followed_by(lang);
            assert_eq!(fonts.places().len(), files, "{lang:?}");
            assert_eq!((fonts.gate().most(), fonts.gate().gave_up()), (files, false), "{lang:?}");
        }
    }

    #[test]
    fn a_font_whose_user_goes_while_it_is_read_is_freed() {
        static OWN: Shelf = Shelf::new();
        OWN.gate.close();
        let fonts = Fonts::on(&OWN).speaking(Lang::Ja);
        drop(fonts);
        assert!(!OWN.gate.gave_up(), "closing the panel does not wait for them");
        OWN.gate.open();
        let start = std::time::Instant::now();
        let alive = || OWN.fonts.iter().flatten().any(|shared| shared.lock().unwrap().strong_count() > 0);
        while !OWN.gate.is_idle() || alive() {
            assert!(start.elapsed().as_secs() < 5, "something keeps a font");
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_text_with_kana_is_set_in_the_japanese_font() {
        let families = |fonts: &Fonts, text: &str| fonts.row(Face::Regular, 14.0, text).glyphs.iter().filter_map(|glyph| glyph.source.0).collect::<Vec<_>>();
        for (lang, read) in [(Lang::En, vec![Family::Japanese]), (Lang::ZhHans, vec![Family::Chinese, Family::Japanese])] {
            let fonts = Fonts::for_lang(lang);
            assert_eq!(families(&fonts, "ペルソナ5 伝説"), [Family::Japanese; 6], "{lang:?}");
            // The Chinese one is there for the language alone.
            assert_eq!(fonts.read(), read, "{lang:?}");
            assert_eq!(families(&fonts, "传说"), [Family::Chinese; 2], "{lang:?}: no kana");
        }
        // 传 is not in the Japanese font.
        assert_eq!(families(&Fonts::for_lang(Lang::Ja), "传说人"), [Family::Chinese, Family::Chinese, Family::Japanese]);
        assert_eq!(families(&Fonts::for_lang(Lang::Ko), "한 の 人"), [Family::Korean, Family::Japanese, Family::Japanese]);
    }

    #[test]
    fn a_line_of_a_text_with_kana_is_set_as_the_whole_of_it() {
        // One name is cut before its kana, the other has them on its first line
        // only. The Chinese font has 裁 and 世 too.
        let cases = [("逆転裁判123 成歩堂セレクション", 136.0, 1, vec!["逆転裁判123 成歩堂…"]), ("ファイナル 世界最終決戦", 80.0, 2, vec!["ファイナル", "世界最終決戦"])];
        for (lang, read) in [(Lang::En, vec![Family::Japanese]), (Lang::ZhHans, vec![Family::Chinese, Family::Japanese])] {
            for (name, width, most, expected) in &cases {
                let mut fonts = Fonts::for_lang(lang);
                let lines = fonts.wrap(Face::Regular, 13.0, name, *width, *most);
                assert_eq!(lines, *expected);
                for line in &lines {
                    assert!(fonts.width(Face::Regular, 13.0, line) <= *width);
                    Canvas::new(&mut [0; 140 * 20], 140, 20).text(&mut fonts, Face::Regular, 13.0, 0.0, 15.0, WHITE, line);
                }
                let drawn: std::collections::HashSet<Family> = fonts.pictures.keys().filter_map(|(source, ..)| source.0).collect();
                assert_eq!(drawn, [Family::Japanese].into(), "{lang:?}: {name}");
                // The Chinese one is there for the language alone.
                assert_eq!(fonts.read(), read, "{lang:?}: {name}");
            }
        }
    }

    #[test]
    fn no_font_is_read_for_a_letter_that_it_lacks() {
        // Letters of Traditional Chinese that neither the Chinese nor the
        // Japanese font has, and a syllable that the Korean one lacks.
        let fonts = Fonts::for_lang(Lang::En);
        for text in ["妳嗎", "똠"] {
            assert!(fonts.row(Face::Regular, 14.0, text).width > 0.0);
            assert!(!fonts.shows(text));
            assert_eq!(fonts.read(), [], "{text}");
        }
        // Only the Japanese one has the first, and only the Chinese one the
        // second.
        fonts.row(Face::Regular, 14.0, "込");
        assert_eq!(fonts.read(), [Family::Japanese]);
        fonts.row(Face::Regular, 14.0, "说");
        assert_eq!(fonts.read(), [Family::Chinese, Family::Japanese]);
    }

    #[test]
    fn letters_stay_on_the_pixels_they_were_on() {
        let archivo = Font::from_bytes(include_bytes!("../../assets/Archivo-SemiBold.ttf") as &[u8], FontSettings::default()).unwrap();
        // In each a letter starts so close to the middle of a pixel that the
        // order in which its place is added up decides which one it goes to.
        for (text, size, scale, x) in [("Record key", 14.0, 1.25, 176.0), ("Record key", 15.0, 1.5, 176.0), ("Short clip", 13.0, 4.0 / 3.0, 412.3)] {
            let mut before = vec![0u32; 700 * 40];
            let mut pen: f32 = x * scale;
            for character in text.chars() {
                let (metrics, cover) = archivo.rasterize(character, size * scale);
                for (at, alpha) in cover.iter().enumerate() {
                    let left = (pen.round() as i32 + metrics.xmin) as usize + at % metrics.width;
                    let top = (30 - metrics.ymin) as usize - metrics.height + at / metrics.width;
                    blend(&mut before[top * 700 + left], WHITE, u32::from(*alpha));
                }
                pen += metrics.advance_width + if character == ' ' { WIDER_SPACE * size * scale } else { 0.0 };
            }
            let mut now = vec![0u32; 700 * 40];
            let mut canvas = Canvas::new(&mut now, 700, 40);
            canvas.place(scale, (0.0, 0.0));
            canvas.text(&mut Fonts::new(), Face::SemiBold, size, x, 30.0 / scale, WHITE, text);
            assert!(now == before, "{text:?} at {size} times {scale}");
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
        assert_eq!(format!("{} {}", lines[0].text, lines[1].text), text);
        assert!(lines.iter().all(|line| fonts.width(Face::Regular, 13.0, line) <= 300.0));
        let cut = fonts.wrap(Face::Regular, 13.0, text, 300.0, 1);
        assert_eq!(cut.len(), 1);
        assert!(cut[0].text.ends_with('…') && fonts.width(Face::Regular, 13.0, &cut[0]) <= 300.0, "{cut:?}");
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
            assert!(lines[1].text.starts_with("avec\u{a0}:"), "{space:?}: {lines:?}");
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
                assert!(fonts.has(face, &wide[0].text));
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
        assert!(cut[0].text.ends_with('…') && held.starts_with(cut[0].text.trim_end_matches('…')), "{cut:?}");
        assert!(width(&cut[0].text) <= width("Clip\u{a0}de\u{a0}30") + 1.0, "{cut:?}");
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

    #[test]
    fn chinese_breaks_between_characters_but_not_before_a_full_stop() {
        let fonts = Fonts::for_lang(Lang::ZhHans);
        let width = fonts.width(Face::Regular, 13.0, "下一个剪辑从") + 0.5;
        assert_eq!(fonts.wrap(Face::Regular, 13.0, "下一个剪辑从这里开始。", width, 3), ["下一个剪辑从", "这里开始。"]);
        // Ten characters fit, but the full stop may not start a line, so the tenth goes down with it.
        let width = fonts.width(Face::Regular, 13.0, "下一个剪辑从这里开始") + 0.5;
        assert_eq!(fonts.wrap(Face::Regular, 13.0, "下一个剪辑从这里开始。好", width, 3), ["下一个剪辑从这里开", "始。好"]);
    }

    #[test]
    fn a_latin_word_inside_chinese_stays_whole() {
        let fonts = Fonts::for_lang(Lang::ZhHans);
        // One character short of the key name: it goes to a line of its own, whole.
        let width = fonts.width(Face::Regular, 13.0, "按 CTRL+F1") + 0.5;
        assert_eq!(fonts.wrap(Face::Regular, 13.0, "按 CTRL+F10 保存", width, 3), ["按", "CTRL+F10", "保存"]);
        // The same without spaces around it.
        let width = fonts.width(Face::Regular, 13.0, "按CTRL+F1") + 0.5;
        assert_eq!(fonts.wrap(Face::Regular, 13.0, "按CTRL+F10保存", width, 3), ["按", "CTRL+F10", "保存"]);
    }

    /// The lines of `text` in the fonts of `lang`, as wide as `held` is.
    fn wrapped(lang: Lang, text: &str, held: &str, lines: usize) -> Vec<Line> {
        let fonts = Fonts::for_lang(lang);
        fonts.wrap(Face::Regular, 13.0, text, fonts.width(Face::Regular, 13.0, held) + 0.5, lines)
    }

    #[test]
    fn only_a_text_that_does_not_fit_is_broken_inside_a_path() {
        for lang in [Lang::En, Lang::Ko] {
            let fonts = Fonts::for_lang(lang);
            let both = |text: &str, held: &str| {
                let width = fonts.width(Face::Regular, 13.0, held) + 0.5;
                [fonts.wrap(Face::Regular, 13.0, text, width, 2), fonts.wrap_with_paths(Face::Regular, 13.0, text, width, 2)]
            };
            for (path, first, second) in [("Saved /clips/games/a.mp4 now", "Saved /clips/", "games/a.mp4 now"), ("Saved C:\\clips\\games\\a.mp4 now", "Saved C:\\clips\\", "games\\a.mp4 now")] {
                let [plain, inside] = both(path, second);
                assert!(plain[1].text.ends_with('…'), "{plain:?}");
                assert_eq!(inside, [first, second]);
                // With room for the whole path a space is enough.
                let [plain, inside] = both(path, &path[6..]);
                assert_eq!((inside, plain[0].text.as_str()), (plain.clone(), "Saved"));
            }
        }
    }

    #[test]
    fn no_line_ends_with_an_opening_bracket() {
        for open in "（「『【〈《“‘".chars() {
            let lines = wrapped(Lang::ZhHans, &format!("保存到{open}录像"), &format!("保存到{open}"), 3);
            assert_eq!(lines, ["保存到".to_string(), format!("{open}录像")]);
        }
        assert_eq!(wrapped(Lang::ZhHans, "保存「『录像", "保存「『", 3), ["保存", "「『录像"], "two of them");
    }

    #[test]
    fn no_line_of_chinese_starts_with_a_closing_sign() {
        for close in "。，、．！？：；）」』】〉》”’…ー".chars() {
            let lines = wrapped(Lang::ZhHans, &format!("保存录像{close}好"), "保存录像", 3);
            assert_eq!(lines, ["保存录".to_string(), format!("像{close}好")]);
        }
        assert_eq!(wrapped(Lang::ZhHans, "保存录像。」好", "保存录像。", 3), ["保存录", "像。」好"], "two of them");
    }

    #[test]
    fn japanese_breaks_between_characters_but_not_before_a_long_vowel() {
        assert_eq!(wrapped(Lang::Ja, "クリップを保存しました。", "クリップを保", 3), ["クリップを保", "存しました。"]);
        assert_eq!(wrapped(Lang::Ja, "ゲームのデータ", "ゲームのデ", 3), ["ゲームの", "データ"]);
    }

    #[test]
    fn a_no_break_space_holds_wide_characters_too() {
        for space in ['\u{a0}', '\u{202f}', '\u{2007}'] {
            assert_eq!(wrapped(Lang::ZhHans, &format!("剪辑最后30{space}秒"), "剪辑最后30\u{a0}", 3), ["剪辑最后", "30\u{a0}秒"], "{space:?}");
            assert_eq!(wrapped(Lang::ZhHans, &format!("剪辑保{space}存"), "剪辑保\u{a0}", 3), ["剪辑", "保\u{a0}存"], "{space:?}");
        }
    }

    #[test]
    fn a_plain_space_between_wide_characters_ends_a_line_and_is_dropped() {
        assert_eq!(wrapped(Lang::ZhHans, "保存剪 辑好", "保存剪", 3), ["保存剪", "辑好"]);
        assert_eq!(wrapped(Lang::ZhHans, "保存剪 辑好", "保存剪 辑", 3), ["保存剪 辑", "好"], "and stays inside one");
    }

    #[test]
    fn korean_breaks_at_spaces_only() {
        assert_eq!(wrapped(Lang::Ko, "클립을 저장합니다", "클립을 저장", 3), ["클립을", "저장합니다"]);
    }

    #[test]
    fn chinese_that_is_too_long_is_cut_with_dots_after_its_last_character() {
        assert_eq!(wrapped(Lang::ZhHans, "下一个剪辑从这里开始。", "下一个剪辑", 2), ["下一个剪辑", "从这里开…"]);
        // The dots have room after a full line of characters.
        assert_eq!(wrapped(Lang::ZhHans, "下一个剪辑从这里开始。", "下一个剪辑…", 1), ["下一个剪辑…"]);
        // What is left out comes after a space, so the dots do as well.
        assert_eq!(wrapped(Lang::ZhHans, "保存 CTRL+F10", "保存 …", 1), ["保存 …"]);
        // A name in the English panel.
        assert_eq!(wrapped(Lang::En, "Playing 下一个剪辑", "Playing 下一…", 1), ["Playing 下一…"]);
    }

    #[test]
    fn archivo_alone_breaks_at_spaces_only() {
        let fonts = Fonts::new();
        let width = fonts.width(Face::Regular, 13.0, "按CTRL+F10") + 0.5;
        assert_eq!(fonts.wrap(Face::Regular, 13.0, "保存 按CTRL+F10", width, 3), ["保存", "按CTRL+F10"]);
        let width = fonts.width(Face::Regular, 13.0, "下一个剪辑…") + 0.5;
        assert_eq!(fonts.wrap(Face::Regular, 13.0, "下一个剪辑从这里开始。", width, 3), ["下一个剪辑…"]);
    }

    /// The bytes of the text that the glyphs stand for, from the left, each once.
    fn order(fonts: &Fonts, text: &str) -> Vec<usize> {
        order_of(&fonts.row(Face::Regular, 14.0, text))
    }

    fn order_of(row: &Row) -> Vec<usize> {
        let mut order: Vec<usize> = row.glyphs.iter().map(|glyph| glyph.at).collect();
        order.dedup();
        order
    }

    #[test]
    fn a_key_name_inside_arabic_keeps_its_own_order() {
        let arabic = Fonts::for_lang(Lang::Ar);
        // The word is 6 bytes, the space is byte 6, and the key is 7 to 13.
        let text = "حفظ ALT+F10";
        assert_eq!(order(&arabic, text), [7, 8, 9, 10, 11, 12, 13, 6, 4, 2, 0]);
    }

    #[test]
    fn an_arabic_name_in_the_english_panel_stays_where_it_is_in_the_line() {
        let english = Fonts::for_lang(Lang::En);
        assert_eq!(order(&english, "A لعب B"), [0, 1, 6, 4, 2, 8, 9]);
    }

    #[test]
    fn a_number_with_its_unit_reads_from_the_right() {
        assert_eq!(order(&Fonts::for_lang(Lang::Ar), "30 ث"), [3, 2, 0, 1]);
    }

    #[test]
    fn a_text_without_a_direction_has_that_of_the_language() {
        // A digit of Arabic does not say which way the text goes.
        assert_eq!(order(&Fonts::for_lang(Lang::Ar), "٣!"), [2, 0]);
        assert_eq!(order(&Fonts::for_lang(Lang::En), "٣!"), [0, 2]);
    }

    #[test]
    fn a_path_inside_arabic_stays_whole() {
        let texts = Texts::made_up(Lang::Ar, "decimal = \".\"\n[text]\nclose = \"حفظ في {path} الآن\"\n");
        let path = "/home/a/b.mp4";
        let text = texts.fill(Text::Close, &[("path", path)]);
        assert_eq!(text, format!("\u{200f}حفظ في \u{2068}{path}\u{2069} الآن"));
        let first = text.find('/').unwrap();
        let order = order(&Fonts::for_lang(Lang::Ar), &text);
        let place = order.iter().position(|at| *at == first).unwrap();
        assert_eq!(order[place..place + path.len()], (first..first + path.len()).collect::<Vec<_>>());
    }

    #[test]
    fn an_arabic_sentence_that_begins_with_a_latin_word_runs_from_the_right() {
        let arabic = Fonts::for_lang(Lang::Ar);
        let entry = |written: &str| Texts::made_up(Lang::Ar, &format!("decimal = \".\"\n[text]\nclose = \"{written}\"\n")).fill(Text::Close, &[("combo", "ALT+F10")]);
        for (written, word, last) in [("Renver يحفظ المقطع.", "Renver", "."), ("GPU: أسرع", "GPU", "ع"), ("{combo} يحفظ", "ALT+F10", "ظ")] {
            let text = entry(written);
            let order = order(&arabic, &text);
            let first = text.find(word).unwrap();
            assert_eq!(order[0], text.rfind(last).unwrap(), "{written}: it ends on the left");
            assert_eq!(order[order.len() - word.len()..], (first..first + word.len()).collect::<Vec<_>>(), "{written}: and begins on the right");
            assert_eq!(arabic.width(Face::Regular, 14.0, &text), arabic.width(Face::Regular, 14.0, text.trim_start_matches('\u{200f}')));
        }
        for name in ["H.264", "Game!"] {
            assert_eq!(order(&arabic, &entry(name)), (0..name.len()).collect::<Vec<_>>());
        }
    }

    #[test]
    fn a_latin_name_alone_keeps_its_order_in_the_arabic_set() {
        assert_eq!(order(&Fonts::for_lang(Lang::Ar), "Game!"), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn arabic_letters_join() {
        let arabic = Fonts::for_lang(Lang::Ar);
        for face in [Face::Regular, Face::SemiBold] {
            let apart: f32 = ["ب", "ي", "ت"].into_iter().map(|letter| arabic.width(face, 14.0, letter)).sum();
            assert!(arabic.width(face, 14.0, "بيت") < apart * 0.9);
        }
        // The mark over a letter stands for the byte at which the letter begins.
        assert_eq!(order(&arabic, "سَلَام"), [10, 8, 4, 0]);
        // Everything is as large as the size asks for.
        let (small, large) = (arabic.row(Face::Regular, 14.0, "سَلَام"), arabic.row(Face::Regular, 28.0, "سَلَام"));
        assert!((large.width - 2.0 * small.width).abs() < 0.01);
        for (small, large) in small.glyphs.iter().zip(&large.glyphs) {
            assert!((large.x - 2.0 * small.x).abs() < 0.01 && (large.y - 2.0 * small.y).abs() < 0.01);
        }
        assert!(small.glyphs.iter().any(|glyph| glyph.y < 0.0), "a mark is above its letter");
    }

    #[test]
    fn a_bracket_that_runs_from_the_right_is_turned() {
        let arabic = Fonts::for_lang(Lang::Ar);
        let sign = |bracket: &str| Fonts::new().row(Face::Regular, 14.0, bracket).glyphs[0].index;
        let row = arabic.row(Face::Regular, 14.0, "(نص)");
        // The closing one stands on the left and looks like an opening one.
        assert_eq!((row.glyphs[0].at, row.glyphs[0].index), (5, sign("(")));
        for (open, close) in [("(", ")"), ("[", "]"), ("{", "}"), ("<", ">"), ("«", "»")] {
            let row = arabic.row(Face::Regular, 14.0, &format!("{open}نص{close}"));
            assert_eq!((row.glyphs[0].index, row.glyphs.last().unwrap().index), (sign(open), sign(close)));
            let row = arabic.row(Face::Regular, 14.0, &format!("نص A{open}B{close}C"));
            let latin: Vec<u16> = row.glyphs[..5].iter().map(|glyph| glyph.index).collect();
            assert_eq!((latin[1], latin[3]), (sign(open), sign(close)), "not inside a name from the left");
        }
    }

    /// The marks that steer the order, as UAX 9 has them.
    const STEERING: [char; 12] = ['\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}', '\u{200e}', '\u{200f}', '\u{61c}', '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}'];

    #[test]
    fn marks_for_the_order_are_never_drawn() {
        for mark in STEERING {
            for text in ["Save clip", "保存", "حفظ ALT+F10"] {
                for fonts in [Fonts::new(), Fonts::for_lang(Lang::En), Fonts::for_lang(Lang::Ar)] {
                    let with = format!("{mark}{text}{mark}");
                    let (bare, row) = (fonts.row(Face::Regular, 14.0, text), fonts.row(Face::Regular, 14.0, &with));
                    // U+202D forces the letters of Arabic to run from the left.
                    // They join otherwise then, which changes how wide they are.
                    if mark != '\u{202d}' || !text.contains(runs_from_the_right) {
                        assert_eq!(row.width, bare.width, "{mark:?} {text}");
                    }
                    assert_eq!(row.glyphs.len(), bare.glyphs.len(), "{mark:?} {text}");
                    assert_eq!(fonts.shows(&with), fonts.shows(text), "{mark:?} {text}");
                    let line = &fonts.wrap(Face::Regular, 14.0, &with, row.width + 0.01, 1)[0];
                    assert_eq!(line.text, with);
                }
            }
        }
        // Nothing else in the text, U+061C among them, which is of Arabic.
        let alone: String = STEERING.iter().collect();
        for fonts in [Fonts::new(), Fonts::for_lang(Lang::En)] {
            fonts.begin(Face::Regular, &[&alone, "a\u{200f}b\u{202e}"]);
            for text in STEERING.map(String::from).iter().chain([&alone]) {
                assert_eq!(fonts.row(Face::Regular, 14.0, text), Row { glyphs: vec![], width: 0.0 }, "{text:?}");
                assert_eq!(fonts.wrap(Face::Regular, 14.0, text, 0.0, 1), [text], "{text:?}");
            }
            assert_eq!(fonts.read(), []);
        }
    }

    #[test]
    fn a_mark_for_the_order_parts_no_sign_from_its_word() {
        // The full stop may not start a line, and the mark before it does not
        // change that.
        for mark in STEERING {
            assert_eq!(wrapped(Lang::En, &format!("{mark}保存录像{mark}。好"), "保存录像", 3), [format!("{mark}保存录"), format!("像{mark}。好")], "{mark:?}");
        }
    }

    #[test]
    fn a_hebrew_title_does_not_crash() {
        let mut fonts = Fonts::for_lang(Lang::En);
        let text = "שלום (Game)\n\u{202b}א\u{202c}";
        // No font has these letters, so they are boxes, from the right.
        assert_eq!(order(&fonts, "שלום"), [6, 4, 2, 0]);
        assert!(!fonts.shows(text) && fonts.width(Face::Regular, 14.0, text) > 0.0);
        assert!(!fonts.wrap(Face::Regular, 14.0, text, 40.0, 2).is_empty());
        Canvas::new(&mut [0; 100 * 20], 100, 20).text(&mut fonts, Face::Regular, 14.0, 0.0, 15.0, WHITE, text);
        assert_eq!(fonts.read(), []);
    }

    #[test]
    fn an_arabic_line_is_cut_with_dots_at_a_letter() {
        let fonts = Fonts::for_lang(Lang::Ar);
        for text in ["لعبة طويلة الاسم جدا", "لعبةطويلةالاسمجدا", "لعبة C:/games/long/name.exe"] {
            let half = fonts.width(Face::Regular, 13.0, text) / 2.0;
            let lines = fonts.wrap(Face::Regular, 13.0, text, half, 1);
            assert_eq!(lines.len(), 1);
            let line = &lines[0];
            assert!(line.text.ends_with('…') && text.starts_with(line.text.trim_end_matches('…')) && line.text.chars().count() > 4, "{line:?}");
            assert!(fonts.width(Face::Regular, 13.0, line) <= half, "{line:?}");
            assert!(fonts.shows(&line.text));
        }
        // The whole word fits once the space before the dots is gone.
        let width = fonts.width(Face::Regular, 13.0, "حفظ…") + 0.01;
        assert_eq!(fonts.wrap(Face::Regular, 13.0, "حفظ المقطع", width, 1), ["حفظ…"]);
    }

    #[test]
    fn an_arabic_text_breaks_at_spaces_by_its_joined_widths() {
        let fonts = Fonts::for_lang(Lang::Ar);
        let text = "اضغط على المفتاح لحفظ آخر مقطع من اللعبة";
        let width = fonts.width(Face::Regular, 13.0, "اضغط على المفتاح لحفظ") + 0.01;
        let lines = fonts.wrap(Face::Regular, 13.0, text, width, 3);
        assert_eq!(lines, ["اضغط على المفتاح لحفظ", "آخر مقطع من اللعبة"]);
        // A hair less, and the last word goes down.
        assert_eq!(fonts.wrap(Face::Regular, 13.0, text, width - 0.02, 3)[0], "اضغط على المفتاح");
    }

    #[test]
    fn a_line_of_an_arabic_text_is_ordered_as_a_part_of_the_whole() {
        let fonts = Fonts::for_lang(Lang::Ar);
        let set = |line: &Line| order_of(&fonts.row(Face::Regular, 13.0, line));
        let wrap = |text: &str, held: &str| fonts.wrap(Face::Regular, 13.0, text, fonts.width(Face::Regular, 13.0, held) + 0.01, 2);
        // The second line begins with a Latin word and still runs from the
        // right, and so does one without an Arabic letter.
        let lines = wrap("احفظ المقطع ALT حفظ", "احفظ المقطع");
        assert_eq!(lines, ["احفظ المقطع", "ALT حفظ"]);
        assert_eq!(set(&lines[1]), [8, 6, 4, 3, 0, 1, 2]);
        let lines = wrap("احفظ المقطع ALT!", "احفظ المقطع");
        assert_eq!(set(&lines[1]), [3, 0, 1, 2]);
        // A name between its two marks keeps its order on both lines.
        let lines = wrap("احفظ المقطع \u{2068}Game 3 (DX)\u{2069} الآن", "احفظ المقطع Game");
        assert_eq!(lines, ["احفظ المقطع \u{2068}Game", "3 (DX)\u{2069} الآن"]);
        assert_eq!(set(&lines[1])[4..], [9, 0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn dots_stand_where_the_text_goes_on() {
        let dots = |lang: Lang, text: &str, held: &str| {
            let fonts = Fonts::for_lang(lang);
            let line = fonts.wrap(Face::Regular, 13.0, text, fonts.width(Face::Regular, 13.0, held) + 0.01, 1).remove(0);
            let place = order_of(&fonts.row(Face::Regular, 13.0, &line)).iter().position(|at| *at == line.text.len() - '…'.len_utf8()).unwrap();
            (line.text.clone(), place)
        };
        assert_eq!(dots(Lang::Ar, "حفظ المقطع", "حفظ …"), ("حفظ …".to_string(), 0));
        // After a Latin word that goes on, and after an Arabic one.
        assert_eq!(dots(Lang::Ar, "حفظ Minecraft", "حفظ Mine…"), ("حفظ …".to_string(), 0));
        assert_eq!(dots(Lang::Ar, "Minecraft لعبة", "Mine…"), ("Mine…".to_string(), 4));
        assert_eq!(dots(Lang::En, "A لعبةلعبة", "A لع…"), ("A …".to_string(), 2));
    }

    #[test]
    fn only_a_text_from_the_right_needs_the_arabic_font() {
        let fonts = Fonts::for_lang(Lang::En);
        fonts.wrap(Face::Regular, 13.0, "Playing Game (2) \u{2068}x\u{2069}", 60.0, 2);
        assert_eq!(fonts.read(), []);
        assert!(fonts.held.joiners.iter().all(|joiner| joiner.get().is_none()));
        fonts.row(Face::Regular, 14.0, "Playing لعبة");
        assert_eq!(fonts.read(), [Family::Arabic]);
        // Archivo alone sets every text as it is written.
        assert_eq!(order(&Fonts::new(), "ab حفظ"), [0, 1, 2, 3, 5, 7]);
    }

    /// Says how long the panel waits for the fonts of its language, with
    /// `cargo test --release -- --ignored --nocapture`.
    #[test]
    #[ignore = "measures"]
    fn the_fonts_of_a_language_are_read_in_time() {
        // Nothing stays on this shelf from one language to the next, but for
        // Archivo, which English needs as well.
        static OWN: Shelf = Shelf::new();
        let _archivo = [Face::Regular, Face::SemiBold].map(|face| OWN.font((None, face)));
        for (lang, text) in [(Lang::Ru, "Сохранить"), (Lang::ZhHans, "保存剪辑"), (Lang::Ja, "クリップを保存"), (Lang::Ko, "클립 저장"), (Lang::Ar, "حفظ")] {
            let start = std::time::Instant::now();
            let fonts = Fonts::on(&OWN).speaking(lang);
            // The first frame has texts in both.
            for face in [Face::Regular, Face::SemiBold] {
                fonts.width(face, 14.0, text);
            }
            eprintln!("{:?}: {:.1} ms", Family::of(lang).unwrap(), start.elapsed().as_secs_f32() * 1000.0);
        }
    }

    /// Says how long a row takes, the first one and one of many, with
    /// `cargo test --release -- --ignored --nocapture`.
    #[test]
    #[ignore = "measures"]
    fn a_row_is_measured() {
        for (lang, text) in [(Lang::En, "Say your phrase to save a clip. It is on now."), (Lang::Ar, "اضغط على ALT+F10 لحفظ آخر 30 ثانية من اللعبة.")] {
            let fonts = Fonts::for_lang(lang);
            // The fonts are read before.
            fonts.places();
            let start = std::time::Instant::now();
            fonts.row(Face::Regular, 13.0, text);
            let first = start.elapsed();
            let round = || {
                let start = std::time::Instant::now();
                (0..1000).for_each(|_| drop(std::hint::black_box(fonts.row(Face::Regular, 13.0, std::hint::black_box(text)))));
                start.elapsed().as_nanos() / 1000
            };
            let mut rounds: Vec<_> = (0..200).map(|_| round()).collect();
            rounds.sort_unstable();
            eprintln!("{lang:?}: {} ns the first time, then {} ns ({} to {})", first.as_nanos(), rounds[100], rounds[10], rounds[190]);
        }
    }

    /// Says how long a font takes, with `cargo test -- --ignored`.
    #[test]
    #[ignore = "measures"]
    fn reading_a_font_is_measured() {
        for face in [Face::Regular, Face::SemiBold, Face::Wordmark] {
            static OWN: Shelf = Shelf::new();
            let start = std::time::Instant::now();
            OWN.font((None, face));
            eprintln!("{face:?}: {:?}", start.elapsed());
        }
    }
}
