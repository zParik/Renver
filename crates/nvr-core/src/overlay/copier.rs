//! The window in which the user picks what a copy of a video is to hold. A
//! file manager opens it. It only asks: whoever shows it makes the copy.

#[cfg(not(windows))]
use std::os::fd::RawFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use super::canvas::{BLACK, Canvas, Color, Face, Fonts, GREY, LINE, Line, PALE_PINK, PINK, Rect, WHITE};
use super::panel::{clock, track_label};
use super::surface::{App, Damage, Flow, Frame, Input, Key};
use crate::compress::copy::{Source, Wish};
use crate::compress::{Sound, good_secs};
use crate::lang::{Lang, Text, Texts};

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
}

/// How a control looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    /// One that is on, or the button for what the window is about.
    Filled,
    /// One that can be turned on by itself.
    Outlined,
    /// The other choices of a row.
    Bare,
}

#[derive(Debug, Clone, PartialEq)]
enum Item {
    Pill { rect: Rect, color: Color },
    Ring { rect: Rect, thickness: f32, color: Color },
    /// `rect` is as wide as the text, and `rect.y` is its baseline.
    Text { rect: Rect, face: Face, size: f32, color: Color, line: Line },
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
    texts: &'static Texts,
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
    /// The window for `source` in the language `lang`. All tracks of a clip are
    /// on at first, and only the first one of any other video, whose tracks may
    /// be the same speech in several languages.
    pub fn new(source: Source, lang: Lang) -> Self {
        let texts = Texts::of(lang);
        let fonts = Fonts::for_lang(texts.lang());
        let clip = source.is_clip();
        let name = |(index, heard): (usize, &crate::compress::copy::Heard)| match heard.track {
            Some(track) => track_label(texts, track).to_string(),
            None if !heard.name.is_empty() && fonts.shows(&heard.name) => heard.name.clone(),
            None => texts.fill(Text::CopyTrack, &[("n", &(index + 1).to_string())]),
        };
        let tracks = source.tracks.iter().enumerate().map(|(index, heard)| Track { name: name((index, heard)), on: clip || index == 0, silent: false }).collect();
        Self { source, texts, fonts, tracks, mixed: true, size: None, silent: None, look_at: Instant::now(), done: Arc::default(), scene: Scene::default(), surface: (0.0, 0.0), hover: None, focus: None, wish: None }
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
        controls.extend([Control::Cancel, Control::Save]);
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
            Control::Cancel => return Flow::Close,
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

        let mut y = 28.0;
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
                small(&mut sketch, y + (CONTROL - BELOW) / 2.0 - 2.0, PALE_PINK, texts.get(Text::CopyNoSound));
            }
            y += CONTROL + BELOW + 10.0;
        }

        sketch.label(y, labels[2]);
        let text = |size: Option<u32>| size.map_or_else(|| texts.get(Text::CopyOriginalSize).to_string(), |size| texts.fill(Text::Megabytes, &[("n", &size.to_string())]));
        sketch.choices(column, y, self.sizes().into_iter().map(|size| (Control::Size(size), text(size), size == self.size)));
        if let Some((size, secs)) = self.size.and_then(|size| Some((size, good_secs(size)?))).filter(|(_, secs)| self.source.secs() > *secs as f64) {
            small(&mut sketch, y + CONTROL, PALE_PINK, &texts.fill(Text::SizeWarning, &[("secs", &secs.to_string()), ("size", &size.to_string())]));
        }
        y += CONTROL + BELOW + 14.0;

        let button = |text: Text| (texts.get(text), fonts.width(Face::SemiBold, 15.0, texts.get(text)) + 44.0);
        let ((save, save_width), (cancel, cancel_width)) = (button(Text::CopySave), button(Text::Cancel));
        let place = Rect::new(right - save_width, y, save_width, 40.0);
        sketch.control(Control::Save, place, Look::Filled, save.to_string().into());
        sketch.control(Control::Cancel, Rect::new(place.x - 10.0 - cancel_width, y, cancel_width, 40.0), Look::Outlined, cancel.to_string().into());
        y += 40.0 + 28.0;

        let mut scene = sketch.scene;
        if let Some((_, rect)) = scene.hits.iter().find(|(control, _)| Some(*control) == self.focus) {
            scene.items.push(Item::Ring { rect: rect.grown(4.0), thickness: 2.0, color: PALE_PINK });
        }
        scene.height = y;
        if texts.lang().rtl() {
            let items = scene.items.iter_mut().map(|item| match item {
                Item::Pill { rect, .. } | Item::Ring { rect, .. } | Item::Text { rect, .. } => rect,
            });
            for rect in items.chain(scene.hits.iter_mut().map(|(_, rect)| rect)) {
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
                self.scene.items.push(Item::Pill { rect, color: if hovered { PALE_PINK } else { PINK } });
                BLACK
            }
            _ if hovered => WHITE,
            Look::Outlined if control != Control::Cancel => GREY,
            _ => WHITE,
        };
        if look != Look::Filled && (hovered || look == Look::Outlined) {
            self.scene.items.push(Item::Ring { rect, thickness: 1.0, color: if hovered { WHITE } else { LINE } });
        }
        let size = if rect.h > CONTROL { 15.0 } else { 14.0 };
        let width = self.copier.fonts.width(Face::SemiBold, size, &line);
        self.text(Face::SemiBold, size, rect.x + (rect.w - width) / 2.0, rect.middle(), ink, line);
        self.scene.hits.push((control, rect));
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
                match self.hit((x, y)) {
                    Some(control) => flow = self.press(control),
                    // As in the panel, a press beside the window closes it.
                    None if !Rect::new(0.0, 0.0, WIDTH, self.scene.height).contains(x, y) => return Flow::Close,
                    None => {}
                }
            }
            Input::Scroll { .. } => {}
            Input::Key(press) => {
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
        let mut copier = Copier::new(source, lang);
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
                    let (Item::Pill { rect, .. } | Item::Ring { rect, .. } | Item::Text { rect, .. }) = item;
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
