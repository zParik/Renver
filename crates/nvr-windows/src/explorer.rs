//! "Compress with Renver" and "Save a copy with Renver" in the right-click menu
//! of Explorer: the entries, and what they start. Explorer starts one process
//! for each selected file.

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE, WIN32_ERROR};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteTreeW, RegSetKeyValueW};
use windows::Win32::System::Threading::{CreateMutexW, INFINITE, ReleaseMutex, WaitForSingleObject};
use windows::Win32::UI::Shell::{NIF_ICON, NIF_INFO, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW};
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE, LoadIconW, WINDOW_EX_STYLE, WINDOW_STYLE};
use windows::core::{HSTRING, Owned, PCWSTR, w};

use crate::compress::compress_files;
use crate::config::{COMPRESS_SIZES, Config, Scope};
use crate::settings::Settings;
use crate::{language, overlay};
use nvr_core::compress::copy::Source;
use nvr_core::overlay::copier::Copier;

/// Where the entries of the user are.
const CLASSES: &str = r"Software\Classes\SystemFileAssociations";
const EXTENSIONS: [&str; 12] = [".mp4", ".mkv", ".webm", ".mov", ".avi", ".mpg", ".mpeg", ".flv", ".wmv", ".ts", ".3gp", ".ogv"];
/// How long a notification stays. It goes away with its icon.
const SHOWN: Duration = Duration::from_secs(7);

/// A value in the registry: its key, its name and its text.
type Entry = (String, &'static str, String);

fn menu_key(classes: &str, extension: &str) -> String {
    format!(r"{classes}\{extension}\shell\Renver")
}

/// The entry that opens the window for a copy.
fn copy_key(classes: &str, extension: &str) -> String {
    format!(r"{classes}\{extension}\shell\RenverCopy")
}

/// Everything that the menu consists of, with `exe` as the program it starts.
fn entries(classes: &str, exe: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    for extension in EXTENSIONS {
        let menu = menu_key(classes, extension);
        entries.push((menu.clone(), "MUIVerb", "Compress with Renver".to_string()));
        entries.push((menu.clone(), "Icon", exe.to_string()));
        // Empty, which makes Explorer look for the entries below this key.
        entries.push((menu.clone(), "SubCommands", String::new()));
        // Explorer sorts them by the names of their keys.
        for (place, size) in COMPRESS_SIZES.iter().enumerate() {
            let entry = format!(r"{menu}\shell\{}", place + 1);
            entries.push((entry.clone(), "MUIVerb", format!("Fit into {size} MB")));
            entries.push((format!(r"{entry}\command"), "", format!("\"{exe}\" compress --size {size} \"%1\"")));
        }
        let copy = copy_key(classes, extension);
        entries.push((copy.clone(), "MUIVerb", "Save a copy with Renver...".to_string()));
        entries.push((copy.clone(), "Icon", exe.to_string()));
        // Not shown for several videos, which would each open a window.
        entries.push((copy.clone(), "MultiSelectModel", "Single".to_string()));
        entries.push((format!(r"{copy}\command"), "", format!("\"{exe}\" copy \"%1\"")));
    }
    entries
}

/// `renver.exe context-menu on|off`: adds the entries of this user, or removes
/// them and nothing else.
pub fn context_menu(args: &[OsString]) -> Result<(), String> {
    match args {
        [word] if word == "on" => {
            let exe = std::env::current_exe().map_err(|error| error.to_string())?;
            turn_on(CLASSES, &exe.to_string_lossy())
        }
        [word] if word == "off" => turn_off(CLASSES),
        _ => Err("it is `context-menu on` or `context-menu off`".to_string()),
    }
}

fn turn_on(classes: &str, exe: &str) -> Result<(), String> {
    entries(classes, exe).into_iter().try_for_each(|(key, name, text)| {
        let data = HSTRING::from(&text);
        let bytes = 2 * (data.len() + 1) as u32;
        // SAFETY: an `HSTRING` ends with a zero, which is counted, and all of
        // them outlive the call.
        let result = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(&key), &HSTRING::from(name), REG_SZ.0, Some(PCWSTR(data.as_ptr()).0.cast()), bytes) };
        check(result, &key)
    })
}

fn turn_off(classes: &str) -> Result<(), String> {
    each_extension(|extension| {
        let delete = |key: String| {
            // SAFETY: the text outlives the call.
            match unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&key)) } {
                ERROR_FILE_NOT_FOUND => Ok(()),
                result => check(result, &key),
            }
        };
        delete(menu_key(classes, extension)).and(delete(copy_key(classes, extension)))
    })
}

/// Goes on after a failure, so that one key that stays does not keep the rest.
/// Gives the first error.
fn each_extension(run: impl FnMut(&str) -> Result<(), String>) -> Result<(), String> {
    EXTENSIONS.into_iter().map(run).fold(Ok(()), Result::and)
}

fn check(result: WIN32_ERROR, key: &str) -> Result<(), String> {
    if result == ERROR_SUCCESS { Ok(()) } else { Err(format!("{key}: {}", result.to_hresult().message())) }
}

/// `renver.exe compress [--size N] FILE...`: makes a small copy of each video
/// and says how that ended.
pub fn compress(args: &[OsString]) -> Result<(), String> {
    let config = Config::load();
    let request = config.and_then(|config| Ok((request(args, config.compress_size_mb)?, config.compress_encoder)));
    let ((size, files), encoder) = request.inspect_err(|error| notify(&format!("No video was compressed: {error}")))?;
    let mut failed = 0;
    for file in &files {
        let said = RefCell::new(String::new());
        let result = one_at_a_time(w!(r"Local\RenverCompress"), || {
            compress_files(std::slice::from_ref(file), size, encoder, || true, &AtomicBool::new(false), |text| *said.borrow_mut() = text.to_string())
        });
        failed += usize::from(result.is_err());
        // Outside of its turn, so that the next video does not wait for it.
        notify(&said.borrow());
    }
    if failed > 0 { Err(format!("{failed} of {} files got no copy", files.len())) } else { Ok(()) }
}

/// `renver.exe copy FILE`: asks what a copy of the video is to hold, makes it
/// and says how that ended.
pub fn copy(args: &[OsString]) -> Result<(), String> {
    let copied = || {
        let [video] = args else { return Err("pick one video at a time".to_string()) };
        let config = Config::load()?;
        let mut copier = Copier::new(Source::read(Path::new(video))?, &config.language, language::system());
        copier.listen();
        overlay::ask(&mut copier)?;
        if let Some(language) = copier.language() {
            // The Renver that runs reads the file again once it has changed.
            let saved = Config::load().and_then(|config| Settings::new(Config::path()).change(&Config { language: language.to_string(), ..config }, Scope::InPlace));
            if let Err(error) = saved {
                // No reason to go without the copy.
                eprintln!("renver: the language was not saved: {error}");
            }
        }
        let Some((source, wish)) = copier.answer() else { return Ok(None) };
        let save = || source.save(&wish, config.compress_encoder, true, &AtomicBool::new(false));
        // A copy with the same picture is no work for the processor.
        if wish.size_mb.is_some() { one_at_a_time(w!(r"Local\RenverCompress"), save) } else { save() }.map(Some)
    };
    match copied() {
        Ok(None) => {}
        Ok(Some(copy)) => notify(&format!("Copy saved: {}", copy.display())),
        Err(error) => {
            notify(&format!("No copy was made: {error}"));
            return Err(error);
        }
    }
    Ok(())
}

/// The size in MB and the videos that the arguments name.
fn request(args: &[OsString], usual: u32) -> Result<(u32, Vec<PathBuf>), String> {
    let (size, files) = match args {
        [flag, size, files @ ..] if flag == "--size" => {
            let size = size.to_str().and_then(|size| size.parse().ok()).filter(|size| COMPRESS_SIZES.contains(size));
            (size.ok_or("--size must be 10, 50 or 500")?, files)
        }
        files => (usual, files),
    };
    if files.is_empty() { Err("no video given".to_string()) } else { Ok((size, files.iter().map(|file| Path::new(file).to_path_buf()).collect())) }
}

/// Runs `work` once no other process does the same under this name.
fn one_at_a_time<T>(name: PCWSTR, work: impl FnOnce() -> T) -> T {
    // SAFETY: the name ends with a zero, and the handle is closed when dropped.
    let mutex = unsafe { CreateMutexW(None, false, name).map(|handle: HANDLE| Owned::new(handle)) };
    // One whose process was killed passes to the next. Without a mutex two may
    // run at once, which is only slower.
    if let Ok(mutex) = &mutex {
        // SAFETY: the mutex is open.
        unsafe { WaitForSingleObject(**mutex, INFINITE) };
    }
    let result = work();
    if let Ok(mutex) = &mutex {
        // SAFETY: this thread has it since the wait.
        let _ = unsafe { ReleaseMutex(**mutex) };
    }
    result
}

/// Shows a notification and waits while it can be read. It needs an icon beside
/// the clock, which is there for as long.
fn notify(text: &str) {
    // SAFETY: the struct says how large it is and names a window of this
    // thread. The window takes no messages that matter, so nothing reads them.
    unsafe {
        let module = GetModuleHandleW(None).unwrap_or_default();
        let Ok(window) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("Renver"), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(module.into()), None) else { return };
        let mut data = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: 1, uFlags: NIF_ICON | NIF_TIP | NIF_INFO, ..Default::default() };
        // The number that `build.rs` gives it.
        data.hIcon = LoadIconW(Some(module.into()), PCWSTR(std::ptr::without_provenance(1))).unwrap_or_default();
        fill(&mut data.szTip, "Renver");
        fill(&mut data.szInfoTitle, "Renver");
        fill(&mut data.szInfo, text);
        if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
            std::thread::sleep(SHOWN);
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
        }
        let _ = DestroyWindow(window);
    }
}

/// Writes as much of `text` as fits, with a zero at the end.
fn fill(field: &mut [u16], text: &str) {
    let mut end = 0;
    for letter in text.chars() {
        if end + letter.len_utf16() >= field.len() {
            break;
        }
        end += letter.encode_utf16(&mut field[end..]).len();
    }
    field[end..].fill(0);
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use windows::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};

    use super::*;

    fn args(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    fn value(key: &str, name: &str) -> Option<String> {
        let (mut text, mut bytes) = ([0u16; 512], 1024);
        // SAFETY: the size is that of the buffer.
        let result = unsafe { RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), RRF_RT_REG_SZ, None, Some(text.as_mut_ptr().cast()), Some(&mut bytes)) };
        (result == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&text[..(bytes as usize / 2).saturating_sub(1)]))
    }

    #[test]
    fn the_arguments_name_a_size_and_videos() {
        let odd = "C:\\Vidéos d'été\\ゲーム 1.mp4";
        assert_eq!(request(&args(&["--size", "50", odd]), 10), Ok((50, vec![PathBuf::from(odd)])));
        assert_eq!(request(&args(&["a.mkv", "b.mkv"]), 500), Ok((500, vec!["a.mkv".into(), "b.mkv".into()])));
        assert_eq!(request(&args(&["--size", "11", "a.mp4"]), 10), Err("--size must be 10, 50 or 500".to_string()));
        assert_eq!(request(&args(&["--size", "10"]), 10), Err("no video given".to_string()));
        assert!(context_menu(&args(&["maybe"])).is_err() && context_menu(&[]).is_err());
    }

    #[test]
    fn every_kind_of_video_gets_the_three_sizes_in_order() {
        let entries = entries("X", r"C:\Program Files\Rénver\renver.exe");
        assert_eq!(entries.len(), 12 * 13);
        let of = |key: &str, name: &str| entries.iter().find(|entry| entry.0 == key && entry.1 == name).map(|entry| entry.2.as_str());
        assert_eq!(of(r"X\.mp4\shell\Renver", "MUIVerb"), Some("Compress with Renver"));
        assert_eq!(of(r"X\.ogv\shell\Renver", "SubCommands"), Some(""));
        assert_eq!(of(r"X\.mkv\shell\Renver", "Icon"), Some(r"C:\Program Files\Rénver\renver.exe"));
        let sizes: Vec<_> = (1..=3).filter_map(|place| of(&format!(r"X\.ts\shell\Renver\shell\{place}"), "MUIVerb")).collect();
        assert_eq!(sizes, ["Fit into 10 MB", "Fit into 50 MB", "Fit into 500 MB"]);
        assert_eq!(of(r"X\.mp4\shell\Renver\shell\3\command", ""), Some(r#""C:\Program Files\Rénver\renver.exe" compress --size 500 "%1""#));
        assert_eq!(of(r"X\.mp4\shell\RenverCopy", "MultiSelectModel"), Some("Single"));
        assert_eq!(of(r"X\.mp4\shell\RenverCopy\command", ""), Some(r#""C:\Program Files\Rénver\renver.exe" copy "%1""#));
    }

    #[test]
    fn the_menu_goes_without_the_entries_of_other_programs() {
        let root = format!(r"Software\RenverTest-{}", std::process::id());
        let other = format!(r"{root}\.mp4\shell\Other");
        let data = HSTRING::from("theirs");
        // SAFETY: the zero at the end of the text is counted.
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(&other), &HSTRING::from("MUIVerb"), REG_SZ.0, Some(data.as_ptr().cast()), 14) }.ok().unwrap();
        let exe = r"C:\Jeux d'été\renver.exe";
        turn_on(&root, exe).unwrap();
        turn_on(&root, exe).unwrap();
        for (key, name, text) in entries(&root, exe) {
            assert_eq!(value(&key, name), Some(text), "{key} {name}");
        }
        turn_off(&root).unwrap();
        turn_off(&root).unwrap();
        let left = entries(&root, exe).iter().filter(|(key, name, _)| value(key, name).is_some()).count();
        let theirs = value(&other, "MUIVerb");
        // SAFETY: the text outlives the call.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&root)) }.ok().unwrap();
        assert_eq!((left, theirs.as_deref()), (0, Some("theirs")));
    }

    #[test]
    fn a_failure_does_not_stop_the_removal() {
        let mut tried = Vec::new();
        let result = each_extension(|extension| {
            tried.push(extension.to_string());
            if [".mkv", ".ts"].contains(&extension) { Err(extension.to_string()) } else { Ok(()) }
        });
        assert_eq!((tried.as_slice(), result), (EXTENSIONS.map(str::to_string).as_slice(), Err(".mkv".to_string())));
    }

    #[test]
    fn only_one_encodes_at_a_time() {
        let (inside, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    one_at_a_time(w!(r"Local\RenverCompressTest"), || {
                        most.fetch_max(inside.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(30));
                        inside.fetch_sub(1, Ordering::SeqCst);
                    });
                });
            }
        });
        assert_eq!(most.into_inner(), 1);
    }

    #[test]
    fn a_long_text_is_cut_between_letters() {
        let mut field = [1u16; 4];
        fill(&mut field, "ab😀");
        assert_eq!(field, [97, 98, 0, 0]);
    }
}
