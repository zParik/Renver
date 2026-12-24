//! A stand-in for a game: a window that changes its colour each second and can
//! play a tone.
//!
//! `test-window [--tone HZ] [--size WxH] [--resize-after S] [--reopen-after S] [--exit-after S] [--wait] [--no-window] [--start PROGRAM ARGS...]`
//!
//! With `--wait`, the seconds until the window is resized or opened again count
//! from the first line on the standard input. With `--no-window` it only runs,
//! like a crash handler that a game has started.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, FillRect, GetDC, ReleaseDC};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient,
    IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

/// Red, green, blue, yellow, magenta and cyan, as `0x00BBGGRR`.
/// `tests/capture.rs` looks for them in this order.
const COLOURS: [u32; 6] = [0x0000ff, 0x00ff00, 0xff0000, 0x00ffff, 0xff00ff, 0xffff00];

const SAMPLE_RATE: u32 = 48_000;

/// `mmreg.h` has it, but that is a large feature for one number.
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;

/// The arguments of this program. What follows `--start` is for another one,
/// which can be a test window with options of its own.
fn args() -> impl Iterator<Item = String> {
    std::env::args().take_while(|arg| arg != "--start")
}

fn option(name: &str) -> Option<String> {
    // The last one counts: a test adds its own after those of all tests.
    let args: Vec<String> = args().collect();
    let at = args.iter().rposition(|arg| arg == name)?;
    Some(args.get(at + 1).unwrap_or_else(|| panic!("{name} needs a value")).clone())
}

fn seconds(name: &str) -> Option<Duration> {
    option(name).map(|value| Duration::from_secs_f64(value.parse().expect("seconds")))
}

fn main() -> windows::core::Result<()> {
    let size = option("--size").map_or((640, 360), |size| {
        let (width, height) = size.split_once('x').expect("a size like 640x360");
        (width.parse().expect("a width"), height.parse().expect("a height"))
    });
    let (mut resize_after, mut reopen_after) = (seconds("--resize-after"), seconds("--reopen-after"));
    // So that a test that failed leaves no window behind.
    let exit_after = seconds("--exit-after").unwrap_or(Duration::from_secs(60));
    if let Some(hz) = option("--tone") {
        let hz = hz.parse().expect("a frequency");
        // Without an output device the window is all there is.
        std::thread::spawn(move || play(hz));
    }

    let mut other = std::env::args().skip_while(|arg| arg != "--start").skip(1);
    if let Some(program) = other.next() {
        std::process::Command::new(program).args(other).spawn().expect("cannot start the other program");
    }

    if args().any(|arg| arg == "--no-window") {
        std::thread::sleep(exit_after);
        return Ok(());
    }

    // SAFETY: concerns this thread only.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let class = WNDCLASSW { lpfnWndProc: Some(handle), lpszClassName: w!("RenverTestWindow"), ..Default::default() };
    // SAFETY: the name is constant and the function has the right signature.
    unsafe { RegisterClassW(&class) };
    // When the seconds of the changes count from.
    let begun = Arc::new(OnceLock::new());
    let start = Instant::now();
    if args().any(|arg| arg == "--wait") {
        let begun = begun.clone();
        std::thread::spawn(move || {
            let _ = std::io::stdin().read_line(&mut String::new());
            let _ = begun.set(Instant::now());
        });
    } else {
        let _ = begun.set(start);
    }
    let passed = |after: &mut Duration| begun.get().is_some_and(|begun: &Instant| begun.elapsed() >= *after);
    let mut window = open(size)?;
    while start.elapsed() < exit_after {
        if resize_after.take_if(passed).is_some() {
            // Turned on its side, so that its shape changes too.
            // SAFETY: the window is open and belongs to this thread.
            unsafe { SetWindowPos(window, None, 0, 0, size.1, size.0, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) }?;
        }
        if reopen_after.take_if(passed).is_some() {
            // SAFETY: as above.
            unsafe { DestroyWindow(window) }?;
            window = open(size)?;
        }
        paint(window, COLOURS[start.elapsed().as_secs() as usize % COLOURS.len()]);
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

unsafe extern "system" fn handle(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: passes on what Windows gave.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Opens a window without a frame, so that its picture is one colour.
fn open(size: (i32, i32)) -> windows::core::Result<HWND> {
    // SAFETY: the class is registered and the strings are constant.
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("RenverTestWindow"),
            w!("Renver test window"),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            size.0,
            size.1,
            None,
            None,
            None,
            None,
        )
    }
}

/// Handles the window's messages and fills it with one colour.
fn paint(window: HWND, colour: u32) {
    let mut message = MSG::default();
    let mut area = RECT::default();
    // SAFETY: the window belongs to this thread, and the device context and
    // brush are released in the same block that makes them.
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&message);
        }
        let _ = GetClientRect(window, &mut area);
        let context = GetDC(Some(window));
        let brush = CreateSolidBrush(COLORREF(colour));
        FillRect(context, &area, brush);
        let _ = DeleteObject(brush.into());
        ReleaseDC(Some(window), context);
    }
}

/// Plays a sine tone until the process ends.
fn play(hz: f64) -> windows::core::Result<()> {
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
        nChannels: 2,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    // SAFETY: the interfaces are used on the thread that made them. Each
    // buffer is filled within the frames it was asked for, two samples each.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let client: IAudioClient = devices.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
        let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        // A fifth of a second, in units of 100 ns.
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format, None)?;
        let output: IAudioRenderClient = client.GetService()?;
        let size = client.GetBufferSize()?;
        let mut played = 0u64;
        client.Start()?;
        loop {
            let frames = size - client.GetCurrentPadding()?;
            let buffer = std::slice::from_raw_parts_mut(output.GetBuffer(frames)?.cast::<[f32; 2]>(), frames as usize);
            for sample in buffer {
                let phase = played as f64 / f64::from(SAMPLE_RATE) * hz * std::f64::consts::TAU;
                *sample = [phase.sin() as f32 * 0.2; 2];
                played += 1;
            }
            output.ReleaseBuffer(frames, 0)?;
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
