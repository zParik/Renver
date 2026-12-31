//! What the system does for the app: the trash, the file manager and the
//! clipboard.

use std::path::Path;
use std::process::{Command, Stdio};

#[cfg(not(windows))]
fn quiet(program: &str, args: &[&std::ffi::OsStr]) -> bool {
    Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|status| status.success())
}

#[cfg(not(windows))]
pub fn to_trash(path: &Path) -> Result<(), String> {
    if quiet("gio", &["trash".as_ref(), "--".as_ref(), path.as_os_str()]) { Ok(()) } else { Err("it could not be moved to the trash".into()) }
}

#[cfg(windows)]
pub fn to_trash(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::{FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW, SHFileOperationW};
    // The list of paths ends with an empty one.
    let list: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    let mut order = SHFILEOPSTRUCTW { wFunc: FO_DELETE, pFrom: windows::core::PCWSTR(list.as_ptr()), fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT).0 as u16, ..Default::default() };
    // SAFETY: the list outlives the call.
    match unsafe { SHFileOperationW(&mut order) } {
        0 if !order.fAnyOperationsAborted.as_bool() => Ok(()),
        _ => Err("it could not be moved to the recycle bin".into()),
    }
}

/// The address of a file, as programs hand it to each other.
#[cfg(not(windows))]
fn address(path: &Path) -> String {
    let byte = |byte: &u8| if byte.is_ascii_alphanumeric() || b"/-_.~".contains(byte) { (*byte as char).to_string() } else { format!("%{byte:02X}") };
    format!("file://{}", path.as_os_str().as_encoded_bytes().iter().map(byte).collect::<String>())
}

/// Opens the file manager with the file marked.
#[cfg(not(windows))]
pub fn show(path: &Path) {
    let path = path.to_path_buf();
    // The file manager may take its time to answer.
    std::thread::spawn(move || {
        let list = format!("['{}']", address(&path));
        let args = ["call", "--session", "--dest", "org.freedesktop.FileManager1", "--object-path", "/org/freedesktop/FileManager1", "--method", "org.freedesktop.FileManager1.ShowItems", &list, ""];
        if !quiet("gdbus", &args.map(AsRef::as_ref)) {
            quiet("xdg-open", &[path.parent().unwrap_or(&path).as_os_str()]);
        }
    });
}

#[cfg(windows)]
pub fn show(path: &Path) {
    use std::os::windows::process::CommandExt;
    let _ = Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).stdin(Stdio::null()).spawn();
}

/// Says why the app does not open. Without a terminal nobody sees the error.
#[cfg(windows)]
pub fn complain(error: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW};
    use windows::core::{HSTRING, w};
    let hint = if error.contains("OpenGL") { "\n\nInstalling the driver of your graphics card usually helps." } else { "" };
    // SAFETY: a plain call with texts that outlive it.
    unsafe { MessageBoxW(None, &HSTRING::from(format!("Renver Clips cannot open: {error}{hint}")), w!("Renver Clips"), MB_OK | MB_SETFOREGROUND | MB_ICONERROR) };
}

/// The clipboard with a file on it. On Linux it is there as long as this value.
pub struct Copied(#[allow(dead_code, reason = "it answers whoever pastes")] arboard::Clipboard);

pub fn copy(path: &Path) -> Result<Copied, String> {
    #[cfg(feature = "drive")]
    if std::env::var_os("RENVER_CLIPS_NO_CLIPBOARD").is_some() {
        return Err("no clipboard in this test".into());
    }
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    clipboard.set().file_list(&[path]).map_err(|e| e.to_string())?;
    Ok(Copied(clipboard))
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn an_address_has_no_spaces_or_signs() {
        assert_eq!(address(Path::new("/a b/it's™.mp4")), "file:///a%20b/it%27s%E2%84%A2.mp4");
    }
}
