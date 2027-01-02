//! The window in which the user picks what a copy of a video is to hold. A
//! file manager opens it. It only asks: whoever shows it makes the copy.

#[cfg(not(windows))]
use std::os::fd::RawFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use super::accent::Accent;
use super::canvas::{BLACK, Canvas, Color, Face, Fonts, GREY, LINE, Line, Rect, Stencil, WHITE};
use super::panel::{clock, track_label};
use super::surface::{App, Damage, Flow, Frame, Input, Key};
use crate::compress::copy::{Heard, Source, Wish};
use crate::compress::{Sound, good_secs};
use crate::lang::{self, Lang, Text, Texts};

/// Width of the window in its own units, as in the panel.
const WIDTH: f32 = 620.0;
const PAD: f32 = 32.0;
const CORNER: f32 = 28.0;
const MARGIN: f32 = 16.0;
/// Height of a control.
const CONTROL: f32 = 32.0;
/// Height of the small line below a row of controls.
const BELOW: f32 = 20.0;
/// How dark what is behind the window gets, from 0 to 1.
const DIM: f32 = 0.5;
/// Height of the horse beside the name.
const HORSE: f32 = 32.0;
/// How many languages stand below each other in the open list. In one column it
/// would be taller than the window.
const ROWS: usize = (Lang::ALL.len() + 1).div_ceil(2);
/// Widest name of a track.
const MAX_NAME: f32 = 170.0;
/// How often the window looks whether a track was found to be silent.
const LOOK: Duration = Duration::from_millis(40);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Control {
    Track(usize),
    Mixed(bool),
    Size(Option<u32>),
    Cancel,
    Save,
    /// The icon that opens and closes the list of languages.
    Languages,
    /// A row of the list: the language of the system, then those of `Lang::ALL`.
    Language(usize),
    Close,
}

/// How a control looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    /// One that is on, or the button for what the window is about.
    Filled,
    /// One that can be turned on by itself.
    Outlined,
    /// Any other button.
    Button,
    /// The other choices of a row.
    Bare,
}

#[derive(Debug, Clone, PartialEq)]
enum Item {
    Pill { rect: Rect, color: Color },
    Ring { rect: Rect, thickness: f32, color: Color },
    /// `rect` is as wide as the text, and `rect.y` is its baseline.
    Text { rect: Rect, face: Face, size: f32, color: Color, line: Line },
    Horse { rect: Rect },
    Translate { rect: Rect },
    /// The ground of the open list, which covers what is below it.
    List { rect: Rect },
}

impl Item {
    fn rect(&mut self) -> &mut Rect {
        match self {
            Self::Pill { rect, .. } | Self::Ring { rect, .. } | Self::Text { rect, .. } | Self::Horse { rect } | Self::Translate { rect } | Self::List { rect } => rect,
        }
    }
}

/// Everything that is shown, from the top left corner of the window.
#[derive(Debug, Clone, PartialEq, Default)]
struct Scene {
    height: f32,
    items: Vec<Item>,
    hits: Vec<(Control, Rect)>,
}

struct Track {
    name: String,
    on: bool,
    silent: bool,
}

pub struct Copier {
    source: Source,
    /// The language as the config names it.
    language: String,
    /// Whether that was picked here.
    picked: bool,
    /// The language of the system.
    system: Lang,
    /// The list of languages is open.
    listing: bool,
    texts: &'static Texts,
    accent: Accent,
    fonts: Fonts,
    tracks: Vec<Track>,
    mixed: bool,
    size: Option<u32>,
    /// Tells of the silent tracks, until all were listened to.
    silent: Option<Receiver<usize>>,
    /// When to look for one the next time.
    look_at: Instant,
    /// Ends the listening.
    done: Arc<AtomicBool>,
    scene: Scene,
    /// Size of the surface in logical pixels.
    surface: (f32, f32),
    hover: Option<Control>,
    focus: Option<Control>,
    wish: Option<Wish>,
}

impl Drop for Copier {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
    }
}

impl Copier {
    /// The window for `source`, in the language that the config names as
    /// `language` on a system that speaks `system`. All tracks of a clip are
    /// on at first, and only the first one of any other video, whose tracks may
    /// be the same speech in several languages.
    pub fn new(source: Source, language: &str, system: Lang) -> Self {
        let texts = Texts::of(lang::chosen(language, system));
        let fonts = Fonts::for_lang(texts.lang());
        let clip = source.is_clip();
        let names = names(&source, texts, &fonts);
        let tracks = names.into_iter().enumerate().map(|(index, name)| Track { name, on: clip || index == 0, silent: false }).collect();
        Self { source, language: language.to_string(), picked: false, system, listing: false, texts, accent: Accent::PINK, fonts, tracks, mixed: true, size: None, silent: None, look_at: Instant::now(), done: Arc::default(), scene: Scene::default(), surface: (0.0, 0.0), hover: None, focus: None, wish: None }
    }

    /// The same window with another accent than pink.
    pub fn with_accent(mut self, accent: Accent) -> Self {
        self.accent = accent;
        self
    }

    /// Finds the silent tracks on a thread, while the window is open already.
    pub fn listen(&mut self) {
        let (sender, silent) = mpsc::channel();
        let (source, done) = (self.source.clone(), self.done.clone());
        std::thread::spawn(move || {
            for track in 0..source.tracks.len() {
                if source.is_silent(track, &done) && sender.send(track).is_err() {
                    return;
                }
            }
        });
        self.silent = Some(silent);
    }

    /// What the user asked for, once the window has closed. Nothing when they
    /// closed it.
    pub fn answer(&mut self) -> Option<(Source, Wish)> {
        self.wish.take().map(|wish| (self.source.clone(), wish))
    }

    /// The language for the config, if the user picked one here.
    pub fn language(&self) -> Option<&str> {
        self.picked.then_some(self.language.as_str())
    }

    /// The row of the list for the language that is set, if it is a known one.
    fn row(&self) -> Option<usize> {
        if self.language == "system" {
            return Some(0);
        }
        Lang::ALL.iter().position(|lang| lang.code() == self.language).map(|at| at + 1)
    }

    fn pick_language(&mut self, row: usize) {
        let language = row.checked_sub(1).map_or("system", |at| Lang::ALL[at].code());
        if self.language == language {
            return;
        }
        (self.language, self.picked) = (language.to_string(), true);
        self.texts = Texts::of(lang::chosen(language, self.system));
        self.fonts = self.fonts.followed_by(self.texts.lang());
        let names = names(&self.source, self.texts, &self.fonts);
        self.tracks.iter_mut().zip(names).for_each(|(track, name)| track.name = name);
    }

    fn sound(&self) -> Sound {
        Sound { tracks: (0..self.tracks.len()).filter(|&track| self.tracks[track].on).collect(), mixed: self.mixed }
    }

    /// Whether there is a choice between one track and several.
    fn mixes(&self) -> bool {
        self.tracks.iter().filter(|track| track.on).count() > 1
    }

    fn sizes(&self) -> Vec<Option<u32>> {
        [None].into_iter().chain(self.source.sizes(&self.sound()).into_iter().map(Some)).collect()
    }

    /// The controls that there are, in the order in which Tab goes through them.
    fn controls(&self) -> Vec<Control> {
        let mut controls: Vec<Control> = (0..self.tracks.len()).map(Control::Track).collect();
        if self.mixes() {
            controls.extend([true, false].map(Control::Mixed));
        }
        controls.extend(self.sizes().into_iter().map(Control::Size));
        controls.extend([Control::Cancel, Control::Save, Control::Languages, Control::Close]);
        controls
    }

    fn press(&mut self, control: Control) -> Flow {
        match control {
            Control::Track(track) => {
                self.tracks[track].on ^= true;
                // More tracks need more room, so that a size can go.
                self.size = self.size.filter(|size| self.sizes().contains(&Some(*size)));
            }
            Control::Mixed(mixed) => {
                self.mixed = mixed;
                self.size = self.size.filter(|size| self.sizes().contains(&Some(*size)));
            }
            Control::Size(size) => self.size = size,
            Control::Languages => {
                self.listing = !self.listing;
                // The arrows move in the list, whoever opened it.
                self.focus = Some(Control::Languages);
            }
            Control::Language(row) => self.pick_language(row),
            Control::Cancel | Control::Close => return Flow::Close,
            Control::Save => {
                self.wish = Some(Wish { sound: self.sound(), size_mb: self.size });
                return Flow::Close;
            }
        }
        Flow::Redraw
    }

    fn move_focus(&mut self, by: i32) {
        let controls = self.controls();
        let count = controls.len() as i32;
        let next = match self.focus.and_then(|focus| controls.iter().position(|control| *control == focus)) {
            Some(at) => (at as i32 + by).rem_euclid(count),
            None if by > 0 => 0,
            None => count - 1,
        };
        self.focus = Some(controls[next as usize]);
    }

    fn compose(&self) -> Scene {
        let (fonts, texts) = (&self.fonts, self.texts);
        let right = WIDTH - PAD;
        let mut sketch = Sketch { copier: self, scene: Scene::default() };
        let labels = [Text::AudioTracks, Text::CopySaveAs, Text::CopySize].map(|text| texts.get(text));
        let column = PAD + labels.iter().map(|label| fonts.width(Face::SemiBold, 15.0, *label)).fold(0.0, f32::max) + 24.0;
        let small = |sketch: &mut Sketch, y: f32, color: Color, text: &str| {
            if let Some(line) = fonts.wrap(Face::Regular, 13.0, text, right - column, 1).into_iter().next() {
                sketch.text(Face::Regular, 13.0, column, y + BELOW / 2.0 + 2.0, color, line);
            }
        };

        let mut y = 26.0;
        // The horse stands to the left of the name in every language, so that a
        // window that is turned round begins with the name.
        let (name, horse) = (fonts.width(Face::Wordmark, 28.0, "Renver"), HORSE * Stencil::horse().aspect());
        let (name_x, horse_x) = if texts.lang().rtl() { (PAD, PAD + name + 12.0) } else { (PAD + horse + 12.0, PAD) };
        sketch.scene.items.push(Item::Horse { rect: Rect::new(horse_x, y, horse, HORSE) });
        sketch.text(Face::Wordmark, 28.0, name_x, y + HORSE / 2.0, WHITE, "Renver".to_string().into());
        let label = texts.get(Text::Close);
        let width = (fonts.width(Face::SemiBold, 14.0, label) + 28.0).max(72.0);
        let close = Rect::new(right - width, y, width, CONTROL);
        sketch.control(Control::Close, close, Look::Button, label.to_string().into());
        let icon = Rect::new(close.x - 10.0 - CONTROL, y, CONTROL, CONTROL);
        sketch.scene.items.push(Item::Ring { rect: icon, thickness: 1.0, color: if self.listing || self.hover == Some(Control::Languages) { WHITE } else { LINE } });
        sketch.scene.items.push(Item::Translate { rect: icon.grown(-7.0) });
        sketch.scene.hits.push((Control::Languages, icon));
        y += HORSE + 18.0;

        let megabytes = (self.source.bytes() as f64 / (1024.0 * 1024.0)).ceil().to_string();
        let about = [clock(self.source.secs().round() as u32), texts.fill(Text::Megabytes, &[("n", &megabytes)])].join("   ");
        let width = fonts.width(Face::Regular, 14.0, &about);
        sketch.text(Face::Regular, 14.0, right - width, y + 12.0, GREY, about.into());
        let name = self.source.path.file_name().unwrap_or_default().to_string_lossy();
        if let Some(line) = fonts.wrap(Face::SemiBold, 17.0, &name, right - width - 20.0 - PAD, 1).into_iter().next() {
            sketch.text(Face::SemiBold, 17.0, PAD, y + 12.0, WHITE, line);
        }
        y += 24.0 + 18.0;
        sketch.scene.items.push(Item::Pill { rect: Rect::new(PAD, y, right - PAD, 1.0), color: LINE });
        y += 1.0 + 20.0;

        sketch.label(y, labels[0]);
        if self.tracks.is_empty() {
            small(&mut sketch, y + (CONTROL - BELOW) / 2.0 - 2.0, GREY, texts.get(Text::CopyNoSound));
        }
        let mut x = column;
        for (index, track) in self.tracks.iter().enumerate() {
            let name = fonts.wrap(Face::SemiBold, 14.0, &track.name, MAX_NAME, 1).into_iter().next().unwrap_or_default();
            let silent = texts.get(Text::CopySilent);
            let mark = fonts.width(Face::Regular, 13.0, silent);
            // As wide as the mark below it, which may still come.
            let width = (fonts.width(Face::SemiBold, 14.0, &name) + 28.0).max(mark + 8.0);
            if x > column && x + width > right {
                (x, y) = (column, y + CONTROL + BELOW + 4.0);
            }
            let rect = Rect::new(x, y, width, CONTROL);
            sketch.control(Control::Track(index), rect, if track.on { Look::Filled } else { Look::Outlined }, name);
            if track.silent {
                sketch.text(Face::Regular, 13.0, x + (width - mark) / 2.0, y + CONTROL + BELOW / 2.0, GREY, silent.to_string().into());
            }
            x = rect.right() + 8.0;
        }
        y += CONTROL + BELOW + 10.0;

        // The row stays when there is nothing to choose, so that the controls
        // below do not move with each track.
        if self.tracks.len() > 1 {
            if self.mixes() {
                sketch.label(y, labels[1]);
                let choices = [(true, Text::CopyOneTrack), (false, Text::CopySeparate)];
                sketch.choices(column, y, choices.map(|(mixed, text)| (Control::Mixed(mixed), texts.get(text).to_string(), mixed == self.mixed)));
                small(&mut sketch, y + CONTROL, GREY, texts.get(if self.mixed { Text::CopyPlaysAll } else { Text::CopyFirstOnly }));
            } else if self.sound().tracks.is_empty() {
                small(&mut sketch, y + (CONTROL - BELOW) / 2.0 - 2.0, self.accent.pale, texts.get(Text::CopyNoSound));
            }
            y += CONTROL + BELOW + 10.0;
        }

        sketch.label(y, labels[2]);
        let text = |size: Option<u32>| size.map_or_else(|| texts.get(Text::CopyOriginalSize).to_string(), |size| texts.fill(Text::Megabytes, &[("n", &size.to_string())]));
        sketch.choices(column, y, self.sizes().into_iter().map(|size| (Control::Size(size), text(size), size == self.size)));
        if let Some((size, secs)) = self.size.and_then(|size| Some((size, good_secs(size)?))).filter(|(_, secs)| self.source.secs() > *secs as f64) {
            small(&mut sketch, y + CONTROL, self.accent.pale, &texts.fill(Text::SizeWarning, &[("secs", &secs.to_string()), ("size", &size.to_string())]));
        }
        y += CONTROL + BELOW + 14.0;

        let button = |text: Text| (texts.get(text), fonts.width(Face::SemiBold, 15.0, texts.get(text)) + 44.0);
        let ((save, save_width), (cancel, cancel_width)) = (button(Text::CopySave), button(Text::Cancel));
        let place = Rect::new(right - save_width, y, save_width, 40.0);
        sketch.control(Control::Save, place, Look::Filled, save.to_string().into());
        sketch.control(Control::Cancel, Rect::new(place.x - 10.0 - cancel_width, y, cancel_width, 40.0), Look::Button, cancel.to_string().into());
        y += 40.0 + 28.0;

        if self.listing {
            sketch.languages(icon);
        }
        let mut scene = sketch.scene;
        if let Some((_, rect)) = scene.hits.iter().find(|(control, _)| Some(*control) == self.focus && !self.listing) {
            scene.items.push(Item::Ring { rect: rect.grown(4.0), thickness: 2.0, color: self.accent.pale });
        }
        scene.height = y;
        if texts.lang().rtl() {
            for rect in scene.items.iter_mut().map(Item::rect).chain(scene.hits.iter_mut().map(|(_, rect)| rect)) {
                rect.x = WIDTH - rect.right();
            }
        }
        scene
    }

    /// Builds the picture again, and says whether it is another one.
    fn rebuild(&mut self) -> Flow {
        if self.surface == (0.0, 0.0) {
            return Flow::Idle;
        }
        let before = std::mem::take(&mut self.scene);
        self.scene = self.compose();
        if self.scene == before { Flow::Idle } else { Flow::Redraw }
    }

    /// How much the window is shrunk to fit the surface, and its top left
    /// corner in logical pixels.
    fn placement(&self) -> (f32, (f32, f32)) {
        let (width, height) = self.surface;
        let fit = ((width - 2.0 * MARGIN) / WIDTH).min((height - 2.0 * MARGIN) / self.scene.height).clamp(0.25, 1.0);
        (fit, (((width - WIDTH * fit) / 2.0).round(), ((height - self.scene.height * fit) / 2.0).round()))
    }

    /// A point of the surface in units of the window.
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        let (fit, origin) = self.placement();
        ((x - origin.0) / fit, (y - origin.1) / fit)
    }

    fn hit(&self, (x, y): (f32, f32)) -> Option<Control> {
        self.scene.hits.iter().find(|(_, rect)| rect.contains(x, y)).map(|(control, _)| *control)
    }
}

/// The names of the tracks, in the words of the window where they have one.
fn names(source: &Source, texts: &Texts, fonts: &Fonts) -> Vec<String> {
    let name = |(index, heard): (usize, &Heard)| match heard.track {
        Some(track) => track_label(texts, track).to_string(),
        None if !heard.name.is_empty() && fonts.shows(&heard.name) => heard.name.clone(),
        None => texts.fill(Text::CopyTrack, &[("n", &(index + 1).to_string())]),
    };
    source.tracks.iter().enumerate().map(name).collect()
}

/// Collects a scene while it is laid out from the left.
struct Sketch<'a> {
    copier: &'a Copier,
    scene: Scene,
}

impl Sketch<'_> {
    /// A line of text from `x` on, centred on the height `middle`.
    fn text(&mut self, face: Face, size: f32, x: f32, middle: f32, color: Color, line: Line) {
        let fonts = &self.copier.fonts;
        let rect = Rect::new(x, middle + fonts.cap_height(face, size) / 2.0, fonts.width(face, size, &line), 0.0);
        self.scene.items.push(Item::Text { rect, face, size, color, line });
    }

    fn label(&mut self, y: f32, text: &str) {
        self.text(Face::SemiBold, 15.0, PAD, y + CONTROL / 2.0, WHITE, text.to_string().into());
    }

    fn control(&mut self, control: Control, rect: Rect, look: Look, line: Line) {
        let hovered = self.copier.hover == Some(control);
        let ink = match look {
            Look::Filled => {
                self.scene.items.push(Item::Pill { rect, color: if hovered { self.copier.accent.pale } else { self.copier.accent.main } });
                BLACK
            }
            _ if hovered => WHITE,
            Look::Outlined => GREY,
            _ => WHITE,
        };
        if look != Look::Filled && (hovered || look != Look::Bare) {
            self.scene.items.push(Item::Ring { rect, thickness: 1.0, color: if hovered { WHITE } else { LINE } });
        }
        let size = if rect.h > CONTROL { 15.0 } else { 14.0 };
        let width = self.copier.fonts.width(Face::SemiBold, size, &line);
        self.text(Face::SemiBold, size, rect.x + (rect.w - width) / 2.0, rect.middle(), ink, line);
        self.scene.hits.push((control, rect));
    }

    /// The open list of languages below its button, over everything else.
    fn languages(&mut self, icon: Rect) {
        let (fonts, texts) = (&self.copier.fonts, self.copier.texts);
        let labels: Vec<&str> = std::iter::once(texts.get(Text::SystemLanguage)).chain(Lang::ALL.iter().map(|lang| lang.own_name())).collect();
        fonts.begin(Face::SemiBold, &labels);
        let widths: Vec<f32> = labels.chunks(ROWS).map(|column| column.iter().map(|label| fonts.width(Face::SemiBold, 14.0, *label) + 28.0).fold(0.0, f32::max).ceil()).collect();
        let width = widths.iter().sum::<f32>() + 12.0 + 4.0 * (widths.len() - 1) as f32;
        let list = Rect::new(icon.right().round() - width, icon.bottom() + 6.0, width, ROWS as f32 * CONTROL + 12.0);
        self.scene.items.push(Item::List { rect: list });
        let covered = std::mem::take(&mut self.scene.hits);
        let mut x = list.x + 6.0;
        for (column, width) in widths.into_iter().enumerate() {
            for (row, label) in labels.iter().enumerate().skip(column * ROWS).take(ROWS) {
                let rect = Rect::new(x, list.y + 6.0 + (row % ROWS) as f32 * CONTROL, width, CONTROL);
                self.control(Control::Language(row), rect, if self.copier.row() == Some(row) { Look::Filled } else { Look::Bare }, (*label).to_string().into());
            }
            x += width + 4.0;
        }
        // The first control at a point is the one that is pressed. The edge of
        // the list belongs to it, not to what it covers.
        self.scene.hits.push((Control::Languages, list));
        self.scene.hits.extend(covered);
    }

    /// A row of which one is taken.
    fn choices(&mut self, mut x: f32, y: f32, choices: impl IntoIterator<Item = (Control, String, bool)>) {
        for (control, text, taken) in choices {
            let rect = Rect::new(x, y, self.copier.fonts.width(Face::SemiBold, 14.0, &text) + 28.0, CONTROL);
            self.control(control, rect, if taken { Look::Filled } else { Look::Bare }, text.into());
            x = rect.right() + 4.0;
        }
    }
}

impl App for Copier {
    fn resize(&mut self, width: f32, height: f32) {
        self.surface = (width, height);
        self.rebuild();
    }

    fn draw(&mut self, frame: &mut Frame) -> Option<Damage> {
        let (fit, origin) = self.placement();
        let mut canvas = Canvas::new(frame.pixels, frame.width, frame.height);
        canvas.clear(BLACK, DIM);
        canvas.place(frame.scale * fit, (origin.0 * frame.scale, origin.1 * frame.scale));
        let body = Rect::new(0.0, 0.0, WIDTH, self.scene.height);
        canvas.pill(body, CORNER, BLACK);
        canvas.ring(body, CORNER, 1.0, LINE);
        for item in &self.scene.items {
            match item {
                Item::Pill { rect, color } => canvas.pill(*rect, rect.h / 2.0, *color),
                Item::Ring { rect, thickness, color } => canvas.ring(*rect, rect.h / 2.0, *thickness, *color),
                Item::Text { rect, face, size, color, line } => canvas.text(&mut self.fonts, *face, *size, rect.x, rect.y, *color, line),
                Item::Horse { rect } => canvas.stencil(&Stencil::horse(), *rect, self.accent.main),
                Item::Translate { rect } => canvas.stencil(&Stencil::translate(), *rect, WHITE),
                Item::List { rect } => {
                    canvas.pill(*rect, 18.0, BLACK);
                    canvas.ring(*rect, 18.0, 1.0, WHITE);
                }
            }
        }
        None
    }

    fn input(&mut self, input: Input) -> Flow {
        let mut flow = Flow::Idle;
        match input {
            Input::PointerMove { x, y } | Input::Release { x, y } => {
                let hover = self.hit(self.at(x, y));
                if hover == self.hover {
                    return Flow::Idle;
                }
                self.hover = hover;
            }
            Input::PointerLeave => self.hover = None,
            Input::Press { x, y } => {
                let (x, y) = self.at(x, y);
                self.focus = None;
                let hit = self.hit((x, y));
                // A press beside the open list only closes it.
                if self.listing && hit != Some(Control::Languages) {
                    self.listing = false;
                    if !matches!(hit, Some(Control::Language(_))) {
                        return self.rebuild();
                    }
                }
                match hit {
                    Some(control) => flow = self.press(control),
                    // As in the panel, a press beside the window closes it.
                    None if !Rect::new(0.0, 0.0, WIDTH, self.scene.height).contains(x, y) => return Flow::Close,
                    None => {}
                }
            }
            Input::Scroll { .. } => {}
            Input::Key(press) => {
                if self.listing {
                    let (row, rows) = (self.row(), Lang::ALL.len() + 1);
                    match press.key {
                        Key::Up => self.pick_language(row.map_or(0, |row| row.saturating_sub(1))),
                        Key::Down => self.pick_language(row.map_or(0, |row| (row + 1).min(rows - 1))),
                        Key::Left | Key::Right => {}
                        _ => self.listing = false,
                    }
                    return self.rebuild();
                }
                let on = if self.texts.lang().rtl() { Key::Left } else { Key::Right };
                match press.key {
                    Key::Escape => return Flow::Close,
                    Key::Tab | Key::Down => self.move_focus(1),
                    Key::BackTab | Key::Up => self.move_focus(-1),
                    Key::Left | Key::Right => self.move_focus(if press.key == on { 1 } else { -1 }),
                    // Enter alone saves, as in other windows that ask.
                    Key::Enter => flow = self.press(self.focus.unwrap_or(Control::Save)),
                    Key::Space => flow = self.focus.map_or(Flow::Idle, |control| self.press(control)),
                    _ => {}
                }
            }
        }
        flow.max(self.rebuild())
    }

    /// The compositor and the clock are all that wakes it.
    #[cfg(not(windows))]
    fn wake_fds(&self) -> Vec<RawFd> {
        Vec::new()
    }

    fn deadline(&self) -> Option<Instant> {
        self.silent.is_some().then_some(self.look_at)
    }

    fn wake(&mut self) -> Flow {
        self.look_at = Instant::now() + LOOK;
        while let Some(silent) = &self.silent {
            match silent.try_recv() {
                Ok(track) => self.tracks[track].silent = true,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.silent = None,
            }
        }
        self.rebuild()
    }

    fn wants_all_keys(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::super::surface::KeyPress;
    use super::*;
    use crate::config::Track as Known;
    use crate::keys::Mods;

    const SURFACE: (f32, f32) = (1280.0, 720.0);

    fn clip(secs: f64, megabytes: u64) -> Source {
        Source::sample("Replay_2026-12-31_13-09-27.mp4", secs, megabytes << 20, &Known::ALL.map(|track| (Some(track), track.title())))
    }

    fn open(source: Source, lang: Lang) -> Copier {
        let mut copier = Copier::new(source, lang.code(), Lang::En);
        copier.resize(SURFACE.0, SURFACE.1);
        copier
    }

    fn click(copier: &mut Copier, control: Control) -> Flow {
        let (_, rect) = *copier.scene.hits.iter().find(|(other, _)| *other == control).unwrap_or_else(|| panic!("{control:?} is not shown"));
        let (fit, origin) = copier.placement();
        let (x, y) = (origin.0 + (rect.x + rect.w / 2.0) * fit, origin.1 + rect.middle() * fit);
        copier.input(Input::Press { x, y })
    }

    fn key(copier: &mut Copier, key: Key) -> Flow {
        copier.input(Input::Key(KeyPress { key, mods: Mods::default(), name: String::new() }))
    }

    fn texts(copier: &Copier) -> Vec<&str> {
        copier.scene.items.iter().filter_map(|item| if let Item::Text { line, .. } = item { Some(line.text.as_str()) } else { None }).collect()
    }

    #[test]
    fn enter_at_once_gives_all_of_the_sound_in_one_track() {
        let mut copier = open(clip(60.0, 229), Lang::En);
        assert_eq!(key(&mut copier, Key::Enter), Flow::Close);
        let (_, wish) = copier.answer().unwrap();
        assert_eq!(wish, Wish { sound: Sound { tracks: vec![0, 1, 2, 3], mixed: true }, size_mb: None });
    }

    #[test]
    fn the_picked_tracks_and_the_size_are_in_the_answer() {
        let mut copier = open(clip(60.0, 229), Lang::En);
        for control in [Control::Track(1), Control::Track(2), Control::Mixed(false), Control::Size(Some(50))] {
            assert_eq!(click(&mut copier, control), Flow::Redraw);
        }
        assert_eq!(click(&mut copier, Control::Save), Flow::Close);
        assert_eq!(copier.answer().unwrap().1, Wish { sound: Sound { tracks: vec![0, 3], mixed: false }, size_mb: Some(50) });
    }

    #[test]
    fn closing_it_asks_for_nothing() {
        for close in [|copier: &mut Copier| key(copier, Key::Escape), |copier: &mut Copier| click(copier, Control::Cancel), |copier: &mut Copier| copier.input(Input::Press { x: 2.0, y: 2.0 })] {
            let mut copier = open(clip(60.0, 229), Lang::En);
            assert_eq!(close(&mut copier), Flow::Close);
            assert!(copier.answer().is_none());
        }
    }

    #[test]
    fn only_sizes_below_that_of_the_video_are_offered() {
        let sizes = |secs, megabytes| open(clip(secs, megabytes), Lang::En).sizes();
        assert_eq!(sizes(60.0, 229), [None, Some(10), Some(50)]);
        assert_eq!(sizes(60.0, 9), [None]);
        // An hour cannot be made so small.
        assert_eq!(sizes(3600.0, 9000), [None, Some(500)]);
    }

    #[test]
    fn a_size_that_no_longer_fits_the_sound_is_dropped() {
        // At 10 MB there is room for one track of sound, but not for four.
        let mut copier = open(clip(400.0, 900), Lang::En);
        click(&mut copier, Control::Size(Some(10)));
        assert_eq!(copier.size, Some(10));
        click(&mut copier, Control::Mixed(false));
        assert_eq!((copier.size, copier.sizes().contains(&Some(10))), (None, false));
    }

    #[test]
    fn one_or_no_track_leaves_nothing_to_mix() {
        let mut copier = open(clip(60.0, 229), Lang::En);
        let height = copier.scene.height;
        for track in 0..3 {
            click(&mut copier, Control::Track(track));
        }
        assert!(!copier.controls().contains(&Control::Mixed(true)) && !texts(&copier).contains(&"The copy has no sound."));
        click(&mut copier, Control::Track(3));
        assert!(texts(&copier).contains(&"The copy has no sound."));
        assert_eq!(copier.scene.height, height, "nothing moves below the pointer");
    }

    #[test]
    fn of_another_video_only_the_first_track_is_on() {
        let source = Source::sample("film.mkv", 60.0, 90 << 20, &[(None, "English"), (None, ""), (None, "\u{1f600}")]);
        let copier = open(source, Lang::En);
        assert_eq!(copier.tracks.iter().map(|track| (track.name.as_str(), track.on)).collect::<Vec<_>>(), [("English", true), ("Track 2", false), ("Track 3", false)]);
        // A video without sound can still be made smaller.
        let copier = open(Source::sample("mute.mp4", 60.0, 90 << 20, &[]), Lang::En);
        assert!(texts(&copier).contains(&"The copy has no sound.") && copier.controls().contains(&Control::Size(Some(50))));
    }

    #[test]
    fn a_silent_track_is_marked_once_it_is_known() {
        let mut copier = open(clip(60.0, 229), Lang::En);
        assert_eq!(copier.deadline(), None);
        let (sender, silent) = mpsc::channel();
        copier.silent = Some(silent);
        assert!(copier.deadline().is_some_and(|at| at <= Instant::now()));
        assert_eq!(copier.wake(), Flow::Idle);
        sender.send(1).unwrap();
        assert_eq!(copier.wake(), Flow::Redraw);
        assert_eq!(texts(&copier).iter().filter(|text| **text == "silent").count(), 1);
        drop(sender);
        copier.wake();
        assert_eq!(copier.deadline(), None, "nothing wakes it any more");
    }

    #[test]
    fn the_keyboard_reaches_every_control() {
        let mut copier = open(clip(60.0, 229), Lang::En);
        let mut seen = Vec::new();
        for _ in 0..copier.controls().len() {
            key(&mut copier, Key::Tab);
            seen.extend(copier.focus);
        }
        assert_eq!(seen, copier.controls());
        key(&mut copier, Key::Tab);
        assert_eq!(key(&mut copier, Key::Space), Flow::Redraw);
        assert!(!copier.tracks[0].on);
        // What stands on the left comes next in a language from the right.
        let mut copier = open(clip(60.0, 229), Lang::Ar);
        key(&mut copier, Key::Tab);
        key(&mut copier, Key::Left);
        assert_eq!(copier.focus, Some(Control::Track(1)));
    }

    /// The window of each language, with every text in it at its longest.
    fn crowded(lang: Lang) -> [Copier; 2] {
        [true, false].map(|mixed| {
            let mut copier = open(clip(300.0, 2400), lang);
            copier.tracks.iter_mut().for_each(|track| track.silent = true);
            (copier.mixed, copier.size) = (mixed, Some(if mixed { 10 } else { 50 }));
            copier.rebuild();
            copier
        })
    }

    #[test]
    fn everything_fits_in_every_language() {
        for &lang in Lang::ALL {
            for copier in crowded(lang) {
                let shown = texts(&copier).join(" | ");
                assert!(!shown.contains('\u{2026}'), "{lang:?}: a text is cut: {shown}");
                for item in &copier.scene.items {
                    let rect = *item.clone().rect();
                    assert!(rect.x >= PAD - 0.5 && rect.right() <= WIDTH - PAD + 0.5, "{lang:?}: {item:?}");
                }
                let hits = &copier.scene.hits;
                for (index, (control, rect)) in hits.iter().enumerate() {
                    let apart = |other: &Rect| rect.right() <= other.x || other.right() <= rect.x || rect.bottom() <= other.y || other.bottom() <= rect.y;
                    assert!(hits[index + 1..].iter().all(|(_, other)| apart(other)), "{lang:?}: {control:?} is below another");
                }
            }
        }
    }

    #[test]
    fn a_language_is_picked_from_the_list_and_told_to_the_config() {
        let mut copier = open(clip(60.0, 229), Lang::En);
        assert_eq!(copier.language(), None);
        click(&mut copier, Control::Languages);
        let german = Lang::ALL.iter().position(|lang| *lang == Lang::De).unwrap() + 1;
        assert_eq!(click(&mut copier, Control::Language(german)), Flow::Redraw);
        assert_eq!((copier.language(), copier.listing), (Some("de"), false));
        assert!(texts(&copier).contains(&"Kopie speichern") && texts(&copier).contains(&"Spiel"));
        // It is told also when the window is closed without a copy.
        assert_eq!(click(&mut copier, Control::Close), Flow::Close);
        assert!(copier.answer().is_none() && copier.language() == Some("de"));
    }

    #[test]
    fn the_open_list_takes_the_keys_and_the_presses() {
        let mut copier = open(clip(60.0, 229), Lang::En);
        click(&mut copier, Control::Languages);
        // Beside the list, also outside of the window, it only closes.
        assert_eq!(copier.input(Input::Press { x: 2.0, y: 2.0 }), Flow::Redraw);
        assert!(!copier.listing);
        click(&mut copier, Control::Languages);
        let before = copier.row().unwrap();
        key(&mut copier, Key::Down);
        assert_eq!((copier.row(), copier.listing), (Some(before + 1), true));
        for _ in 0..20 {
            key(&mut copier, Key::Up);
        }
        assert_eq!(copier.language(), Some("system"));
        assert_ne!(key(&mut copier, Key::Escape), Flow::Close);
        assert_eq!(key(&mut copier, Key::Escape), Flow::Close);
        // A language that nobody knows is English, and none is marked.
        assert_eq!(Copier::new(clip(60.0, 229), "xx", Lang::De).row(), None);
    }

    #[test]
    fn the_open_list_stays_inside_the_window() {
        for &lang in Lang::ALL {
            for source in [clip(60.0, 229), Source::sample("mute.mp4", 9.0, 5 << 20, &[])] {
                let mut copier = open(source, lang);
                click(&mut copier, Control::Languages);
                let list = copier.scene.items.iter().find_map(|item| if let Item::List { rect } = item { Some(*rect) } else { None }).unwrap();
                assert!(list.x >= PAD && list.right() <= WIDTH - PAD && list.bottom() <= copier.scene.height, "{lang:?}: {list:?} in {}", copier.scene.height);
                let rows = copier.scene.hits.iter().filter(|(control, _)| matches!(control, Control::Language(_)));
                assert!(rows.clone().all(|(_, rect)| rect.x >= list.x && rect.right() <= list.right()) && rows.count() == Lang::ALL.len() + 1);
            }
        }
    }

    /// Writes the window in every language into the folder in `NVR_TEST_OUT`.
    #[test]
    #[ignore = "writes pictures to look at"]
    fn write_pictures() {
        let folder = std::path::PathBuf::from(std::env::var_os("NVR_TEST_OUT").expect("NVR_TEST_OUT names a folder"));
        let write = |copier: &mut Copier, name: &str| {
            let (width, height) = (1280usize, 900usize);
            copier.resize(width as f32 / 1.6, height as f32 / 1.6);
            let mut pixels = vec![0u32; width * height];
            copier.draw(&mut Frame { pixels: &mut pixels, width, height, scale: 1.6 });
            let bytes: Vec<u8> = pixels.iter().flat_map(|pixel| [(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8, 255]).collect();
            crate::png::write(&crate::png::Picture { width, height, stride: width * 4, order: crate::png::Order::Rgba, pixels: bytes }, &folder.join(format!("{name}.png"))).unwrap();
        };
        let mut first = open(clip(60.0, 229), Lang::En);
        first.tracks[1].silent = true;
        write(&mut first, "first");
        click(&mut first, Control::Languages);
        write(&mut first, "list");
        click(&mut first, Control::Languages);
        let mut arabic = open(clip(60.0, 229), Lang::Ar);
        click(&mut arabic, Control::Languages);
        write(&mut arabic, "list-ar");
        click(&mut first, Control::Track(1));
        click(&mut first, Control::Track(2));
        click(&mut first, Control::Track(3));
        click(&mut first, Control::Size(Some(50)));
        write(&mut first, "one");
        for &lang in Lang::ALL {
            let [mut one, mut apart] = crowded(lang);
            write(&mut one, &format!("{}-one", lang.code()));
            write(&mut apart, &format!("{}-apart", lang.code()));
        }
    }
}
