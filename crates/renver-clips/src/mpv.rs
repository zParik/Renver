//! The parts of libmpv that Clips needs. The library is opened while the
//! program runs, so that a build for Windows needs nothing of it.
//!
//! Nothing here waits for an answer of the player. The thread of the window
//! draws the video, and the player waits up to a fifth of a second for that
//! drawing. If that thread asked the player something meanwhile, both would
//! wait for each other that long. So the player is told things without an
//! answer, and a thread of its own listens to what it says.

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use libloading::Library;

#[cfg(windows)]
const FILES: [&str; 2] = ["libmpv-2.dll", "mpv-2.dll"];
#[cfg(not(windows))]
const FILES: [&str; 2] = ["libmpv.so.2", "libmpv.so"];

const FORMAT_STRING: c_int = 1;
const FORMAT_FLAG: c_int = 3;
const FORMAT_DOUBLE: c_int = 5;
const EVENT_SHUTDOWN: c_int = 1;
const EVENT_SET_REPLY: c_int = 4;
const EVENT_COMMAND_REPLY: c_int = 5;
const EVENT_END_FILE: c_int = 7;
const EVENT_PLAYBACK_RESTART: c_int = 21;
const EVENT_PROPERTY_CHANGE: c_int = 22;
/// The mark on the command that goes to a moment.
const WAY: u64 = 1;
/// Whether the player is on the way to a moment: not, told to, or at it.
const THERE: u8 = 0;
const TOLD: u8 = 1;
const GOING: u8 = 2;
const RENDER_API: c_int = 1;
const RENDER_GL_INIT: c_int = 2;
const RENDER_GL_FBO: c_int = 3;
const RENDER_FLIP_Y: c_int = 4;
const RENDER_BLOCK: c_int = 12;
const UPDATE_FRAME: u64 = 1;

type Handle = *mut c_void;
type Lookup = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;

#[repr(C)]
struct Param {
    kind: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct Event {
    id: c_int,
    error: c_int,
    reply: u64,
    data: *mut c_void,
}

#[repr(C)]
struct Change {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct GlInit {
    get_proc_address: Lookup,
    context: *mut c_void,
}

#[repr(C)]
struct GlFbo {
    fbo: c_int,
    width: c_int,
    height: c_int,
    format: c_int,
}

macro_rules! api {
    ($($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        struct Api {
            $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
            _library: Library,
        }
        impl Api {
            fn open() -> Result<Self, String> {
                // SAFETY: libmpv has no code that runs when it is opened, and
                // the types below are those of its headers.
                unsafe {
                    let library = FILES.iter().find_map(|file| Library::new(*file).ok()).ok_or("libmpv is not installed")?;
                    Ok(Self {
                        $($name: *library.get(concat!("mpv_", stringify!($name), "\0").as_bytes()).map_err(|e| e.to_string())?,)*
                        _library: library,
                    })
                }
            }
        }
    };
}

api! {
    create: fn() -> Handle;
    initialize: fn(Handle) -> c_int;
    terminate_destroy: fn(Handle);
    error_string: fn(c_int) -> *const c_char;
    set_option_string: fn(Handle, *const c_char, *const c_char) -> c_int;
    set_property_async: fn(Handle, u64, *const c_char, c_int, *mut c_void) -> c_int;
    observe_property: fn(Handle, u64, *const c_char, c_int) -> c_int;
    wait_event: fn(Handle, f64) -> *mut Event;
    wakeup: fn(Handle);
    command_async: fn(Handle, u64, *const *const c_char) -> c_int;
    render_context_create: fn(*mut Handle, Handle, *const Param) -> c_int;
    render_context_free: fn(Handle);
    render_context_set_update_callback: fn(Handle, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void);
    render_context_update: fn(Handle) -> u64;
    render_context_render: fn(Handle, *const Param) -> c_int;
}

/// Something that the player said about itself.
#[derive(Debug, Clone, PartialEq)]
enum Fact {
    Flag(bool),
    Number(f64),
    #[cfg(feature = "drive")]
    Text(String),
}

struct Core {
    api: Api,
    handle: Handle,
    /// What the player said last, by name.
    facts: Mutex<HashMap<String, Fact>>,
    way: AtomicU8,
    stop: AtomicBool,
}

// SAFETY: libmpv allows calls on a handle from every thread.
unsafe impl Send for Core {}
unsafe impl Sync for Core {}

impl Drop for Core {
    fn drop(&mut self) {
        // SAFETY: the handle is valid until here, and the picture holds the
        // core, so it is gone already.
        unsafe { (self.api.terminate_destroy)(self.handle) }
    }
}

/// A player without a window.
#[derive(Clone)]
pub struct Mpv(Arc<Core>);

fn text(value: &str) -> CString {
    CString::new(value.replace('\0', "")).unwrap_or_default()
}

impl Mpv {
    pub fn new(options: &[(&str, &str)]) -> Result<Self, String> {
        // libmpv reads numbers with a point only.
        #[cfg(not(windows))]
        // SAFETY: the locale is set before any other thread starts.
        unsafe {
            libc::setlocale(libc::LC_NUMERIC, c"C".as_ptr());
        }
        let api = Api::open()?;
        // SAFETY: plain calls of the library with valid texts.
        unsafe {
            let handle = (api.create)();
            if handle.is_null() {
                return Err("libmpv does not start".into());
            }
            let core = Core { api, handle, facts: Mutex::default(), way: AtomicU8::new(THERE), stop: AtomicBool::new(false) };
            for (name, value) in options {
                core.checked((core.api.set_option_string)(handle, text(name).as_ptr(), text(value).as_ptr())).map_err(|e| format!("{name}: {e}"))?;
            }
            core.checked((core.api.initialize)(handle))?;
            Ok(Self(Arc::new(core)))
        }
    }

    /// Lets the player tell of these from now on, so that `flag` and `number`
    /// know them. It listens until what this gives is dropped.
    pub fn watch(&self, flags: &[&str], numbers: &[&str]) -> Result<Watch, String> {
        self.tell_of(flags, FORMAT_FLAG)?;
        self.tell_of(numbers, FORMAT_DOUBLE)?;
        let player = self.clone();
        let thread = std::thread::Builder::new().name("player".into()).spawn(move || player.listen()).map_err(|e| e.to_string())?;
        Ok(Watch { player: self.clone(), thread: Some(thread) })
    }

    fn tell_of(&self, names: &[&str], format: c_int) -> Result<(), String> {
        let core = &self.0;
        for name in names {
            // SAFETY: the handle and the name are valid.
            core.checked(unsafe { (core.api.observe_property)(core.handle, 0, text(name).as_ptr(), format) }).map_err(|e| format!("{name}: {e}"))?;
        }
        Ok(())
    }

    /// For tests: lets the player tell of these too.
    #[cfg(feature = "drive")]
    pub fn watch_also(&self, numbers: &[&str], texts: &[&str]) -> Result<(), String> {
        self.tell_of(numbers, FORMAT_DOUBLE)?;
        self.tell_of(texts, FORMAT_STRING)
    }

    /// Hands a new value over and does not wait for it.
    pub fn set(&self, name: &str, value: &str) -> Result<(), String> {
        let core = &self.0;
        let (name, value) = (text(name), text(value));
        let mut value = value.as_ptr();
        // SAFETY: the handle and both texts are valid, and the library copies
        // the value before it returns.
        core.checked(unsafe { (core.api.set_property_async)(core.handle, 0, name.as_ptr(), FORMAT_STRING, ptr::from_mut(&mut value).cast()) })
    }

    fn fact(&self, name: &str) -> Option<Fact> {
        self.0.facts.lock().unwrap().get(name).cloned()
    }

    /// What the player said last. None if it has no such thing now, or was not
    /// asked to tell of it.
    pub fn flag(&self, name: &str) -> Option<bool> {
        match self.fact(name)? {
            Fact::Flag(flag) => Some(flag),
            _ => None,
        }
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        match self.fact(name)? {
            Fact::Number(number) => Some(number),
            _ => None,
        }
    }

    #[cfg(feature = "drive")]
    pub fn text(&self, name: &str) -> Option<String> {
        match self.fact(name)? {
            Fact::Text(text) => Some(text),
            _ => None,
        }
    }

    /// Takes a flag to be so until the player says otherwise: it was just told.
    pub fn assume(&self, name: &str, flag: bool) {
        self.0.facts.lock().unwrap().insert(name.to_string(), Fact::Flag(flag));
    }

    /// Hands a command over and does not wait for it.
    pub fn run(&self, words: &[&str]) -> Result<(), String> {
        self.hand_over(words, 0)
    }

    fn hand_over(&self, words: &[&str], mark: u64) -> Result<(), String> {
        let words: Vec<CString> = words.iter().map(|word| text(word)).collect();
        let mut list: Vec<*const c_char> = words.iter().map(|word| word.as_ptr()).collect();
        list.push(ptr::null());
        // SAFETY: the list ends with a null, and the library copies it.
        self.0.checked(unsafe { (self.0.api.command_async)(self.0.handle, mark, list.as_ptr()) })
    }

    /// Goes to the picture of a moment. `is_on_the_way` says when it is shown.
    pub fn go(&self, at: f64) -> Result<(), String> {
        self.0.way.store(TOLD, Ordering::Release);
        let told = self.hand_over(&["seek", &format!("{at:.3}"), "absolute+exact"], WAY);
        if told.is_err() {
            self.0.way.store(THERE, Ordering::Release);
        }
        told
    }

    pub fn is_on_the_way(&self) -> bool {
        self.0.way.load(Ordering::Acquire) != THERE
    }

    /// Notes what the player says, until it ends or is told to stop.
    fn listen(&self) {
        let core = &self.0;
        while !core.stop.load(Ordering::Acquire) {
            // SAFETY: only this thread waits for what the player says, and what
            // it gives stays until the next wait.
            let event = unsafe { &*(core.api.wait_event)(core.handle, -1.0) };
            let failed = event.error < 0;
            match event.id {
                EVENT_SHUTDOWN => break,
                // SAFETY: with this kind the library gives a change.
                EVENT_PROPERTY_CHANGE => unsafe { core.note(&*event.data.cast::<Change>()) },
                EVENT_COMMAND_REPLY if event.reply == WAY => {
                    // Only now does the player know of the way, and its next
                    // picture is the one of the moment.
                    let _ = core.way.compare_exchange(TOLD, if failed { THERE } else { GOING }, Ordering::AcqRel, Ordering::Acquire);
                }
                EVENT_PLAYBACK_RESTART => {
                    let _ = core.way.compare_exchange(GOING, THERE, Ordering::AcqRel, Ordering::Acquire);
                }
                EVENT_END_FILE => core.way.store(THERE, Ordering::Release),
                _ => {}
            }
            if failed && matches!(event.id, EVENT_SET_REPLY | EVENT_COMMAND_REPLY) {
                eprintln!("renver-clips: the player: {}", core.checked(event.error).unwrap_err());
            }
        }
    }
}

/// Listens to the player on a thread of its own, as long as it lives.
pub struct Watch {
    player: Mpv,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        let core = &self.player.0;
        core.stop.store(true, Ordering::Release);
        // SAFETY: the handle is valid, and this ends the wait of the thread.
        unsafe { (core.api.wakeup)(core.handle) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Core {
    /// Keeps what the player says about itself.
    ///
    /// # Safety
    /// The change is one that the library just gave.
    unsafe fn note(&self, change: &Change) {
        // SAFETY: the name is a text, and the format says what the data is.
        let (name, fact) = unsafe {
            let fact = match change.format {
                FORMAT_FLAG => Some(Fact::Flag(*change.data.cast::<c_int>() != 0)),
                FORMAT_DOUBLE => Some(Fact::Number(*change.data.cast::<f64>())),
                #[cfg(feature = "drive")]
                FORMAT_STRING => Some(Fact::Text(CStr::from_ptr(*change.data.cast::<*const c_char>()).to_string_lossy().into_owned())),
                // The player has no such thing now.
                _ => None,
            };
            (CStr::from_ptr(change.name).to_string_lossy().into_owned(), fact)
        };
        let mut facts = self.facts.lock().unwrap();
        match fact {
            Some(fact) => drop(facts.insert(name, fact)),
            None => drop(facts.remove(&name)),
        }
    }

    fn checked(&self, code: c_int) -> Result<(), String> {
        if code >= 0 {
            return Ok(());
        }
        // SAFETY: the library gives a text that stays for every code.
        Err(unsafe { CStr::from_ptr((self.api.error_string)(code)) }.to_string_lossy().into_owned())
    }
}

/// Draws the video with OpenGL. All of it belongs to the thread that has the
/// OpenGL context.
pub struct Picture {
    player: Mpv,
    context: Handle,
    _wake: Box<Box<dyn Fn() + Send + Sync>>,
}

unsafe extern "C" fn wake(context: *mut c_void) {
    // SAFETY: the box lives as long as the picture, which takes the callback
    // away before it goes.
    unsafe { (*context.cast::<Box<dyn Fn() + Send + Sync>>())() }
}

unsafe extern "C" fn look_up(context: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: only called inside `Picture::new`, where the function lives.
    unsafe { (*context.cast::<&dyn Fn(&CStr) -> *const c_void>())(CStr::from_ptr(name)).cast_mut() }
}

impl Picture {
    /// `wake` is called from any thread when there is something new to draw.
    pub fn new(player: &Mpv, mut proc_address: &dyn Fn(&CStr) -> *const c_void, on_new: impl Fn() + Send + Sync + 'static) -> Result<Self, String> {
        let on_new: Box<Box<dyn Fn() + Send + Sync>> = Box::new(Box::new(on_new));
        let mut context = ptr::null_mut();
        let mut init = GlInit { get_proc_address: look_up, context: ptr::from_mut(&mut proc_address).cast() };
        let params = [
            Param { kind: RENDER_API, data: c"opengl".as_ptr().cast_mut().cast() },
            Param { kind: RENDER_GL_INIT, data: ptr::from_mut(&mut init).cast() },
            Param { kind: 0, data: ptr::null_mut() },
        ];
        let core = &player.0;
        // SAFETY: the list ends with a zero, and everything in it lives until
        // the call returns. The box does not move.
        unsafe {
            core.checked((core.api.render_context_create)(&mut context, core.handle, params.as_ptr()))?;
            (core.api.render_context_set_update_callback)(context, Some(wake), ptr::from_ref(&*on_new).cast_mut().cast());
        }
        Ok(Self { player: player.clone(), context, _wake: on_new })
    }

    /// Whether a new picture waits to be drawn.
    pub fn is_new(&self) -> bool {
        // SAFETY: the context is valid.
        unsafe { (self.player.0.api.render_context_update)(self.context) & UPDATE_FRAME != 0 }
    }

    pub fn draw(&self, fbo: u32, width: u32, height: u32) -> Result<(), String> {
        let mut target = GlFbo { fbo: fbo as c_int, width: width as c_int, height: height as c_int, format: 0 };
        let (mut flip, mut block) = (0 as c_int, 0 as c_int);
        let params = [
            Param { kind: RENDER_GL_FBO, data: ptr::from_mut(&mut target).cast() },
            Param { kind: RENDER_FLIP_Y, data: ptr::from_mut(&mut flip).cast() },
            Param { kind: RENDER_BLOCK, data: ptr::from_mut(&mut block).cast() },
            Param { kind: 0, data: ptr::null_mut() },
        ];
        let core = &self.player.0;
        // SAFETY: as in `new`.
        core.checked(unsafe { (core.api.render_context_render)(self.context, params.as_ptr()) })
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: after this the library calls nothing of the picture.
        unsafe {
            (self.player.0.api.render_context_set_update_callback)(self.context, None, ptr::null_mut());
            (self.player.0.api.render_context_free)(self.context);
        }
    }
}
