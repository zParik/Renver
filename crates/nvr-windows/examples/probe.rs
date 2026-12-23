//! Says which of the features Renver needs this computer has, one line each.
//!
//! Every check runs in a process of its own: a driver that crashes or a call
//! that never returns then costs that line only.

use std::io::{BufRead, BufReader};
use std::mem::ManuallyDrop;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use windows::Foundation::Metadata::ApiInformation;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::{COLORREF, HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_NV12, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_NOT_FOUND, IDXGIDevice, IDXGIFactory1,
};
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, FillRect, GetDC, ReleaseDC};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
};
use windows::Win32::System::Com::{BLOB, CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Variant::VT_BLOB;
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, IUnknown, Interface, Ref, implement, w};

/// Why a line says no: an HRESULT, or in words.
type Answer = Result<(), String>;

/// Name of the line, and the check that prints it. The name is used again when
/// the check's process dies before printing.
type Check = (&'static str, fn(&str));

const CHECKS: &[Check] = &[
    ("Windows build", build),
    ("adapters", adapters),
    ("WARP device", |name| say(name, device(D3D_DRIVER_TYPE_WARP).map(drop))),
    ("NV12 texture as render target", nv12),
    ("GraphicsCaptureSession::IsSupported", |name| say(name, capture_supported())),
    ("first frame of own window within 5 s", |name| say(name, first_frame())),
    ("border can be hidden", |name| say(name, hide_border())),
    ("MinUpdateInterval present", |name| say(name, min_update_interval())),
    ("process loopback of own process", |name| say(name, loopback())),
    ("default render device", |name| say(name, default_device(eRender))),
    ("default capture device", |name| say(name, default_device(eCapture))),
];

/// Longer than any wait inside a check, so it only ends one that is stuck.
const CHECK_LIMIT: Duration = Duration::from_secs(20);

fn main() {
    match std::env::args().nth(1).and_then(|arg| arg.parse::<usize>().ok()) {
        Some(index) => {
            // SAFETY: the first call into the Windows Runtime on this thread,
            // which lives until the process ends.
            let started = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
            let (name, check) = CHECKS[index];
            match started {
                Ok(()) => check(name),
                Err(error) => say(name, Err(code(error))),
            }
        }
        None => {
            for (index, (name, _)) in CHECKS.iter().enumerate() {
                let (lines, ended) = run_apart(index);
                for line in &lines {
                    println!("{line}");
                }
                match ended {
                    Ok(()) => {}
                    Err(why) if lines.is_empty() => say(name, Err(why)),
                    // The answer stands: the check failed only while ending.
                    Err(why) => eprintln!("{name}: exit failed after the answer ({why})"),
                }
            }
        }
    }
}

/// Runs one check in a child. Returns what it printed and how it ended.
fn run_apart(index: usize) -> (Vec<String>, Answer) {
    let fail = |error: std::io::Error| error.to_string();
    let spawned = std::env::current_exe().and_then(|program| {
        Command::new(program).arg(index.to_string()).stdout(Stdio::piped()).spawn()
    });
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => return (Vec::new(), Err(fail(error))),
    };
    let (sender, printed) = mpsc::channel();
    if let Some(output) = child.stdout.take() {
        // Read on a thread: whatever a crash leaves holding the pipe open must
        // not stop the probe.
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let _ = sender.send(line);
            }
        });
    }
    let start = Instant::now();
    let ended = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                break match status.code() {
                    Some(0) => Ok(()),
                    // For a crash this is the exception code.
                    code => Err(format!("{:#010x}", code.unwrap_or(-1))),
                };
            }
            Ok(None) if start.elapsed() <= CHECK_LIMIT => thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("timed out after {} s", CHECK_LIMIT.as_secs()));
            }
            Err(error) => break Err(fail(error)),
        }
    };
    let lines = std::iter::from_fn(|| printed.recv_timeout(Duration::from_secs(1)).ok()).collect();
    (lines, ended)
}

fn say(name: &str, answer: Answer) {
    match answer {
        Ok(()) => println!("{name}: yes"),
        Err(why) => println!("{name}: no ({why})"),
    }
}

fn code(error: windows::core::Error) -> String {
    format!("{:#010x}", error.code().0)
}

fn build(name: &str) {
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // RtlGetVersion, because GetVersionEx reports an old Windows to a program
    // without a manifest.
    // SAFETY: the structure is writable and its size field is set.
    let status = unsafe { RtlGetVersion(&mut version) };
    match status.ok() {
        Ok(()) => say(&format!("{name} {}", version.dwBuildNumber), Ok(())),
        Err(error) => say(name, Err(code(error))),
    }
}

fn adapters(name: &str) {
    // SAFETY: no arguments to get wrong.
    let factory: IDXGIFactory1 = match unsafe { CreateDXGIFactory1() } {
        Ok(factory) => factory,
        Err(error) => return say(name, Err(code(error))),
    };
    for index in 0.. {
        // SAFETY: an index past the end is answered with an error.
        let described = unsafe { factory.EnumAdapters1(index) }.and_then(|a| unsafe { a.GetDesc1() });
        match described {
            Ok(desc) => {
                let end = desc.Description.iter().position(|&c| c == 0);
                let model = String::from_utf16_lossy(&desc.Description[..end.unwrap_or(128)]);
                let vendor = desc.VendorId;
                say(&format!("adapter {index} {model} (vendor {vendor:#06x})"), Ok(()));
            }
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => {
                if index == 0 {
                    say(name, Err("none found".into()));
                }
                break;
            }
            Err(error) => {
                say(&format!("adapter {index}"), Err(code(error)));
                break;
            }
        }
    }
}

fn device(driver: D3D_DRIVER_TYPE) -> Result<ID3D11Device, String> {
    let mut device = None;
    // SAFETY: the out pointer is valid; capture needs the BGRA support.
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
    }
    .map_err(code)?;
    device.ok_or_else(|| "no device returned".into())
}

/// The graphics card if there is one, else WARP, so that a machine without one
/// still answers the checks that need a device.
fn any_device() -> Result<(ID3D11Device, &'static str), String> {
    match device(D3D_DRIVER_TYPE_HARDWARE) {
        Ok(device) => Ok((device, "hardware")),
        Err(_) => Ok((device(D3D_DRIVER_TYPE_WARP)?, "WARP")),
    }
}

/// Both planes must take a render target view: the scaler draws into each.
fn nv12(name: &str) {
    let (device, kind) = match any_device() {
        Ok(found) => found,
        Err(why) => return say(name, Err(format!("no D3D11 device, {why}"))),
    };
    say(&format!("{name} on {kind}"), render_to_nv12(&device));
}

fn render_to_nv12(device: &ID3D11Device) -> Answer {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: 1280,
        Height: 720,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
        ..Default::default()
    };
    let mut texture = None;
    // SAFETY: the description and the out pointer are valid.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }.map_err(code)?;
    let texture = texture.ok_or("no texture returned")?;
    for format in [DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM] {
        let view = D3D11_RENDER_TARGET_VIEW_DESC {
            Format: format,
            ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let mut target = None;
        // SAFETY: as above; the texture belongs to this device.
        unsafe { device.CreateRenderTargetView(&texture, Some(&view), Some(&mut target)) }
            .map_err(code)?;
    }
    Ok(())
}

fn capture_supported() -> Answer {
    match GraphicsCaptureSession::IsSupported() {
        Ok(true) => Ok(()),
        Ok(false) => Err("reports unsupported".into()),
        Err(error) => Err(code(error)),
    }
}

/// A capture of a window made for the purpose, not yet started.
struct Capture {
    window: HWND,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    _item: GraphicsCaptureItem,
    _device: IDirect3DDevice,
}

/// The window and the capture objects are left to the end of the process, so
/// that a crash while releasing them cannot come before the answer.
fn capture_own_window() -> Result<ManuallyDrop<Capture>, String> {
    // SAFETY: STATIC is a class every process has, and the strings are constant.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            w!("STATIC"),
            w!("Renver probe"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            100,
            100,
            320,
            240,
            None,
            None,
            None,
            None,
        )
    }
    .map_err(code)?;
    let interop =
        windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(code)?;
    // SAFETY: the window was just made by this thread.
    let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(window) }.map_err(code)?;
    let dxgi: IDXGIDevice = any_device()?.0.cast().map_err(code)?;
    // SAFETY: a live DXGI device.
    let device: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
        .and_then(|d| d.cast())
        .map_err(code)?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        1,
        item.Size().map_err(code)?,
    )
    .map_err(code)?;
    let session = pool.CreateCaptureSession(&item).map_err(code)?;
    Ok(ManuallyDrop::new(Capture { window, pool, session, _item: item, _device: device }))
}

fn first_frame() -> Answer {
    let capture = capture_own_window()?;
    capture.session.StartCapture().map_err(code)?;
    let start = Instant::now();
    let mut colour = 0;
    while start.elapsed() < Duration::from_secs(5) {
        // A window that does not change produces no new frames.
        colour ^= 0x00ff_ffff;
        paint(capture.window, COLORREF(colour));
        match capture.pool.TryGetNextFrame() {
            // Not released either, for the same reason.
            Ok(frame) => {
                std::mem::forget(frame);
                return Ok(());
            }
            // No frame yet is a null result, which arrives as a success code.
            Err(error) if error.code().is_ok() => {}
            Err(error) => return Err(code(error)),
        }
        thread::sleep(Duration::from_millis(16));
    }
    Err("timed out after 5 s".into())
}

/// Handles the window's messages and fills it with one colour.
fn paint(window: HWND, colour: COLORREF) {
    let mut message = MSG::default();
    let area = RECT { left: 0, top: 0, right: 320, bottom: 240 };
    // SAFETY: the window belongs to this thread, and the device context and
    // brush are released in the same block that makes them.
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        let context = GetDC(Some(window));
        let brush = CreateSolidBrush(colour);
        FillRect(context, &area, brush);
        let _ = DeleteObject(brush.into());
        ReleaseDC(Some(window), context);
    }
}

fn session_property(name: &str) -> Answer {
    let present = ApiInformation::IsPropertyPresent(
        &HSTRING::from("Windows.Graphics.Capture.GraphicsCaptureSession"),
        &HSTRING::from(name),
    )
    .map_err(code)?;
    if present { Ok(()) } else { Err(format!("{name} not present")) }
}

fn hide_border() -> Answer {
    session_property("IsBorderRequired")?;
    let capture = capture_own_window().map_err(|why| format!("no capture session, {why}"))?;
    capture.session.SetIsBorderRequired(false).map_err(code)
}

fn min_update_interval() -> Answer {
    session_property("MinUpdateInterval")
}

/// Signals that the audio interface is ready. `implement` makes it agile, which
/// the activation insists on.
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(mpsc::Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(
        &self,
        _: Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// Activates loopback of this process and its children and opens it as 48 kHz
/// stereo float, the form the recorder will ask for.
fn loopback() -> Answer {
    // Neither this nor `property` is ever freed: an activation that times out
    // is still pending, and may read them later.
    let params = Box::leak(Box::new(AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: std::process::id(),
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    }));
    // ManuallyDrop, because dropping a PROPVARIANT frees its blob with
    // CoTaskMemFree, and this blob is not from that allocator.
    let property = Box::leak(Box::new(ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                        pBlobData: std::ptr::from_mut(params).cast(),
                    },
                },
                ..Default::default()
            }),
        },
    })));
    let (sender, done) = mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Activated(sender).into();
    // SAFETY: `property` and the parameters it points at are never freed.
    let operation = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&**property),
            &handler,
        )
    }
    .map_err(code)?;
    done.recv_timeout(Duration::from_secs(5)).map_err(|_| "timed out after 5 s")?;

    let mut result = Default::default();
    let mut interface: Option<IUnknown> = None;
    // SAFETY: both out pointers are valid, and the operation has completed.
    unsafe { operation.GetActivateResult(&mut result, &mut interface) }.map_err(code)?;
    result.ok().map_err(code)?;
    let client: IAudioClient = interface.ok_or("no interface returned")?.cast().map_err(code)?;

    let format = WAVEFORMATEX {
        wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
        nChannels: 2,
        nSamplesPerSec: 48_000,
        nAvgBytesPerSec: 48_000 * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    // SAFETY: the format is complete and lives through the call.
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            // 200 ms, in units of 100 ns.
            2_000_000,
            0,
            &format,
            None,
        )
    }
    .map_err(code)
}

fn default_device(flow: EDataFlow) -> Answer {
    // SAFETY: COM is initialised by RoInitialize.
    let devices: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(code)?;
    // SAFETY: plain call on a live enumerator.
    unsafe { devices.GetDefaultAudioEndpoint(flow, eConsole) }.map(drop).map_err(code)
}
