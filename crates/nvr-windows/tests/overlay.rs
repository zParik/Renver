//! The settings panel over a window of this test. Records nothing and makes no
//! sound.

#![cfg(windows)]

#[allow(dead_code)]
mod common;

use std::sync::mpsc;
use std::time::{Duration, Instant};

use nvr_windows::front::Program;
use nvr_windows::hotkeys::Action;
use nvr_windows::overlay::{self, Handle};
use nvr_windows::session::State;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS,
    KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

const PATIENCE: Duration = Duration::from_secs(10);

/// Waits for `done`, while the windows of this thread stay alive.
fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < PATIENCE, "{what}: not after {PATIENCE:?}");
        let mut message = MSG::default();
        // SAFETY: the message is a live variable that Windows fills.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn in_front() -> HWND {
    // SAFETY: takes nothing.
    unsafe { GetForegroundWindow() }
}

fn panel_window() -> Option<HWND> {
    // SAFETY: the class name ends with a zero.
    unsafe { FindWindowW(overlay::CLASS, None) }.ok()
}

fn press_escape() {
    let key = |flags: KEYBD_EVENT_FLAGS| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_ESCAPE, dwFlags: flags, ..Default::default() } } };
    // SAFETY: the size is that of the structs.
    let sent = unsafe { SendInput(&[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32) };
    assert_eq!(sent, 2);
}

/// Opens the panel over `below`, and gives its window once it has the keyboard.
fn open(below: HWND) -> (Handle, HWND) {
    let front = Program { window: below.0 as isize, pid: std::process::id(), exe: std::env::current_exe().unwrap() };
    let panel = overlay::open(below.0 as isize, Some(front), State::default(), [false; Action::COUNT], mpsc::channel().0, |error| panic!("{error}")).unwrap();
    wait("the panel has the keyboard", || panel_window().is_some_and(|window| window == in_front()));
    (panel, panel_window().unwrap())
}

#[test]
#[ignore = "needs a desktop"]
fn the_panel_covers_the_monitor_and_gives_the_keyboard_back() {
    // SAFETY: concerns this thread only. The texts end with a zero, and the
    // window is of this thread.
    let below = unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("Below the panel"), WS_POPUP | WS_VISIBLE, 50, 50, 640, 360, None, None, None, None).unwrap()
    };
    wait("the window of the test is in front", || common::bring_to_front(below));

    let (panel, window) = open(below);
    let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let mut area = RECT::default();
    // SAFETY: the struct says how large it is, and both are live variables.
    let style = unsafe {
        assert!(GetMonitorInfoW(MonitorFromWindow(below, MONITOR_DEFAULTTONEAREST), &mut monitor).as_bool());
        GetWindowRect(window, &mut area).unwrap();
        assert!(IsWindowVisible(window).as_bool());
        GetWindowLongPtrW(window, GWL_EXSTYLE) as u32
    };
    assert_eq!(area, monitor.rcMonitor);
    assert!(style & WS_EX_TOPMOST.0 != 0, "it is not topmost: {style:#x}");

    press_escape();
    wait("Escape closes the panel", || !panel.is_open());
    assert_eq!(panel_window(), None);
    wait("the keyboard is back", || in_front() == below);

    // As by the second press of its key.
    let (panel, _) = open(below);
    panel.close();
    wait("the panel closes when it is told to", || !panel.is_open());
    assert_eq!(panel_window(), None);
    wait("the keyboard is back again", || in_front() == below);

    // A game that closes under the panel, which has the keyboard.
    let (panel, _) = open(below);
    // SAFETY: the window is of this thread.
    unsafe { DestroyWindow(below) }.unwrap();
    wait("the panel goes with the window below", || !panel.is_open());
    assert_eq!(panel_window(), None);
}
