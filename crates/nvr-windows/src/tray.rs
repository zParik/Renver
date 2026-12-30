//! The icon beside the clock, its menu, the hotkeys, the sounds and the
//! notifications. All of it lives on one thread, that of a hidden window.
//!
//! Windows can call `procedure` again while a call in it waits, for example
//! while the menu is open. So `App` holds no borrow during such a call.

use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_NONE, NIIF_NOSOUND, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETFOCUS, NIM_SETVERSION,
    NIN_BALLOONUSERCLICK, NIN_SELECT, NINF_KEY, NOTIFY_ICON_DATA_FLAGS, NOTIFY_ICON_INFOTIP_FLAGS, NOTIFY_ICON_MESSAGE, NOTIFYICON_VERSION_4,
    NOTIFYICONDATAW, NOTIFYICONDATAW_0, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Owned, PCWSTR, w};

use crate::compress;
use crate::config::Config;
use crate::front::{self, Program, Watch};
use crate::hotkeys::{Action, Clip};
use crate::keys::Combo;
use crate::menu::{self, Choice, Entry};
use crate::overlay::{self, Handle};
use crate::session::{Event, State, Ui};
use crate::{log, paths, report, settings, shell};
use nvr_core::said::Said;

/// The page for a new report on GitHub, the same as in the Linux version.
pub(crate) const BUG: &str = "https://github.com/zParik/Renver/issues/new";

static SAVED: &[u8] = include_bytes!("../assets/saved.wav");
static FAILED: &[u8] = include_bytes!("../assets/failed.wav");
/// How long the longer sound is. Windows cuts it off when Renver ends.
const SOUND: Duration = Duration::from_millis(400);

/// Presses of the key for a clip within this time are one. Each clip would hold the
/// same seconds and take the same space.
const ONE_PRESS: Duration = Duration::from_secs(1);
/// How long Windows lets a program finish when the user logs off.
const LOG_OFF: Duration = Duration::from_secs(4);

/// There is news in the channel.
const NEWS: u32 = WM_APP;
/// Something happened at the icon.
const ICON: u32 = WM_APP + 1;
/// Enter or space on the icon.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
/// What to do when nothing records any more.
const START_AGAIN: &str = "Renver stopped after a fault. Quit it from its menu and start it again";
/// The timer that adds the icon again.
const RETRY: usize = 1;

/// The class of the window.
pub const CLASS: PCWSTR = w!("RenverTray");

/// What other threads have to say.
enum News {
    Saved(PathBuf, Option<String>),
    Failed(String),
    Tell(String),
    State(State),
    Keys([Option<Combo>; Action::COUNT]),
    /// The session is over.
    Ended,
}

/// Brings news to the window without waiting for it.
#[derive(Clone)]
struct Link {
    window: isize,
    news: Sender<News>,
}

impl Link {
    fn send(&self, news: News) {
        let _ = self.news.send(news);
        // Should the queue of the window be full, the next message brings this
        // one along.
        // SAFETY: Windows answers the handle of a closed window with an error.
        let _ = unsafe { PostMessageW(Some(HWND(self.window as *mut c_void)), NEWS, WPARAM(0), LPARAM(0)) };
    }
}

impl Ui for Link {
    fn saved(&self, path: &Path, note: Option<&str>) {
        self.send(News::Saved(path.to_path_buf(), note.map(str::to_string)));
    }

    fn failed(&self, reason: &str) {
        self.send(News::Failed(reason.to_string()));
    }

    fn tell(&self, text: &str) {
        self.send(News::Tell(text.to_string()));
    }

    fn state(&self, state: &State) {
        self.send(News::State(state.clone()));
    }

    fn keys(&self, keys: [Option<Combo>; Action::COUNT]) {
        self.send(News::Keys(keys));
    }
}

/// A notification. A click on it shows `clip`.
#[derive(Debug, Clone, PartialEq)]
struct Notice {
    title: String,
    text: String,
    flags: NOTIFY_ICON_INFOTIP_FLAGS,
    clip: Option<PathBuf>,
}

/// What the window knows. It is only used on its thread.
struct App {
    window: HWND,
    link: Link,
    news: Receiver<News>,
    events: Sender<Event>,
    watch: Watch,
    state: RefCell<State>,
    icon: RefCell<Option<Owned<HICON>>>,
    /// What a click on the last notification shows.
    clip: RefCell<Option<PathBuf>>,
    /// The last notification, if there was no icon to show it at.
    unshown: RefCell<Option<Notice>>,
    /// The last press that counted, for the clips in the order of `Action::ALL`.
    last_press: Cell<[Option<Instant>; Action::COUNT]>,
    last_sound: Cell<Option<Instant>>,
    menu_open: Cell<bool>,
    /// The hotkeys as the config file has them, in the order of `Action::ALL`,
    /// and which of them belong to another program.
    keys: RefCell<[Option<Combo>; Action::COUNT]>,
    taken: Cell<[bool; Action::COUNT]>,
    /// The settings panel, from when it was first opened.
    panel: RefCell<Option<Handle>>,
    quitting: Cell<bool>,
    /// The session is over. Something else may still hold its end of `events`.
    ended: Cell<bool>,
    /// What Explorer sends when it has started again.
    taskbar_created: u32,
}

thread_local! {
    static APP: OnceCell<Rc<App>> = const { OnceCell::new() };
}

/// Shows the icon and runs `session` beside it until the player quits. Called
/// once, on the main thread.
pub fn run(session: impl FnOnce(Receiver<Event>, Arc<dyn Ui>) + Send + 'static) -> Result<(), String> {
    let (events, wishes) = mpsc::channel();
    let app = Rc::new(App::new(events)?);
    let link = app.link.clone();
    let _ = APP.with(|slot| slot.set(app.clone()));
    app.load_icon();
    app.add_icon();

    let run = move || {
        // The panic itself is in the log.
        let _ = catch_unwind(AssertUnwindSafe(|| session(wishes, Arc::new(link.clone()))));
        link.send(News::Ended);
    };
    std::thread::Builder::new().name("session".to_string()).spawn(run).map_err(|error| format!("cannot start a thread: {error}"))?;

    let mut message = MSG::default();
    // SAFETY: the message is a live variable, and the window is of this thread.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    app.notify_icon(NIM_DELETE, &app.data(NOTIFY_ICON_DATA_FLAGS(0)));
    if let Some(left) = app.last_sound.get().and_then(|at| SOUND.checked_sub(at.elapsed())) {
        std::thread::sleep(left);
    }
    Ok(())
}

fn create_window() -> windows::core::Result<HWND> {
    // SAFETY: the texts end with a zero, and the procedure lives as long as
    // Renver. The window is not one for messages only, because Explorer does not
    // tell those that it has started again.
    unsafe {
        let module = GetModuleHandleW(None)?;
        let class = WNDCLASSW { lpfnWndProc: Some(procedure), hInstance: module.into(), lpszClassName: CLASS, ..Default::default() };
        RegisterClassW(&class);
        CreateWindowExW(WS_EX_TOOLWINDOW, CLASS, w!("Renver"), WS_POPUP, 0, 0, 0, 0, None, None, Some(module.into()), None)
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // Without it the window is only being made.
    if let Some(app) = APP.with(|slot| slot.get().cloned())
        && app.handle(message, wparam, lparam)
    {
        return LRESULT(0);
    }
    // SAFETY: passes on what Windows gave.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

impl App {
    /// With a window of its own, and without an icon yet.
    fn new(events: Sender<Event>) -> Result<Self, String> {
        let window = create_window().map_err(|error| format!("cannot make a window: {error}"))?;
        let (sender, news) = mpsc::channel();
        Ok(Self {
            window,
            link: Link { window: window.0 as isize, news: sender },
            news,
            events,
            watch: Watch::start(),
            state: RefCell::new(State { text: "Starting".to_string(), clips: paths::clips(&Config::default()), ..State::default() }),
            icon: RefCell::default(),
            clip: RefCell::default(),
            unshown: RefCell::default(),
            last_press: Cell::default(),
            last_sound: Cell::default(),
            menu_open: Cell::default(),
            keys: RefCell::default(),
            taken: Cell::default(),
            panel: RefCell::default(),
            quitting: Cell::default(),
            ended: Cell::default(),
            // SAFETY: the name ends with a zero.
            taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        })
    }

    /// Whether the message needs no other answer.
    fn handle(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
        match message {
            NEWS => self.news.try_iter().for_each(|news| self.hear(news)),
            WM_HOTKEY => {
                if let Some(action) = Action::ALL.into_iter().find(|action| hotkey_id(*action) == wparam.0 as i32) {
                    self.pressed(action);
                }
            }
            // With version 4 of the icon the event is in the lower half, and
            // the place on the screen in the other argument.
            ICON => match lparam.0 as u32 & 0xffff {
                WM_CONTEXTMENU | NIN_SELECT | NIN_KEYSELECT => {
                    self.open_menu(POINT { x: i32::from(wparam.0 as u16 as i16), y: i32::from((wparam.0 >> 16) as u16 as i16) });
                }
                NIN_BALLOONUSERCLICK => {
                    let clip = self.clip.borrow().clone();
                    if let Some(clip) = clip {
                        self.aside(move || shell::select(&clip));
                    }
                }
                _ => {}
            },
            WM_TIMER if wparam.0 == RETRY => self.add_icon(),
            WM_DPICHANGED | WM_DISPLAYCHANGE => {
                self.load_icon();
                return false;
            }
            WM_CLOSE => drop(self.quit()),
            WM_ENDSESSION if wparam.0 != 0 => {
                // Windows ends Renver when this returns.
                if self.quit() {
                    let until = Instant::now() + LOG_OFF;
                    while let Ok(news) = self.news.recv_timeout(until.saturating_duration_since(Instant::now())) {
                        if matches!(news, News::Ended) {
                            break;
                        }
                    }
                }
                // Should Windows let Renver live, it must not stay without a
                // session.
                // SAFETY: ends the loop of this thread.
                unsafe { PostQuitMessage(0) };
            }
            _ if message == self.taskbar_created => {
                self.load_icon();
                self.add_icon();
            }
            _ => return false,
        }
        true
    }

    fn pressed(&self, action: Action) {
        // Windows gives these keys to nobody else, so the panel cannot see them
        // when the player presses them as the new ones.
        if let Some(panel) = self.panel.borrow().as_ref().filter(|panel| panel.takes_keys())
            && let Some(keys) = self.keys.borrow()[action as usize].clone()
        {
            return panel.press(keys);
        }
        match action {
            Action::Save | Action::SaveShort | Action::SaveMedium => {
                let mut last = self.last_press.get();
                if let Some(clip) = action.clip()
                    && counts(&mut last[action as usize], Instant::now())
                {
                    self.send(Event::Save(clip));
                }
                self.last_press.set(last);
            }
            Action::Overlay => self.switch_panel(),
            Action::Record => self.send(Event::Film),
            Action::Screenshot => self.send(Event::Screenshot),
        }
    }

    /// Opens the settings panel, or closes the open one.
    fn switch_panel(&self) {
        if let Some(panel) = self.panel.borrow().as_ref().filter(|panel| panel.is_open()) {
            return panel.close();
        }
        if self.quitting.get() {
            return;
        }
        if self.ended.get() {
            return self.notify("Renver", &sentence(START_AGAIN), NIIF_NONE, None);
        }
        // SAFETY: takes nothing.
        let foreground = unsafe { GetForegroundWindow() };
        let from_tray = self.menu_open.get() || foreground == self.window;
        if self.menu_open.get() {
            // SAFETY: closes the menu of this thread.
            let _ = unsafe { EndMenu() };
        }
        let (over, front) = below(from_tray, foreground.0 as isize, self.watch.last());
        let link = self.link.clone();
        match overlay::open(over, front, self.state.borrow().clone(), self.taken.get(), self.events.clone(), move |error| link.tell(&error)) {
            Ok(panel) => drop(self.panel.replace(Some(panel))),
            Err(error) => {
                log!("the panel did not open: {error}");
                self.notify("Renver", &format!("The settings panel did not open: {error}"), NIIF_NONE, None);
            }
        }
    }

    /// Tells the panel something, if it is open.
    fn to_panel(&self, tell: impl FnOnce(&Handle)) {
        if let Some(panel) = self.panel.borrow().as_ref().filter(|panel| panel.is_open()) {
            tell(panel);
        }
    }

    fn hear(&self, news: News) {
        match news {
            News::Saved(path, note) => {
                self.play(SAVED);
                let file = path.file_name().unwrap_or_default().to_string_lossy();
                let text = note.as_ref().map_or_else(|| file.to_string(), |note| format!("{file}\n{}", sentence(note)));
                let title = if path.extension().is_some_and(|kind| kind == "png") { "Screenshot saved" } else { "Clip saved" };
                self.notify(title, &text, NIIF_NOSOUND, Some(path.clone()));
                self.to_panel(|panel| panel.note(&said_of(&file, note.is_some()).english(), false));
            }
            News::Failed(reason) => {
                self.play(FAILED);
                self.notify("Clip not saved", &sentence(&reason), NIIF_NOSOUND, None);
                self.to_panel(|panel| panel.note(&sentence(&reason), true));
            }
            News::Tell(text) => {
                self.notify("Renver", &text, NIIF_NONE, None);
                self.to_panel(|panel| panel.note(&text, !text.starts_with(compress::SAVED)));
            }
            News::State(state) => {
                self.to_panel(|panel| panel.state(&state));
                self.state.replace(state);
                self.notify_icon(NIM_MODIFY, &self.data(NIF_TIP | NIF_SHOWTIP));
            }
            News::Keys(keys) => {
                self.set_keys(keys);
                self.to_panel(|panel| panel.taken(self.taken.get()));
            }
            // SAFETY: ends the loop of this thread.
            News::Ended if self.quitting.get() => unsafe { PostQuitMessage(0) },
            News::Ended => {
                self.ended.set(true);
                log!("the session ended by itself");
                self.to_panel(Handle::close);
                let clips = self.state.borrow().clips.clone();
                self.hear(News::State(State { text: "Stopped by a fault. Please start Renver again".to_string(), clips, ..State::default() }));
                let text = "Something went wrong. Quit Renver from its menu and start it again. \"Create report\" collects what is needed to find out why.";
                self.notify("Renver stopped", text, NIIF_NONE, None);
            }
        }
    }

    /// Tells the session something. After a fault there is none, but every press
    /// of the save key gets an answer.
    fn send(&self, event: Event) {
        if (self.ended.get() || self.events.send(event).is_err()) && !self.quitting.get() {
            self.link.failed(START_AGAIN);
        }
    }

    /// Ends the session, and Renver after it. Whether there is one to wait for.
    fn quit(&self) -> bool {
        // The icon stays until the session has written a clip that is on its
        // way.
        if self.quitting.replace(true) {
            return !self.ended.get();
        }
        self.to_panel(Handle::close);
        let waits = !self.ended.get() && self.events.send(Event::Quit).is_ok();
        if !waits {
            // SAFETY: ends the loop of this thread.
            unsafe { PostQuitMessage(0) };
        }
        waits
    }

    /// Gives these hotkeys to Renver in place of the ones it had.
    fn set_keys(&self, keys: [Option<Combo>; Action::COUNT]) {
        let before = self.keys.replace(keys.clone());
        let changed = || Action::ALL.into_iter().filter(|action| before[*action as usize] != keys[*action as usize]);
        // Both first, because one may take over the keys of the other.
        for action in changed() {
            // SAFETY: the window is of this thread. There may be no such key yet.
            let _ = unsafe { UnregisterHotKey(Some(self.window), hotkey_id(action)) };
        }
        let mut taken = self.taken.get();
        for action in changed() {
            taken[action as usize] = keys[action as usize].as_ref().is_some_and(|key| !self.register(action, key));
        }
        self.taken.set(taken);
    }

    /// Whether Windows gave Renver the hotkey.
    fn register(&self, action: Action, key: &Combo) -> bool {
        let mods = [(key.mods.ctrl, MOD_CONTROL), (key.mods.alt, MOD_ALT), (key.mods.shift, MOD_SHIFT), (key.mods.logo, MOD_WIN)];
        let mods = mods.into_iter().filter(|(held, _)| *held).fold(MOD_NOREPEAT, |all, (_, one)| HOT_KEY_MODIFIERS(all.0 | one.0));
        // SAFETY: the window is of this thread.
        let given = unsafe { RegisterHotKey(Some(self.window), hotkey_id(action), mods, key.virtual_key()) };
        if let Err(error) = &given {
            log!("{key} cannot be used: {error}");
            self.notify("Renver", &key_taken(action, key), NIIF_NONE, None);
        }
        given.is_ok()
    }

    fn open_menu(&self, at: POINT) {
        if self.quitting.get() || self.menu_open.replace(true) {
            return;
        }
        let front = self.watch.last();
        // The state can change while the menu is open. What is picked is what
        // the player saw.
        let state = self.state.borrow().clone();
        let entries = menu::entries(&state, front.as_ref().map(|program| &*program.exe), front::name);
        let picked = self.track(&entries, at).unwrap_or_else(|error| {
            log!("the menu did not open: {error}");
            None
        });
        self.menu_open.set(false);
        match picked {
            Some(choice) => self.choose(choice),
            // The panel has closed the menu, and gets the keyboard.
            None if self.panel.borrow().as_ref().is_some_and(Handle::is_open) => {}
            // The keyboard goes back to where it was in the taskbar.
            None => drop(self.notify_icon(NIM_SETFOCUS, &self.data(NOTIFY_ICON_DATA_FLAGS(0)))),
        }
    }

    fn track(&self, entries: &[Entry], at: POINT) -> windows::core::Result<Option<Choice>> {
        // SAFETY: the menu is destroyed when dropped, after it has closed. The
        // texts outlive the calls, and Windows copies them.
        let picked = unsafe {
            let menu = Owned::new(CreatePopupMenu()?);
            for (index, entry) in entries.iter().enumerate() {
                match entry {
                    Entry::Line => AppendMenuW(*menu, MF_SEPARATOR, 0, None)?,
                    Entry::Grey(text) => AppendMenuW(*menu, MF_STRING | MF_GRAYED, 0, &HSTRING::from(text))?,
                    Entry::Item { text, .. } => {
                        // From 1, because 0 means that nothing was picked.
                        AppendMenuW(*menu, MF_STRING, index + 1, &HSTRING::from(text))?;
                    }
                }
            }
            // Without the focus the menu stays open when the player clicks
            // somewhere else, and without a message after it, it may close at
            // once the next time.
            let _ = SetForegroundWindow(self.window);
            let side = if GetSystemMetrics(SM_MENUDROPALIGNMENT) == 0 { TPM_LEFTALIGN } else { TPM_RIGHTALIGN };
            let picked = TrackPopupMenuEx(*menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | side).0, at.x, at.y, self.window, None);
            let _ = PostMessageW(Some(self.window), WM_NULL, WPARAM(0), LPARAM(0));
            picked.0 as usize
        };
        Ok(match picked.checked_sub(1).and_then(|index| entries.get(index)) {
            Some(Entry::Item { choice, .. }) => Some(choice.clone()),
            _ => None,
        })
    }

    fn choose(&self, choice: Choice) {
        let clips = self.state.borrow().clips.clone();
        match choice {
            Choice::Save => self.send(Event::Save(Clip::Whole)),
            Choice::Film => self.send(Event::Film),
            Choice::Record(exe) => self.send(Event::RecordUntilClosed(exe)),
            Choice::Stop => self.send(Event::StopCapturing),
            Choice::Autodetect(exe, on) => self.send(Event::Autodetect(exe, on)),
            Choice::Clips => self.aside(move || shell::open_folder(&clips)),
            Choice::Config => self.aside(|| {
                let path = Config::path();
                settings::create(&path)?;
                shell::edit(&path)
            }),
            Choice::Log => self.aside(|| shell::edit(&log::path())),
            Choice::Report => self.aside(move || {
                let path = report::create(&clips)?;
                log!("a report was written");
                shell::select(&path)
            }),
            Choice::Bug => self.aside(|| shell::open(BUG)),
            Choice::Quit => drop(self.quit()),
        }
    }

    /// Does something that can take a while, and tells the player if it fails.
    fn aside(&self, work: impl FnOnce() -> Result<(), String> + Send + 'static) {
        let link = self.link.clone();
        let work = move || {
            if let Err(error) = work() {
                log!("a choice from the menu failed: {error}");
                link.tell(&format!("That did not work. {}", sentence(&error)));
            }
        };
        if let Err(error) = std::thread::Builder::new().name("shell".to_string()).spawn(work) {
            log!("cannot start a thread: {error}");
        }
    }

    fn play(&self, sound: &'static [u8]) {
        // SAFETY: the sound is a whole WAV file and never goes away.
        let played = unsafe { PlaySoundW(PCWSTR(sound.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
        if played.as_bool() {
            self.last_sound.set(Some(Instant::now()));
        } else {
            log!("Windows did not play the sound");
        }
    }

    fn notify(&self, title: &str, text: &str, flags: NOTIFY_ICON_INFOTIP_FLAGS, clip: Option<PathBuf>) {
        self.show(Notice { title: title.to_string(), text: text.to_string(), flags, clip });
    }

    /// Shows a notification, or keeps it until there is an icon.
    fn show(&self, notice: Notice) {
        let mut data = self.data(NIF_INFO);
        fill(&mut data.szInfoTitle, &notice.title);
        fill(&mut data.szInfo, &notice.text);
        data.dwInfoFlags = notice.flags;
        if self.notify_icon(NIM_MODIFY, &data) {
            self.clip.replace(notice.clip);
            self.unshown.replace(None);
        } else {
            log!("not shown yet: {}. {}", notice.title, notice.text);
            self.unshown.replace(Some(notice));
        }
    }

    /// The icon in the size that the taskbar uses now.
    fn load_icon(&self) {
        // SAFETY: the texts end with a zero, and Windows answers a taskbar that
        // is not there with an error. The icon is destroyed when dropped.
        let icon = unsafe {
            let taskbar = FindWindowW(w!("Shell_TrayWnd"), None).map_or(0, |taskbar| GetDpiForWindow(taskbar));
            let dpi = if taskbar == 0 { GetDpiForSystem() } else { taskbar };
            let size = |metric| GetSystemMetricsForDpi(metric, dpi);
            let module = GetModuleHandleW(None).unwrap_or_default();
            // The number that `build.rs` gives it.
            LoadImageW(Some(module.into()), PCWSTR(std::ptr::without_provenance(1)), IMAGE_ICON, size(SM_CXSMICON), size(SM_CYSMICON), LR_DEFAULTCOLOR)
                .map(|icon| Owned::new(HICON(icon.0)))
        };
        match icon {
            Ok(icon) => {
                let old = self.icon.replace(Some(icon));
                self.notify_icon(NIM_MODIFY, &self.data(NIF_ICON));
                // Only now, because the taskbar showed it until here.
                drop(old);
            }
            Err(error) => log!("the icon was not found: {error}"),
        }
    }

    /// Puts the icon beside the clock, also when Explorer has forgotten it.
    fn add_icon(&self) {
        let data = self.data(NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP);
        // When Explorer is busy, adding can fail although the icon is there.
        let shown = self.notify_icon(NIM_ADD, &data) || self.notify_icon(NIM_MODIFY, &data);
        if shown {
            self.notify_icon(NIM_SETVERSION, &data);
            if let Some(notice) = self.unshown.take() {
                self.show(notice);
            }
        }
        // SAFETY: the window is of this thread.
        unsafe {
            if shown {
                let _ = KillTimer(Some(self.window), RETRY);
            } else {
                SetTimer(Some(self.window), RETRY, 2000, None);
            }
        }
    }

    /// What Windows wants to know about the icon. `flags` say what of it counts.
    fn data(&self, flags: NOTIFY_ICON_DATA_FLAGS) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            uFlags: flags,
            uCallbackMessage: ICON,
            hIcon: self.icon.borrow().as_ref().map(|icon| **icon).unwrap_or_default(),
            Anonymous: NOTIFYICONDATAW_0 { uVersion: NOTIFYICON_VERSION_4 },
            ..Default::default()
        };
        fill(&mut data.szTip, &format!("Renver: {}", self.state.borrow().text));
        data
    }

    fn notify_icon(&self, what: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
        // SAFETY: the struct says how large it is.
        unsafe { Shell_NotifyIconW(what, data) }.as_bool()
    }
}

/// Whether a press of the key for a clip counts. `last` is the one that did.
fn counts(last: &mut Option<Instant>, now: Instant) -> bool {
    let first = last.is_none_or(|last| now.saturating_duration_since(last) >= ONE_PRESS);
    if first {
        *last = Some(now);
    }
    first
}

/// The window that the panel opens over, and the program there. `from_tray`
/// tells that `foreground` is only Renver's own window or its menu.
fn below(from_tray: bool, foreground: isize, last: Option<Program>) -> (isize, Option<Program>) {
    if !from_tray {
        return (foreground, front::recordable(foreground));
    }
    // Closing the panel must not bring up what the player had put away.
    let is_shown = |window: &isize| {
        let window = HWND(*window as *mut c_void);
        // SAFETY: Windows answers the handle of a closed window with no.
        unsafe { IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() }
    };
    (last.as_ref().map(|program| program.window).filter(is_shown).unwrap_or_default(), last)
}

/// The number of a hotkey for Windows, which counts from 1.
fn hotkey_id(action: Action) -> i32 {
    action as i32 + 1
}

/// What to say when Windows does not give the key to Renver.
fn key_taken(action: Action, key: &Combo) -> String {
    let way_out = match action {
        Action::Save => "Set save_key in the config file, or save from the tray menu.",
        Action::Overlay => "Set overlay_key in the config file to open the settings panel.",
        Action::Record => "Set record_key in the config file, or record from the tray menu.",
        Action::SaveShort => "Set another key for short clips in the settings panel.",
        Action::SaveMedium => "Set another key for medium clips in the settings panel.",
        Action::Screenshot => "Set another key for screenshots in the settings panel.",
    };
    format!("{key} is used by another program. {way_out}")
}

/// Copies `text` into a field of fixed size that ends with a zero.
fn fill(field: &mut [u16], text: &str) {
    let room = field.len() - 1;
    let fits = text.encode_utf16().count() <= room;
    // One place is for the dots.
    let end = if fits { room } else { room - 1 };
    let mut at = 0;
    for c in text.chars() {
        if at + c.len_utf16() > end {
            break;
        }
        at += c.encode_utf16(&mut field[at..]).len();
    }
    if !fits {
        field[at] = '…' as u16;
        at += 1;
    }
    field[at] = 0;
}

/// What the panel says of a file that was saved. The only thing there is to
/// note about one is a game whose picture stands still.
fn said_of(file: &str, still: bool) -> Said {
    if still { Said::SavedStill(file.to_string()) } else { Said::Saved(file.to_string()) }
}

/// A reason as a sentence of its own.
pub(crate) fn sentence(reason: &str) -> String {
    let mut letters = reason.chars();
    let Some(first) = letters.next() else { return String::new() };
    let end = if reason.ends_with(['.', '!', '?', '…']) { "" } else { "." };
    first.to_uppercase().chain(letters).collect::<String>() + end
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::Shell::NIIF_NONE;
    use windows::Win32::UI::WindowsAndMessaging::{GetDesktopWindow, MSG, PM_REMOVE, PeekMessageW, WM_ENDSESSION, WM_HOTKEY, WM_QUIT};

    use super::{App, News, below, counts, fill, key_taken, said_of, sentence};
    use crate::front::Program;
    use crate::hotkeys::{Action, Clip};
    use crate::keys::Combo;
    use crate::overlay::Handle;
    use crate::session::{Event, State};
    use crate::video::hint;

    /// Whether the loop of this thread is told to end.
    fn told_to_end() -> bool {
        let mut message = MSG::default();
        // Windows holds the end back until every other message is taken.
        // SAFETY: the message is a live variable.
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            if message.message == WM_QUIT {
                return true;
            }
        }
        false
    }

    #[test]
    fn logging_off_does_not_wait_for_a_session_that_is_gone() {
        for heard in [false, true] {
            // Something still holds the other end of the channel at times.
            let (events, wishes) = mpsc::channel();
            let app = App::new(events).unwrap();
            let _wishes = heard.then_some(wishes);
            if heard {
                app.hear(News::Ended);
            }
            let start = Instant::now();
            assert!(app.handle(WM_ENDSESSION, WPARAM(1), LPARAM(0)));
            assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
            assert!(told_to_end());
        }
    }

    #[test]
    fn logging_off_waits_for_the_session_and_ends_renver() {
        let (events, wishes) = mpsc::channel();
        let app = App::new(events).unwrap();
        // Another program has called the logging off off.
        app.handle(WM_ENDSESSION, WPARAM(0), LPARAM(0));
        assert!(!told_to_end() && wishes.try_recv().is_err());

        let link = app.link.clone();
        let session = std::thread::spawn(move || {
            let asked = matches!(wishes.recv(), Ok(Event::Quit));
            std::thread::sleep(Duration::from_millis(300));
            link.send(News::Ended);
            asked
        });
        let start = Instant::now();
        app.handle(WM_ENDSESSION, WPARAM(1), LPARAM(0));
        assert!(start.elapsed() >= Duration::from_millis(300) && told_to_end());
        assert!(session.join().unwrap());
    }

    #[test]
    fn the_save_key_and_quit_work_after_the_session_is_gone() {
        for heard in [false, true] {
            let (events, wishes) = mpsc::channel();
            let app = App::new(events).unwrap();
            let _wishes = heard.then_some(wishes);
            if heard {
                app.hear(News::Ended);
            }
            app.send(Event::Save(Clip::Whole));
            assert!(matches!(app.news.try_recv(), Ok(News::Failed(reason)) if reason.contains("start it again")), "{heard}");
            app.quit();
            assert!(told_to_end(), "{heard}");
            // Not while Renver ends.
            app.send(Event::Save(Clip::Whole));
            assert!(app.news.try_recv().is_err());
        }
    }

    fn everything(mut heard: impl FnMut() -> Option<String>) -> Vec<String> {
        std::iter::from_fn(|| heard()).collect()
    }

    #[test]
    fn the_hotkeys_go_to_a_panel_that_waits_for_new_keys() {
        for waits in [true, false] {
            let (events, wishes) = mpsc::channel();
            let app = App::new(events).unwrap();
            app.keys.replace(["CTRL+F10", "CTRL+F9", "CTRL+F11", "", "", "CTRL+F8"].map(|key| Combo::parse(key).unwrap()));
            let (panel, heard) = Handle::idle(waits);
            app.panel.replace(Some(panel));
            app.handle(WM_HOTKEY, WPARAM(1), LPARAM(0));
            app.handle(WM_HOTKEY, WPARAM(2), LPARAM(0));
            if waits {
                assert_eq!(everything(heard), ["press CTRL+F10", "press CTRL+F9"]);
                assert!(wishes.try_recv().is_err());
            } else {
                // The second press of the panel key closes the panel.
                assert_eq!(everything(heard), ["close"]);
                assert!(matches!(wishes.try_recv(), Ok(Event::Save(Clip::Whole))));
            }
        }
    }

    #[test]
    fn an_open_panel_hears_what_the_player_is_told() {
        let app = App::new(mpsc::channel().0).unwrap();
        let (panel, heard) = Handle::idle(false);
        app.panel.replace(Some(panel));
        app.hear(News::State(State { text: "Under test".to_string(), ..State::default() }));
        app.hear(News::Tell("Paint is not running any more.".to_string()));
        app.hear(News::Tell("Small copy saved: a.mp4 (9.8 MB)".to_string()));
        app.hear(News::Ended);
        let expected = ["state Under test", "note Paint is not running any more. true", "note Small copy saved: a.mp4 (9.8 MB) false", "close"];
        assert_eq!(everything(heard)[..4], expected);
    }

    #[test]
    fn from_the_tray_the_panel_opens_over_the_program_last_in_front() {
        // SAFETY: takes nothing. The desktop is a window that is always shown.
        let desktop = unsafe { GetDesktopWindow() }.0 as isize;
        let paint = |window| Program { window, pid: 7, exe: r"C:\Tools\Paint.exe".into() };
        assert_eq!(below(true, 1, Some(paint(desktop))), (desktop, Some(paint(desktop))));
        assert_eq!(below(true, 1, None), (0, None));
        // A window that is hidden, like the one of the tray, stays that way.
        let hidden = App::new(mpsc::channel().0).unwrap().window.0 as isize;
        assert_eq!(below(true, 1, Some(paint(hidden))), (0, Some(paint(hidden))));
        // Otherwise only what is in front counts, here a window that is gone.
        assert_eq!(below(false, 1, Some(paint(desktop))), (1, None));
    }

    #[test]
    fn without_a_session_the_panel_key_says_so() {
        let app = App::new(mpsc::channel().0).unwrap();
        app.hear(News::Ended);
        app.unshown.replace(None);
        app.handle(WM_HOTKEY, WPARAM(2), LPARAM(0));
        assert!(app.panel.borrow().is_none());
        assert!(app.unshown.borrow().as_ref().is_some_and(|notice| notice.text.contains("start it again")));
    }

    #[test]
    fn the_last_notification_is_kept_until_there_is_an_icon() {
        let app = App::new(mpsc::channel().0).unwrap();
        app.notify("Renver", "first", NIIF_NONE, None);
        app.notify("Renver", "second", NIIF_NONE, Some("a.mp4".into()));
        let kept = app.unshown.borrow().clone().unwrap();
        assert_eq!((kept.text.as_str(), kept.clip), ("second", Some("a.mp4".into())));
    }

    #[test]
    fn presses_in_quick_succession_are_one() {
        let (mut last, start) = (None, Instant::now());
        let taken: Vec<u64> = (0..20).map(|press| press * 150).filter(|&at| counts(&mut last, start + Duration::from_millis(at))).collect();
        assert_eq!(taken, [0, 1050, 2100]);
        assert!(counts(&mut last, start + Duration::from_secs(4)));
    }

    #[test]
    fn each_key_does_what_it_is_for() {
        let (events, wishes) = mpsc::channel();
        let app = App::new(events).unwrap();
        let press = |action: Action| {
            app.handle(WM_HOTKEY, WPARAM(action as usize + 1), LPARAM(0));
            wishes.try_recv().ok()
        };
        assert!(matches!(press(Action::Save), Some(Event::Save(Clip::Whole))));
        // Another key right after it is no second press.
        assert!(matches!(press(Action::SaveShort), Some(Event::Save(Clip::Short))));
        assert!(matches!(press(Action::SaveMedium), Some(Event::Save(Clip::Medium))));
        assert!(press(Action::SaveShort).is_none());
        assert!(matches!(press(Action::Screenshot), Some(Event::Screenshot)) && matches!(press(Action::Screenshot), Some(Event::Screenshot)));
        assert!(matches!(press(Action::Record), Some(Event::Film)));
    }

    #[test]
    fn a_saved_screenshot_is_not_called_a_clip() {
        let app = App::new(mpsc::channel().0).unwrap();
        for (file, title) in [("a.png", "Screenshot saved"), ("a.mp4", "Clip saved")] {
            app.hear(News::Saved(file.into(), None));
            assert_eq!(app.unshown.borrow().as_ref().unwrap().title, title);
        }
    }

    #[test]
    fn a_taken_key_is_named_with_what_to_do() {
        let key = |text| Combo::parse(text).unwrap().unwrap();
        assert_eq!(key_taken(Action::Save, &key("ctrl + f10")), "CTRL+F10 is used by another program. Set save_key in the config file, or save from the tray menu.");
        assert_eq!(key_taken(Action::Overlay, &key("ALT+Z")), "ALT+Z is used by another program. Set overlay_key in the config file to open the settings panel.");
    }

    #[test]
    fn a_text_that_is_too_long_ends_with_dots_and_a_zero() {
        let filled = |text: &str| {
            let mut field = [7u16; 6];
            fill(&mut field, text);
            let end = field.iter().position(|&unit| unit == 0).unwrap();
            String::from_utf16(&field[..end]).unwrap()
        };
        assert_eq!(filled("12345"), "12345");
        assert_eq!(filled("123456"), "1234…");
        assert_eq!(filled(""), "");
        // No half of a character that takes two units.
        assert_eq!(filled("123😀56"), "123…");
    }

    #[test]
    fn the_panel_says_of_a_saved_file_what_the_notification_does() {
        assert_eq!(said_of("a.mp4", false).english(), "saved a.mp4");
        let notes = [(true, true), (true, false)].map(|(captured, fullscreen)| hint(captured, fullscreen));
        for note in notes.into_iter().flatten() {
            assert_eq!(said_of("a.mp4", true).english(), format!("saved a.mp4. {}", sentence(note)));
        }
        assert!(notes[0].is_some());
    }

    #[test]
    fn a_reason_becomes_a_sentence() {
        assert_eq!(sentence("no game is running"), "No game is running.");
        assert_eq!(sentence("disk full. Use borderless."), "Disk full. Use borderless.");
        assert_eq!(sentence("écran noir"), "Écran noir.");
        assert_eq!(sentence(""), "");
    }
}
