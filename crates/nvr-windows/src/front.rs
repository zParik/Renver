//! The program that was last in front. The menu and the panel take the focus
//! themselves, so it has to be remembered before the player opens them.

use std::cell::Cell;
use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HWND;
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{EVENT_SYSTEM_FOREGROUND, GetForegroundWindow, WINEVENT_OUTOFCONTEXT};
use windows::core::HSTRING;

use crate::games::{plain, stem};
use crate::menu::shorten;
use crate::processes;

/// An open window and the program behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub window: isize,
    pub pid: u32,
    /// Its full path.
    pub exe: PathBuf,
}

thread_local! {
    /// The window that was last in front and may be one to record.
    static LAST: Cell<isize> = const { Cell::new(0) };
}

/// Notes which program comes to the front, until dropped. Belongs to a thread
/// that handles window messages, because Windows tells it there.
pub struct Watch(HWINEVENTHOOK);

impl Watch {
    pub fn start() -> Self {
        // SAFETY: the function lives as long as Renver. Out of context means
        // that it is called here and that nothing is put into other programs.
        let hook = unsafe { SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(changed), 0, 0, WINEVENT_OUTOFCONTEXT) };
        if hook.is_invalid() {
            crate::log!("Windows does not tell which program is in front");
        }
        // SAFETY: takes nothing.
        note(unsafe { GetForegroundWindow() });
        Self(hook)
    }

    /// The program that was last in front and is neither Renver nor a part of
    /// the desktop. `None` when it has closed.
    pub fn last(&self) -> Option<Program> {
        recordable(LAST.get())
    }
}

/// The program that is in front now, on the same terms.
pub fn now() -> Option<Program> {
    // SAFETY: takes nothing.
    recordable(unsafe { GetForegroundWindow() }.0 as isize)
}

fn recordable(window: isize) -> Option<Program> {
    let (pid, exe) = program(window)?;
    counts(&exe, &own()).then(|| Program { window, pid, exe: exe.into() })
}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: the hook was set on this thread, which cannot send it away.
        let _ = unsafe { UnhookWinEvent(self.0) };
    }
}

unsafe extern "system" fn changed(_: HWINEVENTHOOK, _: u32, window: HWND, _: i32, _: i32, _: u32, _: u32) {
    note(window);
}

fn note(window: HWND) {
    let window = window.0 as isize;
    // A Store app comes to the front before its own window is in the frame, so
    // the frame is kept and looked at again when somebody asks.
    if program(window).is_some_and(|(_, exe)| file(&exe) == FRAME || counts(&exe, &own())) {
        LAST.set(window);
    }
}

/// The process of a window and the path of its program.
fn program(window: isize) -> Option<(u32, String)> {
    let pid = processes::owner(HWND(window as *mut c_void));
    Some((pid, processes::path(pid)?))
}

fn own() -> String {
    std::env::current_exe().map(|exe| exe.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Draws the frames of Store apps.
const FRAME: &str = "applicationframehost.exe";

/// The desktop, the taskbar, the Start menu and what else belongs to them.
const SHELL: [&str; 10] = [
    "explorer.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "searchapp.exe",
    "searchui.exe",
    "shellexperiencehost.exe",
    "shellhost.exe",
    "textinputhost.exe",
    "lockapp.exe",
    FRAME,
];

/// The file name in lower case.
fn file(exe: &str) -> String {
    plain(exe).rsplit('\\').next().unwrap_or_default().to_string()
}

/// Whether `exe` is a program that a player may want to record. `own` is
/// Renver.
fn counts(exe: &str, own: &str) -> bool {
    let path = plain(exe);
    path.contains('\\') && path != plain(own) && !SHELL.contains(&file(exe).as_str())
}

/// What the player knows a program as: the description in its file, or else the
/// name of the file.
pub fn name(exe: &Path) -> String {
    description(exe).map(|text| tidy(&text)).filter(|name| !name.is_empty()).unwrap_or_else(|| stem(&exe.to_string_lossy()))
}

fn description(exe: &Path) -> Option<String> {
    let path = HSTRING::from(exe);
    // SAFETY: the path ends with a zero.
    let size = unsafe { GetFileVersionInfoSizeW(&path, None) };
    if size == 0 {
        return None;
    }
    let mut block = vec![0u8; size as usize];
    // SAFETY: the block has the size that is given.
    unsafe { GetFileVersionInfoW(&path, None, size, block.as_mut_ptr().cast()) }.ok()?;

    // The languages the texts are in, two numbers each.
    let languages = value(&block, r"\VarFileInfo\Translation").map(|(at, size)| {
        // SAFETY: Windows gives the size of the value in bytes, and it lies in
        // the block.
        let words = unsafe { std::slice::from_raw_parts(at.cast::<[u8; 4]>(), size / 4) };
        words.iter().map(|word| (u16::from_le_bytes([word[0], word[1]]), u16::from_le_bytes([word[2], word[3]]))).collect::<Vec<_>>()
    });
    // English, for the files that do not say.
    languages.unwrap_or_default().into_iter().chain([(0x0409, 0x04b0), (0x0409, 0x04e4)]).find_map(|(language, page)| {
        let (at, len) = value(&block, &format!(r"\StringFileInfo\{language:04x}{page:04x}\FileDescription"))?;
        // SAFETY: for a text the size is in UTF-16 units, and it lies in the
        // block. Its texts are aligned to four bytes there, but the block need
        // not be, so it is read byte by byte.
        let bytes = unsafe { std::slice::from_raw_parts(at.cast::<[u8; 2]>(), len) };
        let units: Vec<u16> = bytes.iter().map(|unit| u16::from_le_bytes(*unit)).take_while(|&unit| unit != 0).collect();
        Some(String::from_utf16_lossy(&units)).filter(|text| !text.trim().is_empty())
    })
}

/// Where a value of version information is, and its size.
fn value(block: &[u8], name: &str) -> Option<(*const c_void, usize)> {
    let (mut at, mut size) = (std::ptr::null_mut(), 0);
    // SAFETY: the block was filled by `GetFileVersionInfoW`, and the name ends
    // with a zero.
    let found = unsafe { VerQueryValueW(block.as_ptr().cast(), &HSTRING::from(name), &mut at, &mut size) };
    (found.as_bool() && !at.is_null() && size > 0).then_some((at.cast_const(), size as usize))
}

/// `text` from a program file as a name, empty if it is of no use as one.
fn tidy(text: &str) -> String {
    let words: Vec<&str> = text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|word| !word.is_empty()).collect();
    shorten(&words.join(" "), 50)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{counts, name, tidy};

    #[test]
    fn neither_renver_nor_the_shell_is_a_program() {
        let own = r"D:\Renver\renver.exe";
        for exe in [
            r"C:\Windows\explorer.exe",
            r"C:\WINDOWS\Explorer.EXE",
            r"C:\Windows\SystemApps\Microsoft.Windows.StartMenuExperienceHost_cw5n1h2txyewy\StartMenuExperienceHost.exe",
            r"C:\Windows\SystemApps\MicrosoftWindows.Client.CBS_cw5n1h2txyewy\SearchHost.exe",
            r"C:\Windows\SystemApps\ShellExperienceHost_cw5n1h2txyewy\ShellExperienceHost.exe",
            r"C:\Windows\System32\ShellHost.exe",
            // The frame of a Store app that has not opened its window yet.
            r"C:\Windows\System32\ApplicationFrameHost.exe",
            r"d:\renver\RENVER.exe",
            // Windows does not say where it is.
            "csrss.exe",
            "",
        ] {
            assert!(!counts(exe, own), "{exe}");
        }
        for exe in [r"C:\Games\osu!\osu!.exe", r"C:\Windows\System32\notepad.exe", r"C:\Program Files\WindowsApps\Paint\mspaint.exe", r"C:\Old\renver.exe"] {
            assert!(counts(exe, own), "{exe}");
        }
    }

    #[test]
    fn a_program_is_called_by_its_description_or_its_file() {
        let system = std::env::var("SystemRoot").unwrap();
        assert!(super::description(&Path::new(&system).join(r"System32\kernel32.dll")).is_some());
        assert_eq!(name(Path::new(r"C:\nowhere\Some Game.exe")), "Some Game");
    }

    #[test]
    fn a_description_is_one_short_line() {
        assert_eq!(tidy("  Hollow\tKnight\r\n"), "Hollow Knight");
        assert_eq!(tidy(" \0 "), "");
        let long = tidy(&"é".repeat(300));
        assert!(long.chars().count() <= 50 && long.ends_with('…'), "{long}");
    }
}
