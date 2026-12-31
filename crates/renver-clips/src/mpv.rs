//! The parts of libmpv that Clips needs. The library is opened while the
//! program runs, so that a build for Windows needs nothing of it.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr;
use std::sync::Arc;

use libloading::Library;

#[cfg(windows)]
const FILES: [&str; 2] = ["libmpv-2.dll", "mpv-2.dll"];
#[cfg(not(windows))]
const FILES: [&str; 2] = ["libmpv.so.2", "libmpv.so"];

const FORMAT_DOUBLE: c_int = 5;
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
    free: fn(*mut c_void);
    set_option_string: fn(Handle, *const c_char, *const c_char) -> c_int;
    set_property_string: fn(Handle, *const c_char, *const c_char) -> c_int;
    get_property_string: fn(Handle, *const c_char) -> *mut c_char;
    get_property: fn(Handle, *const c_char, c_int, *mut c_void) -> c_int;
    command_async: fn(Handle, u64, *const *const c_char) -> c_int;
    render_context_create: fn(*mut Handle, Handle, *const Param) -> c_int;
    render_context_free: fn(Handle);
    render_context_set_update_callback: fn(Handle, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void);
    render_context_update: fn(Handle) -> u64;
    render_context_render: fn(Handle, *const Param) -> c_int;
}

struct Core {
    api: Api,
    handle: Handle,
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
            let core = Core { api, handle };
            for (name, value) in options {
                core.checked((core.api.set_option_string)(handle, text(name).as_ptr(), text(value).as_ptr())).map_err(|e| format!("{name}: {e}"))?;
            }
            core.checked((core.api.initialize)(handle))?;
            Ok(Self(Arc::new(core)))
        }
    }

    pub fn set(&self, name: &str, value: &str) -> Result<(), String> {
        let core = &self.0;
        // SAFETY: the handle and both texts are valid.
        core.checked(unsafe { (core.api.set_property_string)(core.handle, text(name).as_ptr(), text(value).as_ptr()) })
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        let mut value = 0.0f64;
        // SAFETY: the format says that the value is a double.
        let code = unsafe { (self.0.api.get_property)(self.0.handle, text(name).as_ptr(), FORMAT_DOUBLE, ptr::from_mut(&mut value).cast()) };
        (code >= 0).then_some(value)
    }

    pub fn string(&self, name: &str) -> Option<String> {
        // SAFETY: the library gives a text that it wants back, or nothing.
        unsafe {
            let value = (self.0.api.get_property_string)(self.0.handle, text(name).as_ptr());
            if value.is_null() {
                return None;
            }
            let copy = CStr::from_ptr(value).to_string_lossy().into_owned();
            (self.0.api.free)(value.cast());
            Some(copy)
        }
    }

    /// Hands a command over and does not wait for it.
    pub fn run(&self, words: &[&str]) -> Result<(), String> {
        let words: Vec<CString> = words.iter().map(|word| text(word)).collect();
        let mut list: Vec<*const c_char> = words.iter().map(|word| word.as_ptr()).collect();
        list.push(ptr::null());
        // SAFETY: the list ends with a null, and the library copies it.
        self.0.checked(unsafe { (self.0.api.command_async)(self.0.handle, 0, list.as_ptr()) })
    }
}

impl Core {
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
