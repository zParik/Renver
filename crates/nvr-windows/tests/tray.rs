//! The tray with a session that only listens. Makes no sound.

#![cfg(windows)]

use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use nvr_windows::hotkeys::Clip;
use nvr_windows::keys::Combo;
use nvr_windows::session::{Event, State};
use nvr_windows::tray;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Shell::{NIM_DELETE, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect, Shell_NotifyIconW};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, RegisterWindowMessageW, WM_CLOSE, WM_HOTKEY};
use windows::core::w;

const PATIENCE: Duration = Duration::from_secs(10);

fn post(window: HWND, message: u32, wparam: usize) {
    // SAFETY: Windows answers the handle of a closed window with an error.
    unsafe { PostMessageW(Some(window), message, WPARAM(wparam), LPARAM(0)) }.unwrap();
}

fn icon_is_there(window: HWND) -> bool {
    let icon = NOTIFYICONIDENTIFIER { cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32, hWnd: window, uID: 1, ..Default::default() };
    // SAFETY: the struct says how large it is.
    unsafe { Shell_NotifyIconGetRect(&icon) }.is_ok()
}

fn remove_icon(window: HWND) {
    let icon = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: 1, ..Default::default() };
    // SAFETY: the struct says how large it is.
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &icon) };
}

#[test]
#[ignore = "needs a desktop"]
fn the_tray_passes_on_the_key_and_waits_for_the_session_to_end() {
    let (sender, results) = mpsc::channel();
    tray::run(move |events, ui| {
        // SAFETY: the class name ends with a zero.
        let window = unsafe { FindWindowW(tray::CLASS, None) }.unwrap();
        ui.state(&State { text: "Under test".to_string(), ..State::default() });
        ui.keys([Combo::parse("CTRL+ALT+SHIFT+F24").unwrap(), None, None, None, None, None]);
        // 20 presses at once are one.
        (0..20).for_each(|_| post(window, WM_HOTKEY, 1));
        // The key of nobody.
        post(window, WM_HOTKEY, 77);
        let saved = matches!(events.recv_timeout(PATIENCE), Ok(Event::Save(Clip::Whole)));
        let once = matches!(events.recv_timeout(Duration::from_millis(1500)), Err(RecvTimeoutError::Timeout));

        let mut icon = icon_is_there(window);
        // As when Explorer has started again and knows of no icon.
        remove_icon(window);
        icon &= !icon_is_there(window);
        // SAFETY: the name ends with a zero.
        post(window, unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }, 0);
        std::thread::sleep(Duration::from_secs(1));
        icon &= icon_is_there(window);

        post(window, WM_CLOSE, 0);
        post(window, WM_CLOSE, 0);
        let quit = matches!(events.recv_timeout(PATIENCE), Ok(Event::Quit));
        // As if a clip were still being written.
        std::thread::sleep(Duration::from_secs(1));
        sender.send((saved, once, icon, quit)).unwrap();
    })
    .unwrap();
    // `run` came back after the session, so the answer is there.
    assert_eq!(results.try_recv(), Ok((true, true, true, true)), "saved, once, icon, quit");
}
