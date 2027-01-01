//! Headless OpenGL context on the capture GPU, and the compositor that draws
//! the KMS planes of one output into a single RGBA texture.
//!
//! The texture keeps the top row of the screen in its first memory row, so the
//! encoder can read it without a flip.
//! The encoders of AMD and Intel want brightness and colors apart, and get them
//! drawn into their own memory.

use std::cell::Cell;
use std::ffi::{c_char, c_void, CStr, CString};
use std::os::fd::{AsRawFd, OwnedFd};
use std::ptr;
use std::time::{Duration, Instant};

use nvr_core::png::{Order, Picture};
use nvr_kms_helper::{Plane, PlaneMeta, MODIFIER_INVALID};

type EglDisplay = *mut c_void;
type EglContext = *mut c_void;
type EglImage = *mut c_void;
type EglDevice = *mut c_void;

const EGL_PLATFORM_DEVICE_EXT: u32 = 0x313F;
const EGL_DRM_DEVICE_FILE_EXT: i32 = 0x3233;
const EGL_EXTENSIONS: i32 = 0x3055;
const EGL_OPENGL_API: u32 = 0x30A2;
const EGL_CONTEXT_MAJOR_VERSION: i32 = 0x3098;
const EGL_CONTEXT_MINOR_VERSION: i32 = 0x30FB;
const EGL_NONE: isize = 0x3038;
const EGL_WIDTH: isize = 0x3057;
const EGL_HEIGHT: isize = 0x3056;
const EGL_LINUX_DMA_BUF_EXT: u32 = 0x3270;
const EGL_LINUX_DRM_FOURCC_EXT: isize = 0x3271;
/// `(fd, offset, pitch, modifier_lo, modifier_hi)` attribute names per plane.
const EGL_DMA_BUF_PLANE: [[isize; 5]; 4] = [
    [0x3272, 0x3273, 0x3274, 0x3443, 0x3444],
    [0x3275, 0x3276, 0x3277, 0x3445, 0x3446],
    [0x3278, 0x3279, 0x327A, 0x3447, 0x3448],
    [0x3440, 0x3441, 0x3442, 0x3449, 0x344A],
];

const GL_SYNC_GPU_COMMANDS_COMPLETE: u32 = 0x9117;
const GL_ALREADY_SIGNALED: u32 = 0x911A;
const GL_CONDITION_SATISFIED: u32 = 0x911C;
pub const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_PIXEL_PACK_BUFFER: u32 = 0x88EB;
const GL_STREAM_READ: u32 = 0x88E1;
const GL_MAP_READ_BIT: u32 = 0x0001;
/// Time between two looks at whether the card has drawn a picture.
const DRAWN_CHECK: Duration = Duration::from_micros(250);
/// The longest time until the second look.
const LONGEST_NAP: Duration = Duration::from_millis(2);
/// `R8  ` and `GR88`: one byte, and two bytes, for each pixel.
const NV12_PLANES: [u32; 2] = [u32::from_le_bytes(*b"R8  "), u32::from_le_bytes(*b"GR88")];

const GL_RGBA8: i32 = 0x8058;
const GL_BGRA: u32 = 0x80E1;
const GL_RGBA: u32 = 0x1908;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_UNPACK_ROW_LENGTH: u32 = 0x0CF2;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_LINEAR: i32 = 0x2601;
const GL_TEXTURE_WRAP_S: u32 = 0x2802;
const GL_TEXTURE_WRAP_T: u32 = 0x2803;
const GL_CLAMP_TO_EDGE: i32 = 0x812F;
const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_COLOR_ATTACHMENT0: u32 = 0x8CE0;
const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
const GL_VERTEX_SHADER: u32 = 0x8B31;
const GL_FRAGMENT_SHADER: u32 = 0x8B30;
const GL_COMPILE_STATUS: u32 = 0x8B81;
const GL_LINK_STATUS: u32 = 0x8B82;
const GL_TRIANGLE_STRIP: u32 = 0x0005;
const GL_BLEND: u32 = 0x0BE2;
const GL_ONE: u32 = 1;
const GL_ONE_MINUS_SRC_ALPHA: u32 = 0x0303;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_SCISSOR_TEST: u32 = 0x0C11;
const GL_NO_ERROR: u32 = 0;

unsafe extern "C" {
    fn eglGetProcAddress(name: *const c_char) -> *const c_void;
    fn eglInitialize(display: EglDisplay, major: *mut i32, minor: *mut i32) -> u32;
    fn eglTerminate(display: EglDisplay) -> u32;
    fn eglBindAPI(api: u32) -> u32;
    fn eglCreateContext(display: EglDisplay, config: *mut c_void, share: EglContext, attribs: *const i32) -> EglContext;
    fn eglDestroyContext(display: EglDisplay, context: EglContext) -> u32;
    fn eglMakeCurrent(display: EglDisplay, draw: *mut c_void, read: *mut c_void, context: EglContext) -> u32;
    fn eglCreateImage(display: EglDisplay, context: EglContext, target: u32, buffer: *mut c_void, attribs: *const isize) -> EglImage;
    fn eglDestroyImage(display: EglDisplay, image: EglImage) -> u32;
    fn eglGetError() -> i32;

    fn glGetError() -> u32;
    fn glGenTextures(n: i32, textures: *mut u32);
    fn glDeleteTextures(n: i32, textures: *const u32);
    fn glBindTexture(target: u32, texture: u32);
    fn glTexImage2D(target: u32, level: i32, internal: i32, width: i32, height: i32, border: i32, format: u32, kind: u32, pixels: *const c_void);
    fn glTexSubImage2D(target: u32, level: i32, x: i32, y: i32, width: i32, height: i32, format: u32, kind: u32, pixels: *const c_void);
    fn glPixelStorei(name: u32, value: i32);
    fn glTexParameteri(target: u32, name: u32, value: i32);
    fn glGenFramebuffers(n: i32, framebuffers: *mut u32);
    fn glDeleteFramebuffers(n: i32, framebuffers: *const u32);
    fn glBindFramebuffer(target: u32, framebuffer: u32);
    fn glFramebufferTexture2D(target: u32, attachment: u32, textarget: u32, texture: u32, level: i32);
    fn glCheckFramebufferStatus(target: u32) -> u32;
    fn glViewport(x: i32, y: i32, width: i32, height: i32);
    fn glScissor(x: i32, y: i32, width: i32, height: i32);
    fn glClearColor(r: f32, g: f32, b: f32, a: f32);
    fn glClear(mask: u32);
    fn glEnable(cap: u32);
    fn glDisable(cap: u32);
    fn glBlendFunc(src: u32, dst: u32);
    fn glFlush();
    fn glGenBuffers(n: i32, buffers: *mut u32);
    fn glDeleteBuffers(n: i32, buffers: *const u32);
    fn glBindBuffer(target: u32, buffer: u32);
    fn glBufferData(target: u32, size: isize, data: *const c_void, usage: u32);
    fn glReadPixels(x: i32, y: i32, width: i32, height: i32, format: u32, kind: u32, pixels: *mut c_void);
    fn glMapBufferRange(target: u32, offset: isize, length: isize, access: u32) -> *const c_void;
    fn glUnmapBuffer(target: u32) -> u8;
    fn glFenceSync(condition: u32, flags: u32) -> *const c_void;
    fn glClientWaitSync(sync: *const c_void, flags: u32, nanoseconds: u64) -> u32;
    fn glDeleteSync(sync: *const c_void);
    fn glCreateShader(kind: u32) -> u32;
    fn glShaderSource(shader: u32, count: i32, strings: *const *const c_char, lengths: *const i32);
    fn glCompileShader(shader: u32);
    fn glGetShaderiv(shader: u32, name: u32, value: *mut i32);
    fn glCreateProgram() -> u32;
    fn glAttachShader(program: u32, shader: u32);
    fn glLinkProgram(program: u32);
    fn glGetProgramiv(program: u32, name: u32, value: *mut i32);
    fn glUseProgram(program: u32);
    fn glGetUniformLocation(program: u32, name: *const c_char) -> i32;
    fn glUniform4f(location: i32, a: f32, b: f32, c: f32, d: f32);
    fn glUniform1f(location: i32, a: f32);
    fn glGenVertexArrays(n: i32, arrays: *mut u32);
    fn glBindVertexArray(array: u32);
    fn glDrawArrays(mode: u32, first: i32, count: i32);
}

const VERTEX_SHADER: &str = "#version 330 core
uniform vec4 dst;
uniform vec4 src;
out vec2 uv;
void main() {
    vec2 corner = vec2(gl_VertexID & 1, gl_VertexID >> 1);
    uv = mix(src.xy, src.zw, corner);
    gl_Position = vec4(mix(dst.xy, dst.zw, corner), 0.0, 1.0);
}
";

const FRAGMENT_SHADER: &str = "#version 330 core
uniform sampler2D tex;
uniform float opaque;
in vec2 uv;
out vec4 color;
void main() {
    vec4 texel = texture(tex, uv);
    color = vec4(texel.rgb, max(texel.a, opaque));
}
";

/// Writes the brightness of a pixel, or its two color values, the way HD video
/// has them (BT.709, 16 to 235 and 16 to 240).
const CONVERT_SHADER: &str = "#version 330 core
uniform sampler2D tex;
uniform float colors;
in vec2 uv;
out vec4 result;
void main() {
    vec3 texel = texture(tex, uv).rgb;
    float bright = dot(texel, vec3(0.2126, 0.7152, 0.0722));
    vec2 rest = vec2(texel.b - bright, texel.r - bright) / vec2(1.8556, 1.5748);
    result = colors > 0.5 ? vec4((128.0 + 224.0 * rest) / 255.0, 0.0, 1.0) : vec4((16.0 + 219.0 * bright) / 255.0, 0.0, 0.0, 1.0);
}
";

/// Looks up an EGL or GL extension function.
///
/// # Safety
/// `T` must be the `extern "C"` function pointer type of the named function.
unsafe fn extension<T>(name: &CStr) -> Result<T, String> {
    // SAFETY: the name is NUL terminated, and the caller vouches for `T`.
    unsafe {
        let address = eglGetProcAddress(name.as_ptr());
        if address.is_null() {
            return Err(format!("graphics driver lacks {}", name.to_string_lossy()));
        }
        Ok(std::mem::transmute_copy(&address))
    }
}

/// Compiles one shader. An OpenGL context must be current.
fn compile(kind: u32, source: &str) -> Result<u32, String> {
    let text = CString::new(source).unwrap();
    // SAFETY: `text` is NUL terminated and outlives the calls.
    unsafe {
        let shader = glCreateShader(kind);
        glShaderSource(shader, 1, &text.as_ptr(), ptr::null());
        glCompileShader(shader);
        let mut ok = 0;
        glGetShaderiv(shader, GL_COMPILE_STATUS, &mut ok);
        if ok == 0 {
            return Err("shader compilation failed".to_string());
        }
        Ok(shader)
    }
}

/// Makes a program from the vertex shader and `fragment`.
///
/// # Safety
/// An OpenGL context is current.
unsafe fn link(fragment: &str) -> Result<u32, String> {
    // SAFETY: the caller vouches for the context.
    unsafe {
        let program = glCreateProgram();
        glAttachShader(program, compile(GL_VERTEX_SHADER, VERTEX_SHADER)?);
        glAttachShader(program, compile(GL_FRAGMENT_SHADER, fragment)?);
        glLinkProgram(program);
        let mut ok = 0;
        glGetProgramiv(program, GL_LINK_STATUS, &mut ok);
        if ok == 0 {
            return Err("shader link failed".to_string());
        }
        Ok(program)
    }
}

/// Where one part of an encoder's picture is in the card's memory.
pub struct Memory {
    pub fd: i32,
    pub offset: isize,
    pub pitch: isize,
    pub modifier: u64,
}

/// A picture of the encoder that OpenGL can draw into: its brightness, and its
/// colors at half the size.
struct Target {
    /// The encoder's number for it.
    id: usize,
    images: [EglImage; 2],
    textures: [u32; 2],
    framebuffers: [u32; 2],
}

/// A mark in the work of the graphics card. Has to be used and dropped on the
/// thread of the compositor that made it, and before that compositor goes.
pub struct Fence(*const c_void);

impl Fence {
    /// True once the card has done all work before the mark. Waits for that no
    /// longer than `time`.
    pub fn passed(&self, time: Duration) -> bool {
        // SAFETY: the fence exists until it is dropped.
        let answer = unsafe { glClientWaitSync(self.0, 0, time.as_nanos() as u64) };
        answer == GL_ALREADY_SIGNALED || answer == GL_CONDITION_SATISFIED
    }

    /// Waits until the card has done all work before the mark, no longer than
    /// `within`. False when it has not by then.
    pub fn awaited(&self, within: Duration) -> bool {
        self.awaited_after(DRAWN_CHECK, within).is_some()
    }

    /// As `awaited`, and tells how long it took. The driver keeps a processor
    /// core busy while it waits, so this looks now and then and sleeps in
    /// between, the first time for `nap`.
    fn awaited_after(&self, nap: Duration, within: Duration) -> Option<Duration> {
        let start = Instant::now();
        let mut pause = nap;
        while !self.passed(Duration::ZERO) {
            let waited = start.elapsed();
            if waited >= within {
                return None;
            }
            std::thread::sleep(pause.min(within - waited));
            pause = DRAWN_CHECK;
        }
        Some(start.elapsed())
    }
}

impl Drop for Fence {
    fn drop(&mut self) {
        // SAFETY: nothing uses the fence after this.
        unsafe { glDeleteSync(self.0) };
    }
}

/// Whether something failed since the last look. Takes the errors away, so that
/// nobody else takes them for their own.
///
/// # Safety
/// A context is current on this thread.
unsafe fn failed() -> bool {
    // Every kind of error is kept once. A lost context has no end of them.
    // SAFETY: the caller vouches for the context.
    (0..8).take_while(|_| unsafe { glGetError() } != GL_NO_ERROR).count() > 0
}

/// A copy of a picture on its way out of the graphics card. Has to be used and
/// dropped where a `Fence` has to be.
pub struct Reading {
    buffer: u32,
    fence: Fence,
    size: (usize, usize),
}

impl Reading {
    /// The picture, once the card has copied it. Does not wait for that.
    pub fn done(&self) -> Option<Result<Picture, String>> {
        if !self.fence.passed(Duration::ZERO) {
            return None;
        }
        let (width, height) = self.size;
        let length = width * height * 4;
        // SAFETY: the buffer has `length` bytes, which stay mapped until they
        // are copied.
        let pixels = unsafe {
            glBindBuffer(GL_PIXEL_PACK_BUFFER, self.buffer);
            let mapped = glMapBufferRange(GL_PIXEL_PACK_BUFFER, 0, length as isize, GL_MAP_READ_BIT);
            let pixels = (!mapped.is_null()).then(|| std::slice::from_raw_parts(mapped.cast::<u8>(), length).to_vec());
            if pixels.is_some() {
                glUnmapBuffer(GL_PIXEL_PACK_BUFFER);
            }
            glBindBuffer(GL_PIXEL_PACK_BUFFER, 0);
            failed();
            pixels
        };
        let picture = pixels.map(|pixels| Picture { width, height, stride: width * 4, order: Order::Rgba, pixels });
        Some(picture.ok_or_else(|| "the graphics card did not hand out the picture".to_string()))
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        // SAFETY: nothing uses the buffer after this.
        unsafe { glDeleteBuffers(1, &self.buffer) };
    }
}

/// True when the DRM format carries an alpha channel (`AR24`, `AB30`, `RA24`...).
fn has_alpha(fourcc: u32) -> bool {
    let bytes = fourcc.to_le_bytes();
    bytes[0] == b'A' || bytes[1] == b'A'
}

/// Whether `plane`, drawn first and so without blending, leaves nothing of a
/// screen of `space` pixels free.
fn covers(plane: &PlaneMeta, space: (u32, u32)) -> bool {
    let reaches = |at: i32, size: u32, end: u32| at <= 0 && at as i64 + size as i64 >= end as i64;
    reaches(plane.crtc_x, plane.crtc_w, space.0) && reaches(plane.crtc_y, plane.crtc_h, space.1)
}

/// How long to sleep before the second look at a picture, when the one before
/// it took `last`: most of that time, as pictures in a row take about as long.
fn nap(last: Duration) -> Duration {
    (last * 3 / 4).clamp(DRAWN_CHECK, LONGEST_NAP)
}

/// Frames an unused import is kept for before its buffer is released.
const IMPORT_KEEP_FRAMES: u64 = 120;

/// The properties of a buffer that decide how it is imported.
type Layout = (u32, u32, u32, u64, [u32; 4], [u32; 4]);

fn layout(meta: &PlaneMeta) -> Layout {
    (meta.width, meta.height, meta.fourcc, meta.modifier, meta.pitches, meta.offsets)
}

/// A screen buffer imported into OpenGL. A compositor cycles through a few
/// buffers, and importing one costs far more than drawing it, so imports are
/// kept and reused.
struct Import {
    /// Inode of the dma-buf. It identifies the buffer, and the kernel cannot
    /// give it to another buffer while `_fds` holds this one open.
    inode: u64,
    layout: Layout,
    _fds: Vec<OwnedFd>,
    image: EglImage,
    texture: u32,
    /// Number of the last frame that showed this buffer.
    last_used: u64,
}

fn inode(fd: &OwnedFd) -> Result<u64, String> {
    // SAFETY: `stat` is plain data that `fstat` fills in, and `fd` is open.
    unsafe {
        let mut stat: libc::stat = std::mem::zeroed();
        if libc::fstat(fd.as_raw_fd(), &mut stat) != 0 {
            return Err(format!("cannot identify screen buffer: {}", std::io::Error::last_os_error()));
        }
        Ok(stat.st_ino)
    }
}

/// Makes the bound texture scale smoothly and end at its edges.
///
/// # Safety
/// An OpenGL context is current and has a texture bound.
unsafe fn smooth_texture() {
    // SAFETY: the caller vouches for the context.
    unsafe {
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    }
}

/// Frees a texture and its framebuffer.
///
/// # Safety
/// Both belong to the current context, and nothing uses them afterwards.
unsafe fn free_picture((texture, framebuffer): &(u32, u32)) {
    // SAFETY: the caller vouches for both.
    unsafe {
        glDeleteFramebuffers(1, framebuffer);
        glDeleteTextures(1, texture);
    }
}

/// Draws the planes of one output into a texture, for the encoder.
pub struct Compositor {
    display: EglDisplay,
    context: EglContext,
    image_target: unsafe extern "C" fn(u32, EglImage),
    /// Textures that the pictures go to in turn, each with its framebuffer.
    pictures: Vec<(u32, u32)>,
    /// The one that holds the last picture.
    current: usize,
    /// Whether the encoder got that one, and may not have read it yet.
    given: Cell<bool>,
    /// Holds the picture that `draw_over` lays over a frame, of this size.
    layer: u32,
    layer_size: (i32, i32),
    dst: i32,
    src: i32,
    opaque: i32,
    program: u32,
    /// Size of the screen that the planes are on.
    space: (u32, u32),
    /// Size of the texture, and so of the video.
    size: (u32, u32),
    /// The program that `convert` draws with, once it was needed.
    converter: Option<(u32, i32)>,
    targets: Vec<Target>,
    imports: Vec<Import>,
    frame: u64,
    /// How long `drawn` waited for the last picture.
    waited: Cell<Duration>,
}

impl Compositor {
    /// Creates a context on the GPU that owns DRM node `card` and makes it
    /// current on the calling thread. A screen of `space` pixels becomes a
    /// picture of `size` pixels. All later calls must come from that
    /// thread.
    pub fn new(card: &str, space: (u32, u32), size: (u32, u32)) -> Result<Self, String> {
        // SAFETY: every pointer handed to EGL and GL below is valid for the
        // duration of the call, and the extension function types match the
        // EGL_EXT_device_base and GL_OES_EGL_image specifications.
        unsafe {
            type QueryDevices = unsafe extern "C" fn(i32, *mut EglDevice, *mut i32) -> u32;
            type QueryDeviceString = unsafe extern "C" fn(EglDevice, i32) -> *const c_char;
            type GetPlatformDisplay = unsafe extern "C" fn(u32, *mut c_void, *const i32) -> EglDisplay;
            let query_devices: QueryDevices = extension(c"eglQueryDevicesEXT")?;
            let query_string: QueryDeviceString = extension(c"eglQueryDeviceStringEXT")?;
            let get_display: GetPlatformDisplay = extension(c"eglGetPlatformDisplayEXT")?;

            let mut devices = [ptr::null_mut(); 16];
            let mut count = 0;
            if query_devices(devices.len() as i32, devices.as_mut_ptr(), &mut count) == 0 {
                return Err("cannot list EGL devices".to_string());
            }

            // Several drivers can claim the same DRM node. Take the first one
            // that can actually bring up a display on it.
            let mut display = ptr::null_mut();
            for device in &devices[..count as usize] {
                let extensions = query_string(*device, EGL_EXTENSIONS);
                if extensions.is_null() || !CStr::from_ptr(extensions).to_string_lossy().contains("EGL_EXT_device_drm") {
                    continue;
                }
                let node = query_string(*device, EGL_DRM_DEVICE_FILE_EXT);
                if node.is_null() || CStr::from_ptr(node).to_string_lossy() != card {
                    continue;
                }
                let candidate = get_display(EGL_PLATFORM_DEVICE_EXT, *device, ptr::null());
                if !candidate.is_null() && eglInitialize(candidate, ptr::null_mut(), ptr::null_mut()) != 0 {
                    display = candidate;
                    break;
                }
            }
            if display.is_null() {
                return Err(format!("no EGL driver can render on {card}"));
            }

            eglBindAPI(EGL_OPENGL_API);
            let attribs = [EGL_CONTEXT_MAJOR_VERSION, 3, EGL_CONTEXT_MINOR_VERSION, 3, EGL_NONE as i32];
            let context = eglCreateContext(display, ptr::null_mut(), ptr::null_mut(), attribs.as_ptr());
            if context.is_null() || eglMakeCurrent(display, ptr::null_mut(), ptr::null_mut(), context) == 0 {
                let code = eglGetError();
                eglTerminate(display);
                return Err(format!("cannot create OpenGL context (EGL error {code:#x})"));
            }

            let mut compositor = Self {
                display,
                context,
                image_target: extension(c"glEGLImageTargetTexture2DOES")?,
                pictures: Vec::new(),
                current: 0,
                given: Cell::new(false),
                layer: 0,
                layer_size: (0, 0),
                dst: 0,
                src: 0,
                opaque: 0,
                program: 0,
                space,
                size,
                converter: None,
                targets: Vec::new(),
                imports: Vec::new(),
                frame: 0,
                waited: Cell::new(Duration::ZERO),
            };

            let (width, height) = size;
            compositor.take_turns(1)?;
            glViewport(0, 0, width as i32, height as i32);

            let program = link(FRAGMENT_SHADER)?;
            compositor.program = program;
            glUseProgram(program);
            compositor.dst = glGetUniformLocation(program, c"dst".as_ptr());
            compositor.src = glGetUniformLocation(program, c"src".as_ptr());
            compositor.opaque = glGetUniformLocation(program, c"opaque".as_ptr());

            let mut vertex_array = 0;
            glGenVertexArrays(1, &mut vertex_array);
            glBindVertexArray(vertex_array);
            glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
            Ok(compositor)
        }
    }

    /// Has the pictures go to `count` textures in turn. An encoder that reads
    /// the textures themselves does so some time after it got a picture, and
    /// the next one must not be drawn over it meanwhile.
    pub fn take_turns(&mut self, count: usize) -> Result<(), String> {
        let (width, height) = self.size;
        // The last picture stays.
        self.pictures.rotate_left(self.current);
        self.current = 0;
        self.given.set(false);
        // SAFETY: the context made current in `new` is still current on this
        // thread. What is deleted is in no other place.
        unsafe {
            while self.pictures.len() > count {
                if let Some(picture) = self.pictures.pop() {
                    free_picture(&picture);
                }
            }
            while self.pictures.len() < count {
                let (mut texture, mut framebuffer) = (0, 0);
                glGenTextures(1, &mut texture);
                glBindTexture(GL_TEXTURE_2D, texture);
                glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, width as i32, height as i32, 0, GL_RGBA, GL_UNSIGNED_BYTE, ptr::null());
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
                glGenFramebuffers(1, &mut framebuffer);
                self.pictures.push((texture, framebuffer));
                glBindFramebuffer(GL_FRAMEBUFFER, framebuffer);
                glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, texture, 0);
                if glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE {
                    return Err("cannot create capture framebuffer".to_string());
                }
            }
            glBindFramebuffer(GL_FRAMEBUFFER, self.framebuffer());
        }
        Ok(())
    }

    /// Goes on to the next texture if the encoder may still read this one.
    fn turn(&mut self) {
        if self.given.take() {
            self.current = (self.current + 1) % self.pictures.len();
            // SAFETY: the context made current in `new` is still current on this thread.
            unsafe { glBindFramebuffer(GL_FRAMEBUFFER, self.framebuffer()) };
        }
    }

    /// OpenGL names of the textures that the pictures go to.
    pub fn textures(&self) -> Vec<u32> {
        self.pictures.iter().map(|(texture, _)| *texture).collect()
    }

    /// Which of the textures holds the last picture. The next picture goes to
    /// another one, if there are more.
    pub fn give(&self) -> usize {
        self.given.set(true);
        self.current
    }

    /// Takes the last picture back, which the encoder leaves out after all:
    /// the next picture goes over it. It must be one that was drawn and
    /// given once.
    pub fn take_back(&self) {
        self.given.set(false);
    }

    /// OpenGL name of the texture that holds the last picture.
    pub fn texture(&self) -> u32 {
        self.pictures[self.current].0
    }

    fn framebuffer(&self) -> u32 {
        self.pictures[self.current].1
    }

    /// Size of that texture.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Writes the picture into the encoder's picture `id`. When that is new,
    /// `find` is asked to call its argument with the memory it is in. All of it
    /// is written once the fence is passed.
    pub fn convert(&mut self, id: usize, find: impl FnOnce(&mut dyn FnMut([Memory; 2]) -> Result<(), String>) -> Result<(), String>) -> Result<Fence, String> {
        if !self.targets.iter().any(|target| target.id == id) {
            find(&mut |memory| {
                let target = self.target(id, memory)?;
                self.targets.push(target);
                Ok(())
            })?;
        }
        let framebuffers = self.targets.iter().find(|target| target.id == id).map(|target| target.framebuffers).ok_or("the encoder's picture is not there")?;
        // SAFETY: the context made current in `new` is still current on this
        // thread, and everything drawn with belongs to it.
        unsafe {
            let (program, colors) = match self.converter {
                Some(converter) => converter,
                None => {
                    let program = link(CONVERT_SHADER)?;
                    glUseProgram(program);
                    // All of the picture, over all of the target.
                    glUniform4f(glGetUniformLocation(program, c"dst".as_ptr()), -1.0, -1.0, 1.0, 1.0);
                    glUniform4f(glGetUniformLocation(program, c"src".as_ptr()), 0.0, 0.0, 1.0, 1.0);
                    *self.converter.insert((program, glGetUniformLocation(program, c"colors".as_ptr())))
                }
            };
            glUseProgram(program);
            glBindTexture(GL_TEXTURE_2D, self.texture());
            glDisable(GL_BLEND);
            for (index, framebuffer) in framebuffers.into_iter().enumerate() {
                let half = 1 << index;
                glBindFramebuffer(GL_FRAMEBUFFER, framebuffer);
                glViewport(0, 0, self.size.0.div_ceil(half) as i32, self.size.1.div_ceil(half) as i32);
                glUniform1f(colors, index as f32);
                glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
            }
            glBindFramebuffer(GL_FRAMEBUFFER, self.framebuffer());
            glViewport(0, 0, self.size.0 as i32, self.size.1 as i32);
            glUseProgram(self.program);
            let fence = glFenceSync(GL_SYNC_GPU_COMMANDS_COMPLETE, 0);
            glFlush();
            if fence.is_null() { Err("OpenGL cannot tell when a picture is drawn".to_string()) } else { Ok(Fence(fence)) }
        }
    }

    /// Makes the encoder's picture in `memory` something to draw into.
    fn target(&self, id: usize, memory: [Memory; 2]) -> Result<Target, String> {
        let mut target = Target { id, images: [ptr::null_mut(); 2], textures: [0; 2], framebuffers: [0; 2] };
        for (index, Memory { fd, offset, pitch, modifier }) in memory.into_iter().enumerate() {
            let half = 1 << index;
            let [fd_name, offset_name, pitch_name, modifier_lo, modifier_hi] = EGL_DMA_BUF_PLANE[0];
            let mut attribs = vec![EGL_WIDTH, self.size.0.div_ceil(half) as isize, EGL_HEIGHT, self.size.1.div_ceil(half) as isize];
            attribs.extend([EGL_LINUX_DRM_FOURCC_EXT, NV12_PLANES[index] as isize, fd_name, fd as isize, offset_name, offset, pitch_name, pitch]);
            if modifier != MODIFIER_INVALID {
                attribs.extend([modifier_lo, (modifier & 0xffff_ffff) as isize, modifier_hi, (modifier >> 32) as isize]);
            }
            attribs.push(EGL_NONE);
            // SAFETY: the context is current, the attribute list is EGL_NONE
            // terminated, and EGL keeps the memory without the descriptor.
            let error = unsafe {
                target.images[index] = eglCreateImage(self.display, ptr::null_mut(), EGL_LINUX_DMA_BUF_EXT, ptr::null_mut(), attribs.as_ptr());
                if target.images[index].is_null() {
                    Some(format!("EGL error {:#x}", eglGetError()))
                } else {
                    glGenTextures(1, &mut target.textures[index]);
                    glBindTexture(GL_TEXTURE_2D, target.textures[index]);
                    (self.image_target)(GL_TEXTURE_2D, target.images[index]);
                    glGenFramebuffers(1, &mut target.framebuffers[index]);
                    glBindFramebuffer(GL_FRAMEBUFFER, target.framebuffers[index]);
                    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, target.textures[index], 0);
                    let status = glCheckFramebufferStatus(GL_FRAMEBUFFER);
                    glBindFramebuffer(GL_FRAMEBUFFER, self.framebuffer());
                    (status != GL_FRAMEBUFFER_COMPLETE).then(|| format!("GL status {status:#x}"))
                }
            };
            if let Some(error) = error {
                self.free(&target);
                return Err(format!("cannot draw into the encoder's picture ({error})"));
            }
        }
        Ok(target)
    }

    fn free(&self, target: &Target) {
        // SAFETY: the handles belong to the target and are released once. A
        // name of 0 is ignored.
        unsafe {
            glDeleteFramebuffers(2, target.framebuffers.as_ptr());
            glDeleteTextures(2, target.textures.as_ptr());
            for image in target.images.into_iter().filter(|image| !image.is_null()) {
                eglDestroyImage(self.display, image);
            }
        }
    }

    /// Returns the texture for the buffer of `plane`, importing the buffer
    /// when it has not been seen recently.
    fn import(&mut self, plane: Plane) -> Result<u32, String> {
        let meta = &plane.meta;
        let inode = inode(plane.fds.first().ok_or("screen buffer without memory")?)?;
        let layout = layout(meta);
        if let Some(import) = self.imports.iter_mut().find(|import| import.inode == inode && import.layout == layout) {
            import.last_used = self.frame;
            return Ok(import.texture);
        }

        let mut attribs: Vec<isize> = vec![EGL_WIDTH, meta.width as isize, EGL_HEIGHT, meta.height as isize, EGL_LINUX_DRM_FOURCC_EXT, meta.fourcc as isize];
        for (object, fd) in plane.fds.iter().enumerate() {
            let [fd_name, offset_name, pitch_name, modifier_lo, modifier_hi] = EGL_DMA_BUF_PLANE[object];
            attribs.extend([fd_name, fd.as_raw_fd() as isize]);
            attribs.extend([offset_name, meta.offsets[object] as isize]);
            attribs.extend([pitch_name, meta.pitches[object] as isize]);
            if meta.modifier != MODIFIER_INVALID {
                attribs.extend([modifier_lo, (meta.modifier & 0xffff_ffff) as isize]);
                attribs.extend([modifier_hi, (meta.modifier >> 32) as isize]);
            }
        }
        attribs.push(EGL_NONE);

        // SAFETY: the context made current in `new` is still current on this
        // thread, and the attribute list is EGL_NONE terminated.
        unsafe {
            let image = eglCreateImage(self.display, ptr::null_mut(), EGL_LINUX_DMA_BUF_EXT, ptr::null_mut(), attribs.as_ptr());
            if image.is_null() {
                return Err(format!("cannot import screen buffer (EGL error {:#x})", eglGetError()));
            }
            let mut texture = 0;
            glGenTextures(1, &mut texture);
            glBindTexture(GL_TEXTURE_2D, texture);
            (self.image_target)(GL_TEXTURE_2D, image);
            let error = glGetError();
            if error != GL_NO_ERROR {
                glDeleteTextures(1, &texture);
                eglDestroyImage(self.display, image);
                return Err(format!("cannot use screen buffer as texture (GL error {error:#x})"));
            }
            smooth_texture();
            self.imports.push(Import { inode, layout, _fds: plane.fds, image, texture, last_used: self.frame });
            Ok(texture)
        }
    }

    /// Makes the next picture cover `size` pixels from `at` on, where the whole
    /// frame has `whole` pixels.
    ///
    /// # Safety
    /// The context made in `new` is current on this thread.
    unsafe fn place(&self, whole: (u32, u32), at: (f32, f32), size: (f32, f32)) {
        let (width, height) = (whole.0 as f32, whole.1 as f32);
        // SAFETY: the caller vouches for the context.
        unsafe {
            glUniform4f(
                self.dst,
                at.0 / width * 2.0 - 1.0,
                at.1 / height * 2.0 - 1.0,
                (at.0 + size.0) / width * 2.0 - 1.0,
                (at.1 + size.1) / height * 2.0 - 1.0,
            );
        }
    }

    /// Draws `planes` bottom to top. The first plane is drawn opaque, later
    /// ones are blended with their (premultiplied) alpha.
    pub fn draw(&mut self, planes: Vec<Plane>) -> Result<(), String> {
        self.frame += 1;
        self.turn();
        if !planes.first().is_some_and(|plane| covers(&plane.meta, self.space)) {
            // SAFETY: the context made current in `new` is still current on this thread.
            unsafe {
                glClearColor(0.0, 0.0, 0.0, 1.0);
                glClear(GL_COLOR_BUFFER_BIT);
            }
        }
        for (index, plane) in planes.into_iter().enumerate() {
            let meta = plane.meta;
            let texture = self.import(plane)?;
            let (fb_width, fb_height) = (meta.width as f32, meta.height as f32);
            let blend = index > 0 && has_alpha(meta.fourcc);
            // SAFETY: as above, and `texture` is a live texture of this context.
            unsafe {
                glBindTexture(GL_TEXTURE_2D, texture);
                self.place(self.space, (meta.crtc_x as f32, meta.crtc_y as f32), (meta.crtc_w as f32, meta.crtc_h as f32));
                glUniform4f(
                    self.src,
                    meta.src_x as f32 / fb_width,
                    meta.src_y as f32 / fb_height,
                    (meta.src_x + meta.src_w) as f32 / fb_width,
                    (meta.src_y + meta.src_h) as f32 / fb_height,
                );
                glUniform1f(self.opaque, if blend { 0.0 } else { 1.0 });
                if blend {
                    glEnable(GL_BLEND);
                } else {
                    glDisable(GL_BLEND);
                }
                glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
            }
        }

        // Release buffers the compositor has stopped showing.
        let (frame, display) = (self.frame, self.display);
        self.imports.retain(|import| {
            let keep = import.last_used + IMPORT_KEEP_FRAMES > frame;
            if !keep {
                // SAFETY: both handles belong to this import and are released once.
                unsafe {
                    glDeleteTextures(1, &import.texture);
                    eglDestroyImage(display, import.image);
                }
            }
            keep
        });
        Ok(())
    }

    /// Starts to copy the part of the last picture that `(x, y, width, height)`
    /// of the screen went to, and does not wait for it.
    pub fn read(&self, (x, y, width, height): (i32, i32, u32, u32)) -> Result<Reading, String> {
        // The part in pixels of the texture, without edges that it shares with
        // what is around it.
        let span = |at: i32, length: u32, space: u32, size: u32| {
            let scaled = |place: i64| place.clamp(0, space.into()) as f64 * f64::from(size) / f64::from(space);
            let (start, end) = (scaled(at.into()).ceil() as i32, scaled(i64::from(at) + i64::from(length)).floor() as i32);
            (start, end - start)
        };
        let ((left, wide), (top, high)) = (span(x, width, self.space.0, self.size.0), span(y, height, self.space.1, self.size.1));
        if wide <= 0 || high <= 0 {
            return Err("the picture is empty".to_string());
        }
        let size = (wide as usize, high as usize);
        // SAFETY: the context made current in `new` is still current on this
        // thread. The buffer has room for four bytes for each pixel, and those
        // rows need no padding.
        unsafe {
            failed();
            let mut buffer = 0;
            glGenBuffers(1, &mut buffer);
            glBindBuffer(GL_PIXEL_PACK_BUFFER, buffer);
            glBufferData(GL_PIXEL_PACK_BUFFER, (size.0 * size.1 * 4) as isize, ptr::null(), GL_STREAM_READ);
            glBindFramebuffer(GL_FRAMEBUFFER, self.framebuffer());
            glReadPixels(left, top, wide, high, GL_RGBA, GL_UNSIGNED_BYTE, ptr::null_mut());
            glBindBuffer(GL_PIXEL_PACK_BUFFER, 0);
            let fence = glFenceSync(GL_SYNC_GPU_COMMANDS_COMPLETE, 0);
            glFlush();
            if failed() || fence.is_null() {
                glDeleteBuffers(1, &buffer);
                if !fence.is_null() {
                    drop(Fence(fence));
                }
                return Err("the graphics card did not hand out the picture".to_string());
            }
            Ok(Reading { buffer, fence: Fence(fence), size })
        }
    }

    /// Hands everything drawn so far to the graphics card, and returns a mark
    /// behind it. `None` when the card gives none.
    pub fn mark(&self) -> Option<Fence> {
        // SAFETY: the context made current in `new` is still current on this thread.
        let fence = unsafe { glFenceSync(GL_SYNC_GPU_COMMANDS_COMPLETE, 0) };
        if fence.is_null() {
            return None;
        }
        // SAFETY: as above. Without the flush the card may not start.
        unsafe { glFlush() };
        Some(Fence(fence))
    }

    /// Waits until the graphics card has drawn everything asked so far, no
    /// longer than `within`. False when it has not by then.
    ///
    /// A game loses frame rate while a recorder waits like this for every
    /// picture, so only a picture that is needed at once is waited for.
    pub fn drawn(&self, within: Duration) -> bool {
        let Some(fence) = self.mark() else { return false };
        let waited = fence.awaited_after(nap(self.waited.get()), within);
        self.waited.set(waited.unwrap_or(within));
        waited.is_some()
    }

    /// Draws a moving test pattern instead of the screen. Used to check the
    /// encode path on machines where screen capture is not set up yet.
    pub fn draw_test_pattern(&mut self, frame: u64) {
        self.turn();
        let (width, height) = self.size;
        let bar_width = (width / 8).max(1);
        let x = (frame * 8 % (width - bar_width).max(1) as u64) as i32;
        // SAFETY: the context made current in `new` is still current.
        unsafe {
            glClearColor(0.1, 0.2, 0.4, 1.0);
            glClear(GL_COLOR_BUFFER_BIT);
            glEnable(GL_SCISSOR_TEST);
            // Scissor row 0 is the first memory row, which is the top of the video.
            glScissor(x, 0, bar_width as i32, (height / 4) as i32);
            glClearColor(1.0, 0.8, 0.0, 1.0);
            glClear(GL_COLOR_BUFFER_BIT);
            glDisable(GL_SCISSOR_TEST);
            glFlush();
        }
    }
}

impl nvr_core::inputs::Compositor for Compositor {
    /// Lays a picture of `size` pixels over the frame, with its top left
    /// corner at `at`. `pixels` are premultiplied, with blue in the lowest
    /// byte. Without them the picture of the last call is used again. With
    /// them comes the part that differs from it.
    fn draw_over(&mut self, pixels: Option<(&Vec<u32>, [usize; 4])>, size: (i32, i32), at: (i32, i32)) {
        // SAFETY: the context made current in `new` is still current on this
        // thread, and the assertions keep the upload inside `pixels`.
        unsafe {
            if self.layer == 0 {
                glGenTextures(1, &mut self.layer);
                glBindTexture(GL_TEXTURE_2D, self.layer);
                smooth_texture();
            }
            glBindTexture(GL_TEXTURE_2D, self.layer);
            if let Some((pixels, [left, top, width, height])) = pixels {
                assert_eq!(pixels.len(), size.0 as usize * size.1 as usize);
                assert!(left + width <= size.0 as usize && top + height <= size.1 as usize);
                if self.layer_size != size {
                    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, size.0, size.1, 0, GL_BGRA, GL_UNSIGNED_BYTE, pixels.as_ptr().cast());
                    self.layer_size = size;
                } else {
                    // The part's rows lie as far apart as those of the picture.
                    glPixelStorei(GL_UNPACK_ROW_LENGTH, size.0);
                    let first = pixels[top * size.0 as usize + left..].as_ptr();
                    glTexSubImage2D(GL_TEXTURE_2D, 0, left as i32, top as i32, width as i32, height as i32, GL_BGRA, GL_UNSIGNED_BYTE, first.cast());
                    glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
                }
            }
            self.place(self.size, (at.0 as f32, at.1 as f32), (size.0 as f32, size.1 as f32));
            glUniform4f(self.src, 0.0, 0.0, 1.0, 1.0);
            glUniform1f(self.opaque, 0.0);
            glEnable(GL_BLEND);
            glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
        }
    }
}

impl Drop for Compositor {
    fn drop(&mut self) {
        // SAFETY: the handles were created in `new` and are released once.
        unsafe {
            for import in &self.imports {
                glDeleteTextures(1, &import.texture);
                eglDestroyImage(self.display, import.image);
            }
            for target in &self.targets {
                self.free(target);
            }
            for picture in &self.pictures {
                free_picture(picture);
            }
            glDeleteTextures(1, &self.layer);
            eglMakeCurrent(self.display, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
            eglDestroyContext(self.display, self.context);
            eglTerminate(self.display);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use nvr_core::config::{Colors, InputOverlay};
    use nvr_core::inputs::layout::Layout;
    use nvr_core::inputs::{Overlay, Reader, Shown, State};
    use nvr_input_helper::bit;

    use super::*;
    use crate::card::Card;
    use crate::config::Config;
    use crate::encoder::Encoder;
    use crate::gbm::{Buffer, Gbm};
    use crate::mux::Writer;
    use crate::ring::Packet;
    use crate::size::video_size;

    /// A reader that nothing reports to: the test says what the overlay shows.
    struct Nobody(Mutex<State>);

    impl Reader for Nobody {
        fn state(&self) -> &Mutex<State> {
            &self.0
        }
    }

    /// `buffer` as a plane at `at` on the screen.
    fn plane(buffer: &Buffer, at: (i32, i32)) -> Plane {
        let meta = PlaneMeta {
            objects: 1,
            width: buffer.width,
            height: buffer.height,
            fourcc: buffer.fourcc,
            modifier: buffer.modifier,
            pitches: [buffer.stride, 0, 0, 0],
            offsets: [buffer.offset, 0, 0, 0],
            crtc_x: at.0,
            crtc_y: at.1,
            crtc_w: buffer.width,
            crtc_h: buffer.height,
            src_x: 0,
            src_y: 0,
            src_w: buffer.width,
            src_h: buffer.height,
        };
        Plane { meta, fds: vec![buffer.fd().try_clone().unwrap()] }
    }

    /// Fills `buffer` with `color` and with bars that lie further right for each
    /// `step`.
    fn paint(compositor: &mut Compositor, buffer: &Buffer, color: [f32; 4], step: u32) {
        let texture = compositor.import(plane(buffer, (0, 0))).unwrap();
        let (width, height) = (buffer.width as i32, buffer.height as i32);
        // SAFETY: the context of the compositor is current, and what is bound
        // here is bound back or deleted before the end.
        unsafe {
            let mut framebuffer = 0;
            glGenFramebuffers(1, &mut framebuffer);
            glBindFramebuffer(GL_FRAMEBUFFER, framebuffer);
            glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, texture, 0);
            assert_eq!(glCheckFramebufferStatus(GL_FRAMEBUFFER), GL_FRAMEBUFFER_COMPLETE);
            glViewport(0, 0, width, height);
            glClearColor(color[0], color[1], color[2], color[3]);
            glClear(GL_COLOR_BUFFER_BIT);
            glEnable(GL_SCISSOR_TEST);
            for bar in 0..12 {
                let shade = bar as f32 / 12.0;
                glScissor((bar * width / 12 + step as i32 * width / 48) % width, bar * height / 12, width / 24, height / 12);
                glClearColor(shade * color[3], (1.0 - shade) * color[3], 0.5 * color[3], color[3]);
                glClear(GL_COLOR_BUFFER_BIT);
            }
            glDisable(GL_SCISSOR_TEST);
            glBindFramebuffer(GL_FRAMEBUFFER, compositor.framebuffer());
            glViewport(0, 0, compositor.size.0 as i32, compositor.size.1 as i32);
            glDeleteFramebuffers(1, &framebuffer);
        }
    }

    /// The time this thread has had the processor.
    fn busy() -> Duration {
        let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: the call fills in the one struct.
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
        Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
    }

    /// The time the graphics card has drawn, and done other work, for this
    /// process, where the driver says so, as Intel's does.
    fn card_busy() -> [Duration; 2] {
        let mut clients = std::collections::BTreeMap::new();
        for file in std::fs::read_dir("/proc/self/fdinfo").into_iter().flatten().flatten() {
            let text = std::fs::read_to_string(file.path()).unwrap_or_default();
            let Some(client) = text.lines().find_map(|line| line.strip_prefix("drm-client-id:")) else { continue };
            let used = |drawing: bool| -> u64 {
                let engines = text.lines().filter(|line| line.starts_with("drm-engine-") && line.ends_with(" ns") && line.starts_with("drm-engine-render:") == drawing);
                engines.filter_map(|line| line.split_whitespace().nth(1)?.parse::<u64>().ok()).sum()
            };
            clients.insert(client.trim().to_string(), [used(true), used(false)]);
        }
        [0, 1].map(|part| Duration::from_nanos(clients.values().map(|used| used[part]).sum()))
    }

    /// Draws a made-up picture that moves, with a cursor and the input overlay
    /// over it, and encodes it on the card in `NVR_TEST_CARD`, such as
    /// `/dev/dri/card1`. Writes the video to `NVR_TEST_FILE`, and says what a
    /// frame took.
    #[test]
    #[ignore = "needs a graphics card"]
    fn a_moving_picture_is_drawn_and_encoded() {
        let Ok(card) = std::env::var("NVR_TEST_CARD") else { return };
        let (screen, fps, frames) = ((1920, 1080), 60, 300);
        let known = Card::new(&card);
        let size = video_size(screen, known.is_integrated());
        let mut compositor = Compositor::new(&card, screen, size).unwrap();
        let mut encoder = Encoder::new(&Config::default(), &known, &mut compositor, fps).unwrap();

        const XR24: u32 = u32::from_le_bytes(*b"XR24");
        const AR24: u32 = u32::from_le_bytes(*b"AR24");
        let device = Gbm::load().unwrap().device(std::fs::metadata(&card).unwrap().rdev()).unwrap();
        // A game that takes turns with a few buffers.
        let pictures: Vec<Buffer> = (0..4).map(|_| device.buffer(screen.0, screen.1, XR24, &[]).unwrap()).collect();
        for (step, picture) in pictures.iter().enumerate() {
            paint(&mut compositor, picture, [0.1, 0.2, 0.4, 1.0], step as u32);
        }
        let cursor = device.buffer(64, 64, AR24, &[]).unwrap();
        paint(&mut compositor, &cursor, [0.5, 0.25, 0.0, 0.5], 0);

        let setting = InputOverlay { position: [2, 97], colors: Colors::STANDARD, own_track: false, layout: Ok(Arc::new(Layout::built_in())) };
        let mut inputs = Overlay::new(size.0, size.1);
        assert_eq!(inputs.follow(Some(&setting), |_| Ok(Nobody(Mutex::default()))), None);

        let mut packets = Vec::new();
        let mut sink = |pts: i64, key: bool, data: &[u8]| packets.push(Packet { time_us: pts * 1_000_000 / fps as i64, pts, duration: 1, key, data: Arc::from(data) });
        // The processor time of drawing, of the overlay and of encoding.
        let mut parts = [Duration::ZERO; 3];
        let (start, card_before) = (Instant::now(), card_busy());
        for frame in 0..frames {
            // As a recording does it, unless the test is to go as fast as it can.
            if std::env::var_os("NVR_TEST_AT_ONCE").is_none() {
                std::thread::sleep((Duration::from_secs(1) * frame / fps).saturating_sub(start.elapsed()));
            }
            let mut last = busy();
            let mut part = |part: usize| parts[part] += busy() - std::mem::replace(&mut last, busy());
            let at = ((frame * 8 % 1800) as i32, (frame * 4 % 1000) as i32);
            compositor.draw(vec![plane(&pictures[frame as usize % pictures.len()], (0, 0)), plane(&cursor, at)]).unwrap();
            part(0);
            // W for a while, then the left button with it, and a mouse that
            // moves all the time.
            let held = [(17, 20..120), (0x110, 60..200)].into_iter().filter(|(_, during)| during.contains(&frame)).filter_map(|(code, _)| bit(code)).sum();
            let shown = Shown { inputs: held, motion: [(frame % 100) as i8 - 50, (frame % 60) as i8 - 30] };
            inputs.lay(&mut compositor, setting.position, setting.colors, Some(shown));
            part(1);
            encoder.encode(Some(&mut compositor), frame.into(), &mut sink).unwrap();
            part(2);
        }
        let (took, busy, card) = (start.elapsed(), parts.map(|part| part / frames), card_busy());
        let [drawing, other] = [0, 1].map(|part| (card[part] - card_before[part]) / frames);
        // The pictures that the card was still drawing.
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(5));
            encoder.encode(None, 0, &mut sink).unwrap();
        }
        let bytes: usize = packets.iter().map(|packet| packet.data.len()).sum();
        eprintln!("{frames} frames in {took:?}. Processor for each: {busy:?} to draw, for the overlay and to encode. Card: {drawing:?} to draw and {other:?} for the rest. {} packets, {bytes} bytes", packets.len());
        assert!(packets.len() as u32 + 8 > frames, "only {} packets", packets.len());
        if let Ok(file) = std::env::var("NVR_TEST_FILE") {
            let mut writer = Writer::open(&packets[0], &encoder.params().unwrap(), fps, &[], Path::new(&file), false).unwrap();
            packets.iter().for_each(|packet| writer.video(packet).unwrap());
            writer.finish().unwrap();
        }
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn a_screenshot_shows_its_part_the_right_way_up_and_without_the_overlay() {
        let Ok(card) = std::env::var("NVR_TEST_CARD") else { return };
        let mut compositor = Compositor::new(&card, (1280, 720), (640, 360)).unwrap();
        // The encoder reads the pictures in turn.
        compositor.take_turns(3).unwrap();
        let setting = InputOverlay { position: [0, 0], colors: Colors::STANDARD, own_track: false, layout: Ok(Arc::new(Layout::built_in())) };
        let mut inputs = Overlay::new(640, 360);
        assert_eq!(inputs.follow(Some(&setting), |_| Ok(Nobody(Mutex::default()))), None);
        let wait = |reading: Reading| loop {
            if let Some(picture) = reading.done() {
                break picture.unwrap();
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        // Cards round the 25.5 of the ground in both ways.
        let color = |pixel: &[u8]| if pixel[0] == 25 { [26, pixel[1], pixel[2]] } else { [pixel[0], pixel[1], pixel[2]] };
        let at = |picture: &Picture, x: usize, y: usize| color(&picture.pixels[y * picture.stride + x * 4..]);
        let (bar, ground) = ([255, 204, 0], [26, 51, 102]);
        for _ in 0..4 {
            // A bar of 80 by 90 pixels in the top left corner.
            compositor.draw_test_pattern(0);
            let (whole, part) = (compositor.read((0, 0, 1280, 720)).unwrap(), compositor.read((101, 60, 1000, 600)).unwrap());
            inputs.lay(&mut compositor, setting.position, setting.colors, Some(Shown { inputs: 0, motion: [0, 0] }));
            let laid = wait(compositor.read((0, 0, 1280, 720)).unwrap());
            compositor.give();
            let (whole, part) = (wait(whole), wait(part));
            assert_eq!((whole.width, whole.height, part.width, part.height), (640, 360, 499, 300));
            assert_eq!([at(&whole, 5, 5), at(&whole, 79, 89), at(&whole, 80, 5), at(&whole, 5, 90), at(&whole, 5, 355)], [bar, bar, ground, ground, ground]);
            assert_eq!([at(&part, 0, 0), at(&part, 28, 59), at(&part, 29, 0), at(&part, 0, 60)], [bar, bar, ground, ground]);
            assert!(whole.pixels.chunks(4).all(|pixel| [bar, ground].contains(&color(pixel))), "the overlay is on it");
            assert!(laid.pixels != whole.pixels, "the overlay was laid over the frame");
        }
        assert!(compositor.read((1280, 0, 10, 10)).is_err() && compositor.read((0, 0, 1, 1)).is_err());
    }

    /// Keeps the card in `NVR_TEST_CARD` as busy as a heavy game does, for
    /// `NVR_TEST_SECONDS`, and says how many pictures it drew in each.
    #[test]
    #[ignore = "needs a graphics card"]
    fn a_card_is_kept_busy() {
        let Ok(card) = std::env::var("NVR_TEST_CARD") else { return };
        let seconds = std::env::var("NVR_TEST_SECONDS").ok().and_then(|seconds| seconds.parse().ok()).unwrap_or(10);
        let compositor = Compositor::new(&card, (1920, 1080), (1920, 1080)).unwrap();
        // SAFETY: the context of the compositor is current on this thread.
        unsafe {
            let mut texture = 0;
            glGenTextures(1, &mut texture);
            glBindTexture(GL_TEXTURE_2D, texture);
            glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, 1920, 1080, 0, GL_RGBA, GL_UNSIGNED_BYTE, ptr::null());
            smooth_texture();
            compositor.place((1, 1), (0.0, 0.0), (1.0, 1.0));
            glUniform4f(compositor.src, 0.0, 0.0, 1.0, 1.0);
            glUniform1f(compositor.opaque, 0.0);
            glEnable(GL_BLEND);
            let picture = |layers: u32| {
                (0..layers).for_each(|_| glDrawArrays(GL_TRIANGLE_STRIP, 0, 4));
                let fence = Fence(glFenceSync(GL_SYNC_GPU_COMMANDS_COMPLETE, 0));
                glFlush();
                assert!(fence.passed(Duration::from_secs(5)));
            };
            // As many layers as make about 60 pictures a second.
            let start = Instant::now();
            (0..20).for_each(|_| picture(20));
            let layers = (20.0 / 60.0 / (start.elapsed().as_secs_f64() / 20.0)).round().max(1.0) as u32;
            eprintln!("{layers} layers a picture");
            for second in 0..seconds {
                let (start, mut pictures) = (Instant::now(), 0);
                while start.elapsed() < Duration::from_secs(1) {
                    picture(layers);
                    pictures += 1;
                }
                eprintln!("second {second}: {pictures} pictures");
            }
            glDeleteTextures(1, &texture);
        }
    }

    #[test]
    fn only_a_plane_over_the_whole_screen_covers_it() {
        let plane = |x, y, w, h| PlaneMeta { crtc_x: x, crtc_y: y, crtc_w: w, crtc_h: h, ..Default::default() };
        assert!(covers(&plane(0, 0, 2560, 1440), (2560, 1440)));
        assert!(covers(&plane(-10, 0, 2600, 1440), (2560, 1440)));
        assert!(!covers(&plane(0, 0, 2560, 1439), (2560, 1440)));
        assert!(!covers(&plane(1, 0, 2560, 1440), (2560, 1440)));
        assert!(!covers(&plane(320, 0, 1920, 1440), (2560, 1440)));
    }

    #[test]
    fn the_first_nap_follows_the_last_picture_within_limits() {
        assert_eq!(nap(Duration::ZERO), DRAWN_CHECK);
        assert_eq!(nap(Duration::from_micros(1000)), Duration::from_micros(750));
        assert_eq!(nap(Duration::from_secs(1)), LONGEST_NAP);
    }

    #[test]
    fn alpha_formats_are_recognised() {
        assert!(has_alpha(u32::from_le_bytes(*b"AR24")));
        assert!(has_alpha(u32::from_le_bytes(*b"AB30")));
        assert!(has_alpha(u32::from_le_bytes(*b"RA24")));
        assert!(!has_alpha(u32::from_le_bytes(*b"XR24")));
        assert!(!has_alpha(u32::from_le_bytes(*b"XB30")));
    }
}
