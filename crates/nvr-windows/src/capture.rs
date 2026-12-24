//! The picture of one window or of a whole display, from Windows.Graphics.Capture.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Foundation::Metadata::ApiInformation;
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::IsWindow;
use windows::core::{HSTRING, Interface};

use crate::gpu::Gpu;
use crate::log;

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;

/// One holds the picture that is drawn, one takes the next, and one is for the
/// time between: with two, busy graphics lose a quarter of a game's pictures.
const BUFFERS: i32 = 3;

/// Units of a `TimeSpan` in a second.
const TICKS_PER_SEC: i64 = 10_000_000;

/// What is captured, by its handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    Window(isize),
    Display(isize),
}

/// A running capture.
pub struct Capture {
    subject: Subject,
    /// Set by Windows once the subject cannot be captured any more.
    ended: Arc<AtomicBool>,
    device: IDirect3DDevice,
    /// Kept for its event.
    _item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    /// Size of the pool's textures.
    size: SizeInt32,
    /// The newest frame. Windows writes the next picture into its texture as
    /// soon as it is released.
    frame: Option<Direct3D11CaptureFrame>,
}

impl Subject {
    fn word(self) -> &'static str {
        match self {
            Self::Window(_) => "window",
            Self::Display(_) => "display",
        }
    }
}

impl Capture {
    pub fn start(gpu: &Gpu, subject: Subject, fps: u32) -> Result<Self, String> {
        let fail = |error: windows::core::Error| format!("cannot capture the {}: {error}", subject.word());
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(fail)?;
        // SAFETY: a handle of something that is gone is answered with an error.
        let item: GraphicsCaptureItem = match subject {
            Subject::Window(window) => unsafe { interop.CreateForWindow(HWND(window as *mut _)) },
            Subject::Display(monitor) => unsafe { interop.CreateForMonitor(HMONITOR(monitor as *mut _)) },
        }
        .map_err(fail)?;
        let ended = Arc::new(AtomicBool::new(false));
        let flag = ended.clone();
        item.Closed(&TypedEventHandler::new(move |_, _| {
            flag.store(true, Ordering::Relaxed);
            Ok(())
        }))
        .map_err(fail)?;

        let dxgi: IDXGIDevice = gpu.device.cast().map_err(fail)?;
        // SAFETY: the device is alive.
        let device: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }.and_then(|device| device.cast()).map_err(fail)?;
        let size = item.Size().map_err(fail)?;
        // Free-threaded, because the video thread has no message loop.
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, FORMAT, BUFFERS, size).map_err(fail)?;
        let session = pool.CreateCaptureSession(&item).map_err(fail)?;
        let capture = Self { subject, ended, device, _item: item, pool, session, size, frame: None };

        let session = &capture.session;
        session.SetIsCursorCaptureEnabled(true).map_err(fail)?;
        optional("IsBorderRequired", || session.SetIsBorderRequired(false));
        // Many more pictures than the clip has frames would only cost the game
        // FPS. Half a frame time and not a whole one, since pictures come with
        // the refreshes of the monitor: at 144 Hz, a whole one of 60 FPS would
        // leave every third refresh, which is 48 a second.
        // Each picture costs graphics that are a part of the processor more, so
        // there it is 0.6 of one: still enough at 100, 120, 144 and 165 Hz.
        let tenths = if gpu.integrated { 6 } else { 5 };
        optional("MinUpdateInterval", || session.SetMinUpdateInterval(TimeSpan { duration: TICKS_PER_SEC * tenths / (10 * i64::from(fps)) }));
        session.StartCapture().map_err(fail)?;
        Ok(capture)
    }

    /// The newest picture since the last call, and how much of the texture,
    /// from its top left corner, it covers. `None` when it has not
    /// changed. The texture holds this picture until the next one is returned,
    /// also when the capture is dropped before.
    pub fn latest(&mut self) -> Result<Option<(ID3D11Texture2D, (u32, u32))>, String> {
        let word = self.subject.word();
        let fail = |error: windows::core::Error| format!("cannot get the picture of the {word}: {error}");
        let mut newest = None;
        loop {
            match self.pool.TryGetNextFrame() {
                Ok(frame) => newest = Some(frame),
                // No frame is a null result, which arrives as a success code.
                Err(error) if error.code().is_ok() => break,
                Err(error) => return Err(fail(error)),
            }
        }
        let Some(frame) = newest else { return Ok(None) };
        let size = frame.ContentSize().map_err(fail)?;
        let (Ok(width @ 1..), Ok(height @ 1..)) = (u32::try_from(size.Width), u32::try_from(size.Height)) else {
            return Ok(None);
        };
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface().and_then(|surface| surface.cast()).map_err(fail)?;
        // SAFETY: the surface is alive and is a Direct3D 11 texture.
        let texture: ID3D11Texture2D = unsafe { access.GetInterface() }.map_err(fail)?;
        self.frame = Some(frame);
        if size != self.size {
            // From the next picture on. A larger window is cut off in this one.
            self.pool.Recreate(&self.device, FORMAT, BUFFERS, size).map_err(fail)?;
            self.size = size;
        }
        Ok(Some((texture, (width, height))))
    }

    pub fn subject(&self) -> Subject {
        self.subject
    }

    /// Whether the window or display is gone, or Windows ended its capture.
    pub fn closed(&self) -> bool {
        // SAFETY: any value may be asked about.
        let gone = matches!(self.subject, Subject::Window(window) if !unsafe { IsWindow(Some(HWND(window as *mut _))) }.as_bool());
        gone || self.ended.load(Ordering::Relaxed)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // Before the frame is released, so that nothing is written into the
        // last picture any more: the video may go on repeating it.
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// Sets a property of the session that not every Windows has. The recording
/// works without it, so a refusal is only logged.
fn optional(name: &str, set: impl FnOnce() -> windows::core::Result<()>) {
    let class = HSTRING::from("Windows.Graphics.Capture.GraphicsCaptureSession");
    if ApiInformation::IsPropertyPresent(&class, &HSTRING::from(name)).unwrap_or(false)
        && let Err(error) = set()
    {
        log!("Windows refused to set {name} of the capture: {error}");
    }
}
