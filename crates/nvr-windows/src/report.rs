//! A ZIP that a player can send when something is wrong: the log, the settings
//! and what the computer is, without the names of its users.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameDisplay};
use windows::Win32::Storage::FileSystem::GetShortPathNameW;
use windows::Win32::System::SystemInformation::{ComputerNamePhysicalDnsHostname, GetComputerNameExW, OSVERSIONINFOW};
use windows::core::{HSTRING, PWSTR};

use crate::config::{Config, home};
use crate::video::Apartment;
use crate::{gpu, log, wasapi};

/// Writes a report into the folder `dir` and returns its path.
pub fn create(dir: &Path) -> Result<PathBuf, String> {
    let time = log::local_time();
    let files = files(&log::path(), &Config::path(), computer(), &Names::read())?;
    let path = dir.join(format!(
        "Renver report {:04}-{:02}-{:02} {:02}-{:02}-{:02}.zip",
        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
    ));
    let written = fs::create_dir_all(dir).and_then(|()| File::create_new(&path)).and_then(|mut file| file.write_all(&zip(&files, time)));
    written.map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(path)
}

/// Who must not be found in a report.
struct Names {
    users: Vec<String>,
    computers: Vec<String>,
}

impl Names {
    fn read() -> Self {
        let variable = |name| std::env::var(name).ok();
        // The folder keeps its name when the user gets another one, and the log
        // can hold paths of other users.
        let home = home();
        let shared = ["public", "default", "default user", "all users"];
        let profiles = home.parent().and_then(|users| fs::read_dir(users).ok()).into_iter().flatten().flatten();
        let profiles = profiles.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())).map(|entry| entry.path());
        let own = |folder: &PathBuf| folder.file_name().is_some_and(|name| !shared.contains(&name.to_string_lossy().to_lowercase().as_str()));
        let mut users: Vec<String> = profiles.filter(own).flat_map(|folder| named_after(&folder)).collect();
        users.extend(named_after(&home));
        users.extend(variable("USERNAME"));

        // Headphones are often called after their owner.
        // SAFETY: the size is that of the buffer.
        let full = text(|buffer, size| unsafe { GetUserNameExW(NameDisplay, Some(buffer), size) } != 0);
        users.extend(full.iter().flat_map(|name| name.split_whitespace()).map(str::to_string));
        users.extend(full);

        // `COMPUTERNAME` is cut to 15 characters.
        // SAFETY: as above.
        let long = text(|buffer, size| unsafe { GetComputerNameExW(ComputerNamePhysicalDnsHostname, Some(buffer), size) }.is_ok());
        Self { users, computers: long.into_iter().chain(variable("COMPUTERNAME")).collect() }
    }

    fn hide(&self, text: &str) -> String {
        let users = self.users.iter().map(|name| (name.as_str(), "user"));
        replace(&profiles(text), users.chain(self.computers.iter().map(|name| (name.as_str(), "computer"))).collect())
    }
}

/// The names of a folder.
fn named_after(folder: &Path) -> Vec<String> {
    folder.file_name().map(|name| name.to_string_lossy().into_owned()).into_iter().chain(short(folder)).collect()
}

/// The name of a folder in the short form that old programs use.
fn short(folder: &Path) -> Option<String> {
    let mut buffer = [0u16; 512];
    // SAFETY: the path ends with a zero.
    let len = unsafe { GetShortPathNameW(&HSTRING::from(folder), Some(&mut buffer)) } as usize;
    // When the buffer is too small, this is the size it should have.
    let path = PathBuf::from(String::from_utf16_lossy(buffer.get(..len)?));
    path.file_name().map(|name| name.to_string_lossy().into_owned())
}

/// The text of a file, which can be in another encoding than Renver's own. What
/// cannot be read for certain is left out, because no name would be found in it.
fn decode(bytes: &[u8]) -> String {
    const GONE: &str = "# This is left out, because it is not in UTF-8.\r\n";
    let units = |pair: fn([u8; 2]) -> u16| String::from_utf16_lossy(&bytes[2..].chunks_exact(2).map(|unit| pair([unit[0], unit[1]])).collect::<Vec<u16>>());
    let text = match bytes {
        [0xff, 0xfe, ..] => units(u16::from_le_bytes),
        [0xfe, 0xff, ..] => units(u16::from_be_bytes),
        // A line with an accent in an older encoding, or one that was cut off.
        _ => bytes.split_inclusive(|&byte| byte == b'\n').map(|line| std::str::from_utf8(line).unwrap_or(GONE)).collect(),
    };
    // UTF-16 without a mark has a zero beside each letter.
    if text.contains('\0') { GONE.to_string() } else { text }
}

/// What `fill` writes into a buffer of the size it is given.
fn text(fill: impl FnOnce(PWSTR, *mut u32) -> bool) -> Option<String> {
    let mut buffer = [0u16; 512];
    let mut size = buffer.len() as u32;
    let filled = fill(PWSTR(buffer.as_mut_ptr()), &mut size);
    let end = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
    filled.then(|| String::from_utf16_lossy(&buffer[..end]))
}

/// The files of a report, with their names in it.
fn files(log: &Path, config: &Path, computer: String, names: &Names) -> Result<Vec<(&'static str, String)>, String> {
    let read = |path: &Path| match fs::read(path) {
        Ok(bytes) => Ok(Some(names.hide(&decode(&bytes)))),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    };
    let mut files = vec![("renver.log", read(log)?.unwrap_or_else(|| "There is no log.\r\n".to_string()))];
    files.extend(read(&log.with_extension("old.log"))?.map(|text| ("renver.old.log", text)));
    files.push(("config.toml", read(config)?.unwrap_or_else(|| "# There is no config file, so all settings are the defaults.\r\n".to_string())));
    files.push(("computer.txt", names.hide(&computer)));
    Ok(files)
}

/// What can matter about this computer.
fn computer() -> String {
    let mut text = format!("Renver {}\r\nWindows {}\r\n", env!("CARGO_PKG_VERSION"), windows_version());
    let mut list = |title: &str, found: Result<Vec<String>, String>| {
        let found = found.unwrap_or_else(|error| vec![error]);
        let found = if found.is_empty() { vec!["none".to_string()] } else { found };
        for name in found {
            // Writing into a text cannot fail.
            let _ = write!(text, "{title}: {name}\r\n");
        }
    };
    list("Graphics card", gpu::names());
    match Apartment::enter().and_then(|_apartment| wasapi::names()) {
        Ok([outputs, microphones]) => {
            list("Output", Ok(outputs));
            list("Microphone", Ok(microphones));
        }
        Err(error) => list("Audio devices", Err(error)),
    }
    text
}

/// Such as `10.0.26100`.
pub fn windows_version() -> String {
    let mut version = OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
    // SAFETY: the struct says how large it is.
    let _ = unsafe { RtlGetVersion(&mut version) };
    format!("{}.{}.{}", version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber)
}

/// `text` without the names of the user, of the computer and of any profile
/// folder.
pub fn anonymous(text: &str, user: &str, computer: &str) -> String {
    Names { users: vec![user.to_string()], computers: vec![computer.to_string()] }.hide(text)
}

/// Replaces the folder after each `\Users\`, whoever it belongs to.
fn profiles(text: &str) -> String {
    let slash = |c: char| matches!(c, '\\' | '/');
    let mut clean = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(slash) {
        let (before, from) = rest.split_at(at);
        clean.push_str(before);
        // In a config file each backslash can be written twice.
        let folder = from.trim_start_matches(slash);
        let name = folder.get(..5).filter(|name| name.eq_ignore_ascii_case("users")).map(|_| &folder[5..]);
        let Some(name) = name.filter(|rest| rest.starts_with(slash)).map(|rest| rest.trim_start_matches(slash)) else {
            clean.push_str(&from[..from.len() - folder.len()]);
            rest = folder;
            continue;
        };
        clean.push_str(&from[..from.len() - name.len()]);
        let end = name.find(|c: char| slash(c) || c.is_control() || "<>:\"|?*".contains(c)).unwrap_or(name.len());
        let mut found = &name[..end];
        if !name[end..].starts_with(slash) {
            // The path ends here, and what comes after it is no part of the
            // name. An apostrophe can be.
            let stops = |(at, c): (usize, char)| match c {
                ',' | ';' | ')' | ']' => true,
                '\'' => !found[at + 1..].starts_with(char::is_alphanumeric),
                _ => false,
            };
            found = &found[..found.char_indices().find(|&found| stops(found)).map_or(found.len(), |(at, _)| at)];
        }
        if !found.trim().is_empty() {
            clean.push_str("user");
        }
        rest = &name[found.len()..];
    }
    clean + rest
}

/// Names that say nothing about anybody. Replacing them would make the log and
/// the settings unreadable. In the path of a profile they are gone all the same.
const COMMON: [&str; 24] = [
    "admin", "administrator", "audio", "clip", "clips", "computer", "config", "desktop", "discord", "driver", "game", "games", "gamer", "gaming", "home",
    "player", "record", "recording", "renver", "user", "users", "video", "videos", "windows",
];

/// Replaces each name with what stands beside it, in one go, so that no name is
/// looked for in what replaced another.
fn replace(text: &str, names: Vec<(&str, &str)>) -> String {
    let lower = |text: &str| text.chars().flat_map(char::to_lowercase).collect::<Vec<char>>();
    let mut names: Vec<(Vec<char>, &str)> = names.into_iter().map(|(name, with)| (lower(name.trim()), with)).collect();
    names.retain(|(name, _)| !name.is_empty() && !COMMON.contains(&name.iter().collect::<String>().as_str()));
    // The name of the computer often holds that of the user.
    names.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));

    let mut clean = String::with_capacity(text.len());
    let (mut rest, mut before) = (text, None);
    while let Some(first) = rest.chars().next() {
        let found = names.iter().find_map(|(name, with)| {
            let len = starts_with(rest, name)?;
            // A short name is a part of too many words.
            let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
            (name.len() >= 4 || !word(before) && !word(rest[len..].chars().next())).then_some((len, *with))
        });
        let (len, with) = found.unwrap_or((first.len_utf8(), &rest[..first.len_utf8()]));
        clean.push_str(with);
        before = rest[..len].chars().next_back();
        rest = &rest[len..];
    }
    clean
}

/// How many bytes of `text` are `name`, which is in lower case.
fn starts_with(text: &str, name: &[char]) -> Option<usize> {
    let mut name = name.iter();
    for (at, c) in text.char_indices() {
        if name.len() == 0 {
            return Some(at);
        }
        if !c.to_lowercase().all(|c| name.next() == Some(&c)) {
            return None;
        }
    }
    (name.len() == 0).then_some(text.len())
}

/// A ZIP with these files, not compressed.
fn zip(files: &[(&str, String)], time: SYSTEMTIME) -> Vec<u8> {
    let clock = (time.wHour << 11) | (time.wMinute << 5) | (time.wSecond / 2);
    let date = (time.wYear.saturating_sub(1980) << 9) | (time.wMonth << 5) | time.wDay;
    let (mut zip, mut list) = (Vec::new(), Vec::new());
    for (name, text) in files {
        // What both the entry and its line in the list say: version 2.0, no
        // flags, stored, the time, the checksum, both sizes, and the lengths of
        // the name and of the extra field.
        let mut about = Vec::new();
        [20, 0, 0, clock, date].iter().for_each(|half: &u16| about.extend(half.to_le_bytes()));
        [crc32(text.as_bytes()), text.len() as u32, text.len() as u32].iter().for_each(|word| about.extend(word.to_le_bytes()));
        [name.len() as u16, 0].iter().for_each(|half| about.extend(half.to_le_bytes()));

        list.extend(b"PK\x01\x02\x14\x00");
        list.extend(&about);
        // No comment, first disk, no attributes.
        list.extend([0; 10]);
        list.extend((zip.len() as u32).to_le_bytes());
        list.extend(name.as_bytes());

        zip.extend(b"PK\x03\x04");
        zip.extend(about);
        zip.extend(name.as_bytes());
        zip.extend(text.as_bytes());
    }
    let (start, size, count) = (zip.len() as u32, list.len() as u32, files.len() as u16);
    zip.extend(list);
    zip.extend(b"PK\x05\x06\0\0\0\0");
    [count, count].iter().for_each(|half| zip.extend(half.to_le_bytes()));
    [size, start].iter().for_each(|word| zip.extend(word.to_le_bytes()));
    zip.extend([0; 2]);
    zip
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |crc, &byte| (0..8).fold(crc ^ u32::from(byte), |crc, _| (crc >> 1) ^ if crc & 1 == 1 { 0xedb8_8320 } else { 0 }))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use windows::Win32::Foundation::SYSTEMTIME;

    use super::{Names, anonymous, crc32, files, named_after, short, zip};

    #[test]
    fn the_user_and_the_computer_are_replaced_in_any_case() {
        assert_eq!(anonymous(r"C:\Users\Zoë\Videos on ZOE-PC", "Zoë", "ZOE-PC"), r"C:\Users\user\Videos on computer");
        assert_eq!(anonymous(r"c:\users\ZOË\Videos on zoe-pc, ZOË's", "zoë", "Zoe-Pc"), r"c:\users\user\Videos on computer, user's");
        assert_eq!(anonymous("D:/zoë/clips and D:/Zoë_2", "Zoë", "PC"), "D:/user/clips and D:/user_2");
        // The name of the computer is often made from that of the user.
        assert_eq!(anonymous("alex-pc and alex", "Alex", "ALEX-PC"), "computer and user");
    }

    #[test]
    fn a_short_name_is_only_replaced_as_a_word() {
        assert_eq!(anonymous("Max has the maximum of 60 FPS", "max", "PC"), "user has the maximum of 60 FPS");
        assert_eq!(anonymous("a PC with a map", "A", "PC"), "user computer with user map");
        // A longer one is also hidden inside of words.
        assert_eq!(anonymous(r"D:\AlexGames", "alex", "PC"), r"D:\userGames");
    }

    #[test]
    fn a_name_that_is_a_common_word_is_only_replaced_in_paths() {
        let text = "games = ['D:\\Games\\a.exe'] # game in C:\\Users\\Game\\Videos";
        assert_eq!(anonymous(text, "Game", "GAMES"), "games = ['D:\\Games\\a.exe'] # game in C:\\Users\\user\\Videos");
    }

    #[test]
    fn an_empty_name_replaces_nothing() {
        assert_eq!(anonymous("nothing here", "", " "), "nothing here");
    }

    #[test]
    fn other_profiles_are_replaced_too() {
        for (text, clean) in [
            (r"C:\Users\John Smith\Videos\a.mp4", r"C:\Users\user\Videos\a.mp4"),
            (r"C:\\Users\\O'Brien\\Videos", r"C:\\Users\\user\\Videos"),
            ("d:/users/Ann/x and D:/Users/Bob/y", "d:/users/user/x and D:/Users/user/y"),
            (r"C:\Users\Ann", r"C:\Users\user"),
            (r"C:\Users\Ann: access denied", r"C:\Users\user: access denied"),
            (r"games = ['C:\Users\Ann', 'D:\a\b.exe']", r"games = ['C:\Users\user', 'D:\a\b.exe']"),
            ("C:\\Users\\Ann\nD:\\Bob", "C:\\Users\\user\nD:\\Bob"),
            (r"C:\Users\", r"C:\Users\"),
            // Not a folder.
            (r"two users \ three", r"two users \ three"),
        ] {
            assert_eq!(anonymous(text, "nobody-here", "no-computer"), clean, "{text}");
        }
    }

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn report(name: &str, old: bool, config: Option<&[u8]>) -> Vec<(&'static str, String)> {
        let folder = Folder(std::env::temp_dir().join(format!("renver-report-{name}-{}", std::process::id())));
        std::fs::create_dir_all(&folder.0).unwrap();
        let (log, path) = (folder.0.join("renver.log"), folder.0.join("config.toml"));
        std::fs::write(&log, "saved C:\\Users\\Zoë\\Videos\\a.mp4\n").unwrap();
        if old {
            std::fs::write(folder.0.join("renver.old.log"), "ZOË on ZOE-PC\n").unwrap();
        }
        if let Some(config) = config {
            std::fs::write(&path, config).unwrap();
        }
        let names = Names { users: ["Zoë", "zoe_x", "Şahin"].map(str::to_string).to_vec(), computers: vec!["ZOE-PC".to_string()] };
        files(&log, &path, "Output: Zoë's headphones\n".to_string(), &names).unwrap()
    }

    #[test]
    fn a_report_holds_these_files_and_nobodys_name() {
        let files = report("full", true, Some("output_dir = \"D:/zoe_x/Zoë\"\n".as_bytes()));
        let names: Vec<_> = files.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, ["renver.log", "renver.old.log", "config.toml", "computer.txt"]);
        for (name, text) in &files {
            let text = text.to_lowercase();
            assert!(text.contains("user") && !["zoë", "zoe"].iter().any(|name| text.contains(name)), "{name}: {text}");
        }
    }

    #[test]
    fn a_config_that_is_not_utf_8_does_not_give_the_name_away() {
        let text = "# Zoë, zoe_x and Şahin\r\nfps = 30\r\n";
        let units = |bytes: fn(u16) -> [u8; 2], mark: &str| (mark.to_string() + text).encode_utf16().flat_map(bytes).collect::<Vec<u8>>();
        let wide: Vec<u8> = "\u{feff}".chars().chain(text.chars()).flat_map(|c| u32::from(c).to_le_bytes()).collect();
        let cases = [
            ("little", units(u16::to_le_bytes, "\u{feff}")),
            ("big", units(u16::to_be_bytes, "\u{feff}")),
            ("little-bare", units(u16::to_le_bytes, "")),
            ("big-bare", units(u16::to_be_bytes, "")),
            ("wide", wide),
            ("ansi", b"# Zo\xeb, zoe_x and \xdeahin\r\nfps = 30\r\n".to_vec()),
            // As when PowerShell adds lines to a file.
            ("mixed", [b"fps = 30\r\n".to_vec(), units(u16::to_le_bytes, "")].concat()),
        ];
        for (name, bytes) in cases {
            let config = &report(name, false, Some(&bytes))[1].1;
            // Also not with something between its letters or in place of one.
            let left: String = config.to_lowercase().chars().filter(char::is_ascii_alphabetic).collect();
            assert!(!left.contains("zo") && !left.contains("ahin"), "{name}: {config}");
            // What can be read is there, and what is missing is said.
            assert_eq!(config.matches("left out").count(), usize::from(!matches!(name, "little" | "big")), "{name}: {config}");
            assert_eq!(config.ends_with("fps = 30\r\n"), matches!(name, "little" | "big" | "ansi"), "{name}: {config}");
        }
    }

    #[test]
    fn the_short_name_of_the_home_folder_is_replaced_too() {
        let home = format!("Zoe Hansen {}", std::process::id());
        let folder = Folder(std::env::temp_dir().join(&home));
        std::fs::create_dir_all(&folder.0).unwrap();
        let short = short(&folder.0).unwrap();
        let names = Names { users: named_after(&folder.0), computers: Vec::new() };
        for name in [short, home] {
            assert_eq!(names.hide(&format!(r"D:\Profiles\{name}\clips")), r"D:\Profiles\user\clips");
        }
    }

    #[test]
    fn what_is_missing_is_said_and_odd_bytes_are_no_obstacle() {
        let files = report("bare", false, None);
        let names: Vec<_> = files.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, ["renver.log", "config.toml", "computer.txt"]);
        assert!(files[1].1.contains("no config file"), "{}", files[1].1);
        assert!(report("odd", false, Some(b"# Zo\xeb\nfps = 30\n"))[1].1.ends_with("fps = 30\n"));
    }

    #[test]
    fn the_zip_can_be_read_back() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        let time = SYSTEMTIME { wYear: 2026, wMonth: 12, wDay: 23, wHour: 20, wMinute: 15, wSecond: 31, ..Default::default() };
        let files = [("a.txt", "one".to_string()), ("empty.txt", String::new()), ("b.txt", "zwei ë".to_string())];
        let zip = zip(&files, time);
        let half = |at: usize| u16::from_le_bytes(zip[at..at + 2].try_into().unwrap());
        let word = |at: usize| u32::from_le_bytes(zip[at..at + 4].try_into().unwrap());

        let end = zip.len() - 22;
        assert_eq!((word(end), half(end + 8), half(end + 10)), (0x0605_4b50, 3, 3));
        let mut at = word(end + 16) as usize;
        assert_eq!(at + word(end + 12) as usize, end);
        for (name, text) in &files {
            assert_eq!(word(at), 0x0201_4b50);
            assert_eq!((half(at + 12), half(at + 14)), (20 << 11 | 15 << 5 | 15, 46 << 9 | 12 << 5 | 23));
            assert_eq!((word(at + 16), word(at + 20), word(at + 24)), (crc32(text.as_bytes()), text.len() as u32, text.len() as u32));
            assert_eq!(&zip[at + 46..at + 46 + name.len()], name.as_bytes());
            let start = word(at + 42) as usize;
            assert_eq!((word(start), word(start + 14)), (0x0403_4b50, crc32(text.as_bytes())));
            let data = start + 30 + name.len();
            assert_eq!(&zip[data..data + text.len()], text.as_bytes());
            at += 46 + name.len();
        }
        assert_eq!(at, end);
    }
}
