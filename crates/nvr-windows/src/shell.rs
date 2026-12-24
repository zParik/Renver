//! Hands files and folders to Explorer and the editor. All of it can take a
//! while, so none of it belongs on the thread of the window.

use std::path::Path;
use std::process::Command;

use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{
    ILCreateFromPathW, ILFree, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR};

/// COM on this thread, in the form the shell wants, until dropped.
struct Com(bool);

impl Com {
    fn enter() -> Self {
        // SAFETY: undone in the drop, on the same thread.
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: entered in `enter`, on this thread.
            unsafe { CoUninitialize() }
        }
    }
}

/// Opens a folder or a web page.
pub fn open(target: &str) -> Result<(), String> {
    let _com = Com::enter();
    let file = HSTRING::from(target);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // The thread ends after this, so nothing may be left for later.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: the struct says how large it is, and the text outlives the call.
    unsafe { ShellExecuteExW(&mut info) }.map_err(|error| format!("{target}: {error}"))
}

/// Opens a folder, which is made if it is missing.
pub fn open_folder(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    open(&dir.to_string_lossy())
}

/// Shows a file in its folder.
pub fn select(file: &Path) -> Result<(), String> {
    if !file.exists() {
        return open_folder(file.parent().unwrap_or(file));
    }
    let _com = Com::enter();
    // SAFETY: the path ends with a zero. The list is freed once, after its last
    // use.
    let shown = unsafe {
        let item = ILCreateFromPathW(&HSTRING::from(file));
        if item.is_null() {
            return Err(format!("{}: Explorer cannot find it", file.display()));
        }
        let shown = SHOpenFolderAndSelectItems(item, None, 0);
        ILFree(Some(item));
        shown
    };
    shown.map_err(|error| format!("{}: {error}", file.display()))
}

/// Opens a text file. Always in Notepad, because Windows knows no program for
/// `.toml` and would ask.
pub fn edit(file: &Path) -> Result<(), String> {
    let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let editor = Path::new(&system).join(r"System32\notepad.exe");
    Command::new(editor).arg(file).spawn().map(drop).map_err(|error| format!("cannot start Notepad: {error}"))
}
