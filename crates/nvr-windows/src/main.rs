//! Renver for Windows: a replay buffer that lives beside the clock.

// A console window belongs to no program that people start with a click. The
// debug build keeps it, for what is printed there.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::ffi::OsString;
use std::process::ExitCode;

use nvr_windows::{explorer, log, report, session, tray};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MESSAGEBOX_STYLE, MessageBoxW};
use windows::core::{HSTRING, Owned, w};

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    // Beside the Renver that runs, and without its log.
    let result = match args.first().and_then(|word| word.to_str()) {
        Some("compress") => explorer::compress(&args[1..]),
        Some("copy") => explorer::copy(&args[1..]),
        Some("context-menu") => explorer::context_menu(&args[1..]),
        _ => {
            run();
            return ExitCode::SUCCESS;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("renver: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() {
    // Before the log, which belongs to the Renver that runs.
    let Some(_only) = only() else {
        return show("Renver is already running. Look for its icon beside the clock.", MB_ICONINFORMATION);
    };
    log::init(&log::path());
    log_panics();
    log!("Renver {} on Windows {}", env!("CARGO_PKG_VERSION"), report::windows_version());
    match tray::run(session::run) {
        Ok(()) => log!("Renver ended"),
        Err(error) => {
            log!("Renver cannot start: {error}");
            show(&format!("Renver cannot start. {error}"), MB_ICONERROR);
        }
    }
}

/// What only one Renver can hold, or nothing if Windows does not give it.
type Only = Option<Owned<HANDLE>>;

/// `None` when Renver runs already.
fn only() -> Option<Only> {
    // SAFETY: the name ends with a zero, and the handle is closed when dropped.
    // The error is read before anything else can replace it.
    let (mutex, error) = unsafe {
        let mutex = CreateMutexW(None, false, w!(r"Local\Renver"));
        let error = GetLastError();
        (mutex.map(|handle| Owned::new(handle)), error)
    };
    match mutex {
        Ok(_) if error == ERROR_ALREADY_EXISTS => None,
        Ok(mutex) => Some(Some(mutex)),
        // That one was started as administrator.
        Err(error) if error.code() == ERROR_ACCESS_DENIED.to_hresult() => None,
        // Better two than none.
        Err(_) => Some(None),
    }
}

fn log_panics() {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        log!("thread {} crashed: {panic}", std::thread::current().name().unwrap_or("without a name"));
        usual(panic);
    }));
}

fn show(text: &str, icon: MESSAGEBOX_STYLE) {
    // SAFETY: the texts end with a zero and outlive the call.
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Renver"), MB_OK | MB_SETFOREGROUND | icon) };
}
