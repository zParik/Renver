//! The keys of the input overlay, sent to a window of this test. Makes no
//! sound, and writes down no key.

#![cfg(windows)]

#[allow(dead_code)]
mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::TestWindow;
use nvr_input_helper::bit;
use nvr_windows::inputs::raw::Reader;
use nvr_windows::processes;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

const PATIENCE: Duration = Duration::from_secs(10);
/// The places of W, A and P. The overlay does not have P.
const W: u16 = 17;
const A: u16 = 30;
const P: u16 = 25;

/// Lets go of the keys however the test ends.
struct Keys;

impl Drop for Keys {
    fn drop(&mut self) {
        [W, A, P].into_iter().for_each(|place| send(place, false));
    }
}

/// By its place, as a keyboard does. With a virtual key alone, Raw Input would
/// see no place.
fn send(place: u16, down: bool) {
    let flags = if down { KEYEVENTF_SCANCODE } else { KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP };
    let key = INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wScan: place, dwFlags: flags, ..Default::default() } } };
    // SAFETY: the size is that of the struct.
    unsafe { SendInput(&[key], size_of::<INPUT>() as i32) };
}

/// Lets the windows of this thread live for a moment.
fn pump() {
    let mut message = MSG::default();
    // SAFETY: the message is a live variable that Windows fills.
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&message);
        }
    }
    std::thread::sleep(Duration::from_millis(10));
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < PATIENCE, "{what}: not after {PATIENCE:?}");
        pump();
    }
}

/// Checks that `held` stays as it is for longer than the reader takes to look.
fn stays(what: &str, reader: &Reader, held: u32) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(500) {
        assert_eq!(reader.held(), held, "{what}");
        pump();
    }
}

fn to_front(window: HWND) {
    // SAFETY: Windows answers the handle of a closed window with an error.
    let _ = unsafe { SetForegroundWindow(window) };
    // SAFETY: takes nothing.
    wait("a window comes to the front", || unsafe { GetForegroundWindow() } == window);
}

#[test]
#[ignore = "needs a desktop"]
fn keys_are_held_only_while_the_game_is_in_front() {
    // SAFETY: the texts end with a zero, and the window is of this thread.
    let game = unsafe {
        CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("Keys"), WS_POPUP | WS_VISIBLE, 50, 50, 640, 360, None, None, None, None).unwrap()
    };
    let other = TestWindow::open(&common::test_window(), &[]);
    let other = processes::windows().into_iter().find(|window| window.pid == other.0.id()).map(|window| (other, HWND(window.id as *mut _))).unwrap();
    to_front(game);

    let [w, a] = [W, A].map(|place| bit(place).unwrap());
    let _keys = Keys;
    // Held before the reader starts, which then has to ask for it.
    send(W, true);
    let reader = Reader::start(Arc::new(Mutex::new(vec![std::process::id()]))).unwrap();
    wait("W is held", || reader.held() == w);
    send(A, true);
    wait("A is held too", || reader.held() == w | a);
    send(P, true);
    stays("a key that the overlay does not have changes nothing", &reader, w | a);

    to_front(other.1);
    wait("all keys are let go of", || reader.held() == 0);
    // Goes up where the reader does not follow it.
    send(A, false);
    send(W, true);
    stays("the keys of another program do not show", &reader, 0);

    to_front(game);
    wait("only W is still held", || reader.held() == w);
    send(W, false);
    wait("nothing is held", || reader.held() == 0);

    // The next recording takes over the registration.
    drop(reader);
    let reader = Reader::start(Arc::new(Mutex::new(vec![std::process::id()]))).unwrap();
    send(A, true);
    wait("a second reader hears A", || reader.held() == a);
}
