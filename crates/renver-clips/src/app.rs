//! What happens when the user does something, and what the window shows.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::CStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use nvr_core::compress::copy::Source;
use nvr_core::compress::cut::{Cut, Mute};
use nvr_core::compress::look::{self, Area, Look};
use nvr_core::config::Config;
use nvr_core::overlay::accent::Accent;
use nvr_core::overlay::canvas::Color;
use slint::{ComponentHandle, GraphicsAPI, Image, Model, ModelRc, RenderingState, SharedString, Timer, TimerMode, VecModel};

use crate::library::{self, Clip, Order};
use crate::loader::{Done, Loader};
use crate::mpv::Picture;
use crate::player::Player;
use crate::screen::Screen;
use crate::store::{Choices, Info, Previews};
use crate::strip::{self, Pixels, View};
use crate::{App, Hush, Mark, Pictures, Shades, Row, Shelf, Spot, Tile, Track, system};

/// The size in MB that Discord takes from everyone, and the longest part in
/// seconds that is made to fit into it. Past `GOOD_SECS` it gets blurry.
const SMALL_MB: u32 = 10;
const SMALL_SECS: f64 = 150.0;
const GOOD_SECS: f64 = 30.0;
/// How much of the end is picked at first: the key is pressed after the moment.
const LAST: f64 = 30.0;
const TOAST: Duration = Duration::from_secs(6);
const RESCAN: Duration = Duration::from_secs(4);
/// How long a video may take to open.
const PATIENCE: Duration = Duration::from_secs(3);
const TICK: Duration = Duration::from_millis(16);
/// While it plays, each picture of the video brings the time along. Without a
/// picture for this long, the time moves by itself.
const NO_PICTURE: Duration = Duration::from_millis(120);
/// How many covers stay in memory.
const COVERS: usize = 120;

static NEVER: AtomicBool = AtomicBool::new(false);

thread_local! {
    static STATE: RefCell<Option<Rc<State>>> = const { RefCell::new(None) };
}

/// Runs `job` with the app on the thread of the window, from any thread.
pub fn on_window(job: impl FnOnce(&Rc<State>) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        let state = STATE.with_borrow(Clone::clone);
        if let Some(state) = state {
            job(&state);
        }
    });
}

/// What the button in the message at the bottom does.
enum Action {
    Undo,
    Show(PathBuf),
}

struct Open {
    clip: Clip,
    info: Info,
    volumes: Vec<f32>,
    sheet: Pixels,
    closer: HashMap<u32, Pixels>,
    tracks: Rc<VecModel<Track>>,
    since: Instant,
    /// It played when the mouse took hold of the strip.
    resume: bool,
    scrubbing: bool,
}

pub struct State {
    pub app: App,
    /// The colour of the window, for the pictures that are drawn here.
    accent: Accent,
    previews: Previews,
    loader: Loader,
    player: RefCell<Player>,
    dir: PathBuf,
    clips: RefCell<Vec<Clip>>,
    shown: RefCell<Vec<usize>>,
    games: RefCell<Vec<String>>,
    shelf: RefCell<library::Shelf>,
    infos: RefCell<HashMap<String, Info>>,
    asked: RefCell<HashSet<String>>,
    /// Videos that no preview could be made of.
    broken: RefCell<HashSet<String>>,
    choices: RefCell<Choices>,
    open: RefCell<Option<Open>>,
    /// Goes to the trash once there is no undo any more.
    deleted: RefCell<Option<PathBuf>>,
    action: RefCell<Option<Action>>,
    covers: RefCell<HashMap<String, Image>>,
    sheet: RefCell<Option<(String, Image)>>,
    copied: RefCell<Option<system::Copied>>,
    /// When the video last had a new picture.
    pictured: Cell<Instant>,
    /// Size of the video on the screen, in its pixels.
    size: Rc<Cell<(u32, u32)>>,
    blurs: Rc<VecModel<Spot>>,
    mutes: Rc<VecModel<Hush>>,
    lanes: Rc<VecModel<Image>>,
    toast: Timer,
}

/// For tests: notes how long a tick took when it ends.
#[cfg(feature = "drive")]
struct Timed(Instant);

#[cfg(feature = "drive")]
impl Drop for Timed {
    fn drop(&mut self) {
        crate::pace::tick(self.0.elapsed());
    }
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

/// The folder of the clips, as Renver's settings have it.
fn clips_dir(config: &Config) -> PathBuf {
    std::env::var_os("RENVER_CLIPS_DIR").map_or_else(|| config.output_dir(), PathBuf::from)
}

/// Gives the window the colours of `accent`.
fn paint(app: &App, accent: Accent) {
    let look = app.global::<Shades>();
    let color = |color: Color| slint::Color::from_argb_encoded(0xff00_0000 | color.0);
    look.set_pink(color(accent.main));
    look.set_pink_lit(color(accent.lit));
    look.set_deep(color(accent.deep));
    look.set_pale(color(accent.pale));
    if accent != Accent::PINK {
        let horse = include_str!("../ui/horse.svg").replace(&Accent::PINK.main.to_string(), &accent.main.to_string());
        if let Ok(horse) = slint::Image::load_from_svg_data(horse.as_bytes()) {
            app.set_horse(horse);
        }
    }
}

pub fn run() -> Result<(), String> {
    // A broken settings file is for Renver to complain about.
    let config = Config::load().unwrap_or_default();
    let player = Player::new()?;
    let app = App::new().map_err(|e| e.to_string())?;
    let accent = Accent::chosen(&config, Accent::of_matugen());
    paint(&app, accent);
    // The desktop finds the icon by the name of the .desktop file.
    let _ = slint::set_xdg_app_id("renver-clips");
    let size = Rc::new(Cell::new((0, 0)));
    show_video(&app, &player, size.clone())?;
    let previews = Previews::open();
    let loader = Loader::start(previews.clone(), |done| on_window(move |state| state.done(done)));
    let state = Rc::new(State {
        app,
        accent,
        previews,
        loader,
        player: RefCell::new(player),
        dir: clips_dir(&config),
        clips: RefCell::default(),
        shown: RefCell::default(),
        games: RefCell::default(),
        shelf: RefCell::default(),
        infos: RefCell::default(),
        asked: RefCell::default(),
        broken: RefCell::default(),
        choices: RefCell::new(Choices::load()),
        open: RefCell::default(),
        deleted: RefCell::default(),
        action: RefCell::default(),
        covers: RefCell::default(),
        sheet: RefCell::default(),
        copied: RefCell::default(),
        pictured: Cell::new(Instant::now()),
        size,
        blurs: Rc::default(),
        mutes: Rc::default(),
        lanes: Rc::default(),
        toast: Timer::default(),
    });
    state.app.set_blurs(ModelRc::from(state.blurs.clone()));
    state.app.set_mutes(ModelRc::from(state.mutes.clone()));
    state.app.set_lanes(ModelRc::from(state.lanes.clone()));
    state.app.set_watermark(state.choices.borrow().watermark);
    STATE.set(Some(state.clone()));
    state.connect();
    state.scan();
    state.previews.tidy(&state.clips.borrow());
    let (tick, rescan) = (Timer::default(), Timer::default());
    let each = |state: &Rc<State>, does: fn(&Rc<State>)| {
        let state = Rc::downgrade(state);
        move || {
            if let Some(state) = state.upgrade() {
                does(&state);
            }
        }
    };
    tick.start(TimerMode::Repeated, TICK, each(&state, State::tick));
    rescan.start(TimerMode::Repeated, RESCAN, each(&state, State::rescan));
    #[cfg(feature = "drive")]
    crate::drive::start();
    let ran = state.app.run().map_err(|e| e.to_string());
    state.empty_trash();
    STATE.set(None);
    ran
}

/// Draws the video into a texture of the window.
fn show_video(app: &App, player: &Player, size: Rc<Cell<(u32, u32)>>) -> Result<(), String> {
    let (weak, mpv) = (app.as_weak(), player.mpv().clone());
    let mut screen: Option<Screen> = None;
    let notify = move |state: RenderingState, api: &GraphicsAPI<'_>| match (state, api) {
        (RenderingState::RenderingSetup, GraphicsAPI::NativeOpenGL { get_proc_address }) => {
            // SAFETY: Slint's context is the current one here.
            let gl = unsafe { glow::Context::from_loader_function_cstr(|name: &CStr| get_proc_address(name)) };
            let on_new = || on_window(|state| state.pictured());
            match Picture::new(&mpv, *get_proc_address, on_new) {
                Ok(picture) => screen = Some(Screen::new(gl, picture)),
                Err(e) => eprintln!("renver-clips: no video: {e}"),
            }
        }
        (RenderingState::BeforeRendering, _) => {
            #[cfg(feature = "drive")]
            crate::pace::begins();
            let (Some(app), Some(screen)) = (weak.upgrade(), &mut screen) else { return };
            match screen.draw(size.get()) {
                Ok(Some(image)) => app.set_frame(image),
                Ok(None) => {}
                Err(e) => eprintln!("renver-clips: {e}"),
            }
        }
        #[cfg(feature = "drive")]
        (RenderingState::AfterRendering, _) => crate::pace::ends(),
        (RenderingState::RenderingTeardown, _) => screen = None,
        _ => {}
    };
    app.window().set_rendering_notifier(notify).map_err(|e| e.to_string())
}

impl State {
    fn connect(self: &Rc<Self>) {
        macro_rules! on {
            ($set:ident, |$state:ident $(, $arg:ident)*| $body:expr) => {{
                let weak = Rc::downgrade(self);
                self.app.$set(move |$($arg),*| {
                    if let Some($state) = weak.upgrade() {
                        $body
                    }
                });
            }};
        }
        on!(on_list_changed, |state| state.show_list());
        on!(on_open, |state, id, place| state.open(id as usize, place as f64));
        on!(on_star, |state, id| state.star(id as usize));
        on!(on_shelf, |state, i| state.go_to(if i == 0 { library::Shelf::All } else { library::Shelf::Favorites }));
        on!(on_game, |state, i| {
            let game = state.games.borrow()[i as usize].clone();
            state.go_to(library::Shelf::Game(game));
        });
        on!(on_largest, |state| {
            state.app.set_order(2);
            state.go_to(library::Shelf::All);
        });
        on!(on_toast_clicked, |state| state.act());
        on!(on_leave, |state| state.leave());
        on!(on_turn, |state, by| state.turn(by));
        on!(on_play, |state| state.play());
        on!(on_scrub, |state, at| state.scrub(at as f64));
        on!(on_settle, |state| state.settle());
        on!(on_strip_changed, |state| state.draw_strip());
        on!(on_part_changed, |state| state.show_part());
        on!(on_volume, |state, track, value| state.set_volume(track as usize, value));
        on!(on_cut, |state| state.cut(None));
        on!(on_look_changed, |state| state.show_part());
        on!(on_add_blur, |state| state.add_blur());
        on!(on_blur_moved, |state, i, spot| state.blurs.set_row_data(i as usize, spot));
        on!(on_blur_settled, |state| state.show_blurs());
        on!(on_blur_closed, |state, i| {
            state.blurs.remove(i as usize);
            state.show_blurs();
        });
        on!(on_mute_added, |state, mute| {
            state.mutes.push(mute);
            state.draw_strip();
        });
        on!(on_mute_moved, |state, i, mute| {
            state.mutes.set_row_data(i as usize, mute);
            state.draw_strip();
        });
        on!(on_mute_closed, |state, i| {
            state.mutes.remove(i as usize);
            state.show_mutes();
        });
        on!(on_mutes_settled, |state| state.show_mutes());
        on!(on_mark_toggled, |state, on| {
            state.choices.borrow_mut().watermark = on;
            state.keep_choices();
            state.show_part();
        });
        on!(on_small, |state| state.cut(Some(SMALL_MB)));
        on!(on_folder, |state| if let Some(open) = &*state.open.borrow() {
            system::show(&open.clip.path);
        });
        on!(on_delete, |state| state.delete());
        let pictures = self.app.global::<Pictures>();
        let weak = Rc::downgrade(self);
        pictures.on_cover(move |id| weak.upgrade().and_then(|state| state.cover(id as usize)).unwrap_or_default());
        let weak = Rc::downgrade(self);
        pictures.on_sheet(move |id| weak.upgrade().and_then(|state| state.sheet(id as usize)).unwrap_or_default());
        pictures.on_length(|secs| library::length(secs as f64).into());
    }

    // The library.

    fn scan(&self) {
        let mut clips = library::scan(&self.dir);
        if let Some(gone) = &*self.deleted.borrow() {
            clips.retain(|clip| clip.path != *gone);
        }
        if *self.clips.borrow() == clips && !clips.is_empty() {
            return;
        }
        let mut new = Vec::new();
        for clip in &clips {
            let key = clip.key();
            if self.infos.borrow().contains_key(&key) || self.asked.borrow().contains(&key) {
                continue;
            }
            match self.previews.info(clip) {
                Some(info) => drop(self.infos.borrow_mut().insert(key, info)),
                None => {
                    self.asked.borrow_mut().insert(key);
                    new.push(clip.clone());
                }
            }
        }
        self.loader.preview(new);
        *self.clips.borrow_mut() = clips;
        self.show_list();
        self.show_place();
    }

    fn rescan(self: &Rc<Self>) {
        // While something is dragged or watched, nothing may jump.
        if !self.app.get_in_clip() {
            self.scan();
        } else {
            self.leave_if_gone();
        }
    }

    fn done(&self, done: Done) {
        match done {
            Done::Preview(key, Ok(info)) => {
                self.infos.borrow_mut().insert(key, info);
                self.show_list();
            }
            Done::Preview(key, Err(e)) => {
                eprintln!("renver-clips: no preview: {e}");
                self.broken.borrow_mut().insert(key);
            }
            Done::Closer(key, at, path) => {
                let pixels = Image::load_from_path(&path).ok().and_then(|image| image.to_rgba8());
                if let (Some(open), Some(pixels)) = (&mut *self.open.borrow_mut(), pixels)
                    && open.clip.key() == key
                {
                    open.closer.insert(at, pixels);
                } else {
                    return;
                }
                self.draw_strip();
            }
        }
    }

    fn show_list(&self) {
        let (clips, infos, choices, shelf) = (self.clips.borrow(), self.infos.borrow(), self.choices.borrow(), self.shelf.borrow());
        let secs = |clip: &Clip| infos.get(&clip.key()).map_or(0.0, |info| info.secs);
        let order = [Order::Newest, Order::Longest, Order::Largest][self.app.get_order().clamp(0, 2) as usize];
        let words = self.app.get_words();
        let shown = library::shown(&clips, &shelf, &words, order, |clip| choices.favorites.contains(&clip.path), secs);
        let tile = |&id: &usize| {
            let clip = &clips[id];
            let info = infos.get(&clip.key());
            let copies = match clip.copies.len() {
                0 => String::new(),
                1 => "   +1 copy".into(),
                more => format!("   +{more} copies"),
            };
            let kind = if clip.recording { "   recording" } else { "" };
            // By day the heading has the date already.
            let time = if order == Order::Newest { library::clock(clip.made.time()) } else { clip.made.format("%-d %b %H:%M").to_string() };
            Tile {
                id: id as i32,
                title: clip.title().into(),
                sub: format!("{time}   {}{kind}{copies}", library::size(clip.bytes)).into(),
                length: info.map_or(SharedString::new(), |info| library::length(info.secs.round()).into()),
                secs: info.map_or(0.0, |info| info.secs as f32),
                star: choices.favorites.contains(&clip.path),
                ready: info.is_some(),
            }
        };
        let columns = self.app.get_columns().max(1) as usize;
        let today = chrono::Local::now().date_naive();
        let mut rows = Vec::new();
        for part in shown.chunk_by(|&a, &b| order != Order::Newest || clips[a].made.date() == clips[b].made.date()) {
            for (i, places) in part.chunks(columns).enumerate() {
                let first = i == 0 && order == Order::Newest;
                rows.push(Row {
                    heading: if first { library::day(clips[places[0]].made.date(), today).into() } else { SharedString::new() },
                    count: if first { if part.len() == 1 { "1 clip".into() } else { format!("{} clips", part.len()).into() } } else { SharedString::new() },
                    tiles: model(places.iter().map(tile).collect()),
                });
            }
        }
        let (empty, note) = match &*shelf {
            _ if !words.trim().is_empty() => ("Nothing found", "Try a game or a day."),
            library::Shelf::Favorites => ("No favorites yet", "Star a clip to keep it here."),
            _ => ("No clips yet", "Clips that you save with Renver show up here."),
        };
        self.app.set_empty(empty.into());
        self.app.set_empty_note(note.into());
        self.app.set_rows(model(rows));

        let favorites = clips.iter().filter(|clip| choices.favorites.contains(&clip.path)).count();
        let entry = |name: &str, count: usize, chosen: bool| Shelf { name: name.into(), count: count as i32, chosen };
        self.app.set_shelves(model(vec![entry("All clips", clips.len(), *shelf == library::Shelf::All), entry("Favorites", favorites, *shelf == library::Shelf::Favorites)]));
        let games = library::games(&clips);
        self.app.set_games(model(games.iter().map(|(game, count)| entry(&library::title(game), *count, *shelf == library::Shelf::Game(game.clone()))).collect()));
        let all = || clips.iter().flat_map(|clip| std::iter::once(clip).chain(&clip.copies));
        self.app.set_room(library::size(all().map(|clip| clip.bytes).sum()).into());
        let videos = all().count();
        self.app.set_room_note(format!("used by {videos} {}", if videos == 1 { "video" } else { "videos" }).into());
        drop((clips, infos, choices, shelf));
        *self.games.borrow_mut() = games.into_iter().map(|(game, _)| game).collect();
        *self.shown.borrow_mut() = shown;
    }

    fn go_to(&self, shelf: library::Shelf) {
        self.leave();
        *self.shelf.borrow_mut() = shelf;
        self.show_list();
    }

    fn star(&self, id: usize) {
        let path = self.clips.borrow()[id].path.clone();
        self.choices.borrow_mut().toggle_favorite(&path);
        self.keep_choices();
        self.show_list();
    }

    fn keep_choices(&self) {
        if let Err(e) = self.choices.borrow().save() {
            self.say(&e, None);
        }
    }

    fn cover(&self, id: usize) -> Option<Image> {
        let clips = self.clips.borrow();
        let (key, path) = clips.get(id).map(|clip| (clip.key(), self.previews.cover(clip)))?;
        let mut covers = self.covers.borrow_mut();
        if let Some(image) = covers.get(&key) {
            return Some(image.clone());
        }
        let image = Image::load_from_path(&path).ok()?;
        if covers.len() >= COVERS {
            covers.clear();
        }
        covers.insert(key, image.clone());
        Some(image)
    }

    fn sheet(&self, id: usize) -> Option<Image> {
        let clips = self.clips.borrow();
        let clip = clips.get(id)?;
        let key = clip.key();
        let mut sheet = self.sheet.borrow_mut();
        if sheet.as_ref().is_none_or(|(of, _)| *of != key) {
            *sheet = Some((key, Image::load_from_path(&self.previews.sheet(clip)).ok()?));
        }
        sheet.as_ref().map(|(_, image)| image.clone())
    }

    // The clip that is open.

    /// `place` is where the mouse was on its picture, from 0 to 1, or less.
    fn open(self: &Rc<Self>, id: usize, place: f64) {
        let Some(clip) = self.clips.borrow().get(id).cloned() else { return };
        let Some(info) = self.infos.borrow().get(&clip.key()).cloned() else {
            let broken = self.broken.borrow().contains(&clip.key());
            return self.say(if broken { "This video cannot be played" } else { "The preview is not ready yet" }, None);
        };
        let sheet = Image::load_from_path(&self.previews.sheet(&clip)).ok().and_then(|image| image.to_rgba8()).unwrap_or_else(|| Pixels::new(1, 1));
        let secs = info.secs;
        let (from, to) = if (0.0..0.8).contains(&place) { ((place * secs - 5.0).max(0.0), (place * secs + LAST - 5.0).min(secs)) } else { ((secs - LAST).max(0.0), secs) };
        let volumes = vec![1.0; info.tracks.len()];
        let tracks = Rc::new(VecModel::from(info.tracks.iter().map(|name| Track { name: name.into(), volume: 1.0 }).collect::<Vec<_>>()));
        let app = &self.app;
        let facts = format!("{}, {}\n{}p, {:.0} FPS, {}, {}", library::day(clip.made.date(), chrono::Local::now().date_naive()), library::clock(clip.made.time()), info.height, info.fps, library::length(secs.round()), library::size(clip.bytes));
        app.set_name(clip.title().into());
        app.set_facts(facts.into());
        app.set_total(library::length(secs.round()).into());
        app.set_tracks(ModelRc::from(tracks.clone()));
        app.set_trouble(SharedString::new());
        app.set_replace(false);
        app.set_cropping(false);
        app.set_size(0);
        app.set_lines(info.height as i32);
        self.blurs.set_vec(Vec::new());
        app.set_muting(false);
        self.mutes.set_vec(Vec::new());
        let opened = self.player.borrow_mut().open(&clip.path, from, &volumes);
        *self.open.borrow_mut() = Some(Open { clip, info, volumes, sheet, closer: HashMap::new(), tracks, since: Instant::now(), resume: false, scrubbing: false });
        // First the length, as the rest is kept inside of it.
        app.set_secs(secs as f32);
        app.set_view_from(0.0);
        app.set_view_to(secs as f32);
        app.set_from(from as f32);
        app.set_to(to as f32);
        app.set_at(from as f32);
        app.set_in_clip(true);
        app.invoke_take_keys();
        self.show_place();
        self.show_part();
        self.draw_strip();
        if let Err(e) = opened {
            app.set_trouble(e.into());
        }
    }

    /// Which of the shown clips is open.
    fn place(&self) -> Option<usize> {
        let (open, clips) = (self.open.borrow(), self.clips.borrow());
        let path = &open.as_ref()?.clip.path;
        self.shown.borrow().iter().position(|&id| clips[id].path == *path)
    }

    fn show_place(&self) {
        let (count, place) = (self.shown.borrow().len(), self.place());
        let app = &self.app;
        app.set_number(place.filter(|_| count > 1).map_or(SharedString::new(), |place| format!("{} of {count}", place + 1).into()));
        app.set_has_previous(place.is_some_and(|place| place > 0));
        app.set_has_next(place.is_some_and(|place| place + 1 < count));
        app.set_back(match &*self.shelf.borrow() {
            library::Shelf::All => "All clips".into(),
            library::Shelf::Favorites => "Favorites".into(),
            library::Shelf::Game(game) => library::title(game).into(),
        });
    }

    fn turn(self: &Rc<Self>, by: i32) {
        let next = self.place().and_then(|place| place.checked_add_signed(by as isize)).and_then(|place| self.shown.borrow().get(place).copied());
        if let Some(id) = next {
            self.open(id, -1.0);
        }
    }

    fn leave(&self) {
        if self.open.borrow_mut().take().is_some() {
            self.player.borrow_mut().close();
        }
        self.app.set_in_clip(false);
        self.app.set_playing(false);
        self.scan();
    }

    /// Closes the clip when its file is not there any more.
    fn leave_if_gone(self: &Rc<Self>) -> bool {
        let gone = self.open.borrow().as_ref().is_some_and(|open| !open.clip.path.exists());
        if gone {
            self.leave();
            self.say("This clip was moved or deleted", None);
        }
        gone
    }

    fn part(&self) -> (f64, f64) {
        (self.app.get_from() as f64, self.app.get_to() as f64)
    }

    fn play(&self) {
        if self.open.borrow().is_none() {
            return;
        }
        let mut player = self.player.borrow_mut();
        if player.is_playing() {
            return player.pause(true);
        }
        let ((from, to), at) = (self.part(), self.app.get_at() as f64);
        if (to - 0.12..=to + 0.12).contains(&at) {
            player.go(from);
        }
        player.pause(false);
    }

    fn scrub(&self, at: f64) {
        let mut open = self.open.borrow_mut();
        let Some(open) = &mut *open else { return };
        let mut player = self.player.borrow_mut();
        if !open.scrubbing {
            (open.scrubbing, open.resume) = (true, player.is_playing());
            player.pause(true);
        }
        player.go(at);
        self.app.set_at(at as f32);
    }

    fn settle(&self) {
        let Some(open) = &mut *self.open.borrow_mut() else { return };
        if std::mem::take(&mut open.scrubbing) && std::mem::take(&mut open.resume) {
            self.player.borrow().pause(false);
        }
    }

    /// For tests: what the player says about itself.
    #[cfg(feature = "drive")]
    pub fn player_facts(&self) -> String {
        let player = self.player.borrow();
        let mpv = player.mpv();
        let number = |name: &str| mpv.number(name).map_or("-".to_string(), |value| format!("{value:.0}"));
        format!("hwdec={} fps={} dropped={} late={} decoder-dropped={}", mpv.text("hwdec-current").unwrap_or_default(), number("estimated-vf-fps"), number("frame-drop-count"), number("vo-delayed-frame-count"), number("decoder-frame-drop-count"))
    }

    fn tick(self: &Rc<Self>) {
        #[cfg(feature = "drive")]
        let began = Instant::now();
        #[cfg(feature = "drive")]
        let _timed = Timed(began);
        let open = self.open.borrow();
        let Some(open) = &*open else { return };
        let mut player = self.player.borrow_mut();
        let (at, playing) = (player.at(), player.is_playing());
        // While it plays, the time comes with the pictures: the window is
        // drawn once for both.
        if !playing || self.pictured.get().elapsed() > NO_PICTURE {
            self.show_moment(open, at);
        }
        self.app.set_playing(playing);
        if player.is_empty() && open.since.elapsed() > PATIENCE && self.app.get_trouble().is_empty() {
            self.app.set_trouble("This video cannot be played".into());
        }
        let scale = self.app.window().scale_factor();
        let (width, height) = ((self.app.get_screen_width() * scale) as f64, (self.app.get_screen_height() * scale) as f64);
        let shape = player.shape().unwrap_or(16.0 / 9.0);
        self.app.set_shape(shape as f32);
        let size = (width.min(height * shape).round() as u32, height.min(width / shape).round() as u32);
        if self.size.replace(size) != size {
            self.app.window().request_redraw();
        }
    }

    /// The video has a new picture: draws it, and the time that belongs to it.
    fn pictured(&self) {
        self.pictured.set(Instant::now());
        self.app.window().request_redraw();
        if let Some(open) = &*self.open.borrow() {
            let at = self.player.borrow_mut().at();
            self.show_moment(open, at);
        }
    }

    fn show_moment(&self, open: &Open, at: Option<f64>) {
        if let Some(at) = at {
            let at = at.clamp(0.0, open.info.secs);
            self.app.set_at(at as f32);
            self.app.set_clock(strip::tenths(at).into());
        }
    }

    fn view(&self) -> View {
        View { from: self.app.get_view_from() as f64, to: self.app.get_view_to() as f64, width: self.app.get_strip_width(), scale: self.app.window().scale_factor() }
    }

    fn draw_strip(&self) {
        let open = self.open.borrow();
        let Some(open) = &*open else { return };
        let view = self.view();
        self.app.set_frames(strip::frames(view, open.info.secs, &open.sheet, &open.closer));
        let (loudness, mutes) = (&open.info.loudness, self.mutes());
        let [grey, pink] = strip::curves(view, loudness, &open.volumes, &mutes, self.accent.main);
        if self.app.get_muting() {
            let lanes = (0..loudness.len().min(open.volumes.len())).map(|track| strip::lane(view, loudness, &open.volumes, &mutes, track));
            if self.lanes.row_count() == lanes.len() {
                // A new lane would let go of what the mouse holds.
                lanes.enumerate().for_each(|(track, lane)| self.lanes.set_row_data(track, lane));
            } else {
                self.lanes.set_vec(lanes.collect::<Vec<_>>());
            }
        }
        self.app.set_loud(grey);
        self.app.set_loud_picked(pink);
        self.app.set_marks(model(strip::marks(view).into_iter().map(|(text, place)| Mark { text: text.into(), place: place as f32 }).collect()));
        let missing = view.missing(open.info.secs, &open.closer);
        if !missing.is_empty() {
            self.loader.closer(&open.clip, missing);
        }
    }

    fn show_part(&self) {
        let open = self.open.borrow();
        let Some(open) = &*open else { return };
        let (from, to) = self.part();
        let (part, secs) = (to - from, open.info.secs);
        let whole = part > secs - 0.05;
        let bytes = (open.clip.bytes as f64 * part / secs) as u64;
        let length = if part < 60.0 { format!("{part:.1} s") } else { library::length(part) };
        let app = &self.app;
        if !self.look().is_plain() {
            // It is encoded again, and nobody knows how large it becomes.
            app.set_clip_text(if whole { "Clip everything".into() } else { format!("Clip {length}").into() });
            app.set_replace_text("Replace original".into());
        } else {
        app.set_clip_text(if whole { format!("Clip everything, {}", library::size(open.clip.bytes)) } else { format!("Clip {length}, {}", library::size(bytes)) }.into());
        app.set_replace_text(if whole { "Replace original".into() } else { format!("Replace original, frees {}", library::size(open.clip.bytes.saturating_sub(bytes))).into() });
        }
        app.set_chosen(length.into());
        app.set_small_fits(part <= SMALL_SECS + 0.05);
        app.set_small_note(if part <= GOOD_SECS + 0.05 { "Under 10 MB" } else if part <= SMALL_SECS + 0.05 { "Under 10 MB, but blurry" } else { "Too long, 2:30 at most" }.into());
        self.player.borrow().repeat(from, to.min(secs - 0.05));
    }

    fn set_volume(&self, track: usize, volume: f32) {
        if let Some(open) = &mut *self.open.borrow_mut() {
            open.volumes[track] = volume;
            if let Some(row) = open.tracks.row_data(track) {
                open.tracks.set_row_data(track, Track { volume, ..row });
            }
            self.player.borrow_mut().set_volume(track, volume);
        }
        self.draw_strip();
    }

    /// Where single tracks are silent.
    fn mutes(&self) -> Vec<Mute> {
        if !self.app.get_muting() {
            return Vec::new();
        }
        self.mutes.iter().map(|mute| Mute { track: mute.track as usize, from: mute.from.into(), to: mute.to.into() }).collect()
    }

    fn show_mutes(&self) {
        self.player.borrow_mut().mute(self.mutes());
        self.draw_strip();
    }

    /// What is changed in the picture.
    fn look(&self) -> Look {
        let app = &self.app;
        let area = |spot: Spot| Area { x: spot.x.into(), y: spot.y.into(), w: spot.w.into(), h: spot.h.into() };
        let side = [None, Some(1080), Some(720)][app.get_size().clamp(0, 2) as usize];
        let crop = app.get_cropping().then(|| area(app.get_crop()));
        let mark = || {
            let pixels = app.get_mark_image().to_rgba8()?;
            Some(look::Mark { width: pixels.width(), height: pixels.height(), rgba: pixels.as_bytes().to_vec() })
        };
        Look {
            blurs: self.blurs.iter().map(area).collect(),
            side: side.filter(|side| crop.is_some() || (*side as i32) < app.get_lines()),
            crop,
            mark: app.get_watermark().then(mark).flatten(),
        }
    }

    fn add_blur(&self) {
        // Each a little lower, so that none hides another.
        let step = (self.blurs.row_count() % 6) as f32 * 0.06;
        self.blurs.push(Spot { x: 0.38 + step, y: 0.4 + step, w: 0.24, h: 0.1 });
        self.show_blurs();
    }

    fn show_blurs(&self) {
        let blurs = self.look().blurs;
        self.player.borrow_mut().blur(&blurs);
        self.show_part();
    }

    // What becomes of it.

    fn cut(self: &Rc<Self>, size_mb: Option<u32>) {
        if self.app.get_busy() || self.leave_if_gone() {
            return;
        }
        let Some((path, volumes)) = self.open.borrow().as_ref().map(|open| (open.clip.path.clone(), open.volumes.clone())) else { return };
        let (from, to) = self.part();
        let (replace, look, mutes) = (size_mb.is_none() && self.app.get_replace(), self.look(), self.mutes());
        if replace {
            // Windows replaces no file that is open.
            self.leave();
        }
        self.app.set_busy(true);
        self.say(if size_mb.is_some() { "Making a small copy" } else { "Clipping" }, None);
        self.toast.stop();
        std::thread::spawn(move || {
            let cut = Cut { from, to, volumes, mutes, size_mb, replace, look };
            let encoder = Config::load().unwrap_or_default().compress_encoder;
            let made = Source::read(&path).and_then(|source| source.cut(&cut, encoder, false, &NEVER));
            on_window(move |state| state.made(made, &path, &cut));
        });
    }

    fn made(self: &Rc<Self>, made: Result<PathBuf, String>, video: &Path, cut: &Cut) {
        self.app.set_busy(false);
        let path = match made {
            Ok(path) => path,
            Err(e) => {
                eprintln!("renver-clips: {e}");
                // The same words in the messages of Linux and of Windows' FFmpeg.
                if e.contains("No space left on device") || e.contains("os error 112") {
                    return self.say("The drive is full. Nothing was changed", None);
                }
                let mut e = e;
                if let Some(first) = e.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                return self.say(&e, None);
            }
        };
        self.scan();
        if cut.size_mb.is_some() {
            match system::copy(&path) {
                Ok(copied) => {
                    *self.copied.borrow_mut() = Some(copied);
                    self.say("Ready to paste into Discord", Some(Action::Show(path)));
                }
                Err(_) => self.say("Small copy saved", Some(Action::Show(path))),
            }
        } else if cut.replace && path == video {
            self.say("Original replaced", Some(Action::Show(path)));
        } else {
            self.say("Clip saved", Some(Action::Show(path)));
        }
    }

    fn delete(self: &Rc<Self>) {
        let Some(path) = self.open.borrow().as_ref().map(|open| open.clip.path.clone()) else { return };
        self.empty_trash();
        *self.deleted.borrow_mut() = Some(path);
        self.leave();
        self.say("Clip deleted", Some(Action::Undo));
    }

    /// Moves what was deleted to the trash, now that nobody undoes it.
    fn empty_trash(&self) {
        let Some(path) = self.deleted.borrow_mut().take() else { return };
        match system::to_trash(&path) {
            Ok(()) => {
                if self.choices.borrow_mut().favorites.remove(&path) {
                    self.keep_choices();
                }
            }
            Err(e) => {
                self.say(&format!("Not deleted: {e}"), None);
                self.scan();
            }
        }
    }

    fn say(&self, text: &str, action: Option<Action>) {
        // Another message ends the time for an undo.
        if !matches!(action, Some(Action::Undo)) && self.deleted.borrow().is_some() {
            self.empty_trash();
        }
        self.app.set_toast(text.into());
        self.app.set_toast_action(match &action {
            Some(Action::Undo) => "Undo".into(),
            Some(Action::Show(_)) => "Show in folder".into(),
            None => SharedString::new(),
        });
        *self.action.borrow_mut() = action;
        self.toast.start(TimerMode::SingleShot, TOAST, || on_window(|state| state.hush()));
    }

    fn hush(&self) {
        self.toast.stop();
        self.app.set_toast(SharedString::new());
        *self.action.borrow_mut() = None;
        self.empty_trash();
    }

    fn act(&self) {
        let action = self.action.borrow_mut().take();
        match action {
            Some(Action::Undo) => {
                self.deleted.borrow_mut().take();
                self.scan();
            }
            Some(Action::Show(path)) => system::show(&path),
            None => {}
        }
        self.hush();
    }
}
