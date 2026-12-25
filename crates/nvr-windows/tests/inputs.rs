//! The keys of the input overlay, sent to a window of this test. Makes no
//! sound, and writes down no key.

#![cfg(windows)]

#[allow(dead_code)]
mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::TestWindow;
use nvr_core::inputs::layout::Layout;
use nvr_input_helper::bit;
use nvr_windows::inputs::Reader;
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
fn stays(what: &str, reader: &Reader, held: u128) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(500) {
        assert_eq!(reader.held(), held, "{what}");
        pump();
    }
}

fn to_front(window: HWND) {
    wait("a window comes to the front", || common::bring_to_front(window));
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
    let reader = Reader::start(Arc::new(Mutex::new(vec![std::process::id()])), Layout::built_in().inputs()).unwrap();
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
    let reader = Reader::start(Arc::new(Mutex::new(vec![std::process::id()])), Layout::built_in().inputs()).unwrap();
    send(A, true);
    wait("a second reader hears A", || reader.held() == a);

    // One for a layout without a mouse reads the keyboards alone.
    drop(reader);
    send(A, false);
    let layout = Layout::parse("[[key]]\nkey = \"A\"\nx = 0\ny = 0").unwrap();
    let reader = Reader::start(Arc::new(Mutex::new(vec![std::process::id()])), layout.inputs()).unwrap();
    send(A, true);
    wait("a reader without a mouse hears A", || reader.held() == a);
}

/// Says what a mouse that moves costs the thread that reads it, with
/// `cargo test -- --ignored`. The movement is made up.
#[test]
#[ignore = "measures"]
fn a_moving_mouse_is_measured() {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentThread};
    use windows::core::BOOL;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryProcessCycleTime(process: HANDLE, cycles: *mut u64) -> BOOL;
        fn QueryThreadCycleTime(thread: HANDLE, cycles: *mut u64) -> BOOL;
    }
    // The processor cycles of this thread, and of all others of the process.
    let used = || {
        // Windows adds what a thread used to its process when the thread stops.
        std::thread::sleep(Duration::from_millis(1));
        let (mut all, mut own) = (0, 0);
        // SAFETY: both handles are of this process, and each call writes one number.
        unsafe {
            assert!(QueryProcessCycleTime(GetCurrentProcess(), &mut all).as_bool() && QueryThreadCycleTime(GetCurrentThread(), &mut own).as_bool());
        }
        (own as f64, all as f64 - own as f64)
    };
    // SAFETY: the texts end with a zero, and the window is of this thread.
    let game = unsafe {
        CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("Mouse"), WS_POPUP | WS_VISIBLE, 50, 50, 640, 360, None, None, None, None).unwrap()
    };
    to_front(game);
    // One step to the right and one back, each a report of its own. Returns
    // the time the other threads were busy.
    let moves = |count: u32, every: Duration| {
        let (start, before) = (Instant::now(), used());
        for step in 0..count {
            let mi = MOUSEINPUT { dx: if step % 2 == 0 { 1 } else { -1 }, dwFlags: MOUSEEVENTF_MOVE, ..Default::default() };
            // SAFETY: the size is that of the struct.
            unsafe { SendInput(&[INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } }], size_of::<INPUT>() as i32) };
            // Without sleeping: Windows rounds a sleep up. This thread is busy
            // all the time, which tells how long a cycle is.
            while start.elapsed() < every * (step + 1) {
                std::hint::spin_loop();
            }
        }
        let (took, after) = (start.elapsed(), used());
        took.mul_f64(((after.1 - before.1) / (after.0 - before.0)).max(0.0))
    };
    let layouts = [("the built-in layout", Layout::built_in()), ("a layout without a mouse", Layout::parse("[[key]]\nkey = \"W\"\nx = 0\ny = 0").unwrap())];
    for every in [Duration::from_millis(1), Duration::from_micros(125)] {
        let alone = moves(4000, every);
        for (name, layout) in &layouts {
            let reader = Reader::start(Arc::new(Mutex::new(vec![std::process::id()])), layout.inputs()).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            let with = moves(4000, every);
            eprintln!("a report every {every:?}, {name}: {:?} a report, {:?} without a reader", with / 4000, alone / 4000);
            drop(reader);
            std::thread::sleep(Duration::from_millis(300));
        }
    }
}
