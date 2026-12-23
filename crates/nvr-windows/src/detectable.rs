//! Discord's list of games: which programs are one, and their names. Renver
//! downloads it on the player's computer and keeps the few parts it needs.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::ffi::c_void;
use std::fmt::Write as _;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use serde::Deserialize;
use serde::de::IgnoredAny;
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
use windows::core::{Error, HSTRING, PCWSTR, h, w};

use crate::games::plain;
use crate::log;

const HOST: &HSTRING = h!("discord.com");
const PATH: PCWSTR = w!("/api/v9/applications/detectable");
const AGENT: PCWSTR = w!("Renver");

/// The kept part of the list, in the folder of the log.
const FILE: &str = "discord-games.txt";
/// The first line of that file, before the checksum of the rest.
const FORMAT: &str = "renver-games-1 ";

/// How old the copy gets before Renver asks for a new one.
const CHECK_EVERY: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// How long to wait after a download that failed.
const RETRY_DELAY: Duration = Duration::from_secs(60 * 60);
/// How often the thread looks whether something is due and no game runs.
const STEP_EVERY: Duration = Duration::from_secs(10);

/// The list has 13 MB.
const MAX_ANSWER: usize = 64 * 1024 * 1024;
/// The timeouts of WinHTTP are for a single step, this is for all of them.
const MAX_DOWNLOAD: Duration = Duration::from_secs(10 * 60);

/// The programs that are games.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct List {
    /// By file name, the longest folder first.
    files: HashMap<Box<str>, Vec<Entry>>,
}

/// The folder that a program must be in, empty for any, and the game's name.
type Entry = (Box<str>, Box<str>);

/// One odd entry must not cost the whole list.
#[derive(Deserialize)]
#[serde(untagged)]
enum Entered {
    Known(Application),
    Odd(IgnoredAny),
}

/// The parts of Discord's answer that matter, which may be missing.
#[derive(Deserialize)]
struct Application {
    name: Option<String>,
    executables: Option<Vec<Executable>>,
}

#[derive(Deserialize)]
struct Executable {
    name: Option<String>,
    os: Option<String>,
    is_launcher: Option<bool>,
    arguments: Option<String>,
}

impl List {
    /// Reads Discord's answer.
    pub fn parse(json: &[u8]) -> Result<Self, String> {
        let entries: Vec<Entered> = serde_json::from_slice(json).map_err(|error| error.to_string())?;
        let mut list = Self::default();
        for entry in entries {
            let Entered::Known(application) = entry else { continue };
            let Some(name) = application.name else { continue };
            for program in application.executables.into_iter().flatten() {
                // Renver does not see arguments, and without them the program
                // may be another game.
                let plays = program.os.as_deref() == Some("win32") && program.is_launcher != Some(true) && program.arguments.is_none_or(|arguments| arguments.is_empty());
                if let Some(path) = program.name.filter(|_| plays) {
                    list.add(&path, &name);
                }
            }
        }
        list.finish().ok_or_else(|| "there is no game in it".to_string())
    }

    fn add(&mut self, path: &str, name: &str) {
        // One name ends in a line break, which would not survive the file.
        let clean = |text: &str| text.replace(char::is_control, "").trim().to_string();
        let (path, name) = (plain(&clean(path)), clean(name));
        // `>` stands for the file name alone. That is no other rule here,
        // because no entry has to be the whole path.
        let (folder, file) = split(path.trim_start_matches(['>', '\\']));
        // Whether Java runs a game is told by its window.
        if file.is_empty() || name.is_empty() || matches!(file, "java.exe" | "javaw.exe") {
            return;
        }
        let entries = self.files.entry(file.into()).or_default();
        if entries.iter().all(|(known, _)| **known != *folder) {
            entries.push((folder.into(), name.into()));
        }
    }

    /// The list, unless nothing is on it.
    fn finish(mut self) -> Option<Self> {
        for entries in self.files.values_mut() {
            entries.sort_by_key(|(folder, _)| Reverse(folder.len()));
            entries.shrink_to_fit();
        }
        self.files.shrink_to_fit();
        (!self.files.is_empty()).then_some(self)
    }

    /// The name of the game that `exe` is.
    pub fn name_of(&self, exe: &str) -> Option<&str> {
        let path = plain(exe);
        let (folder, file) = split(&path);
        let ends_with = |end: &str| end.is_empty() || folder.strip_suffix(end).is_some_and(|rest| rest.is_empty() || rest.ends_with('\\'));
        self.files.get(file)?.iter().find(|(end, _)| ends_with(end)).map(|(_, name)| &**name)
    }

    /// How many programs are on it.
    pub(crate) fn len(&self) -> usize {
        self.files.values().map(Vec::len).sum()
    }

    /// Stores the list in a folder, in place of the one that is there. `etag`
    /// is what Discord calls this state of it.
    pub fn save(&self, dir: &Path, etag: Option<&str>) -> io::Result<()> {
        let mut rest = format!("{}\n", etag.unwrap_or_default());
        for (file, entries) in &self.files {
            for (folder, name) in entries {
                let _ = match folder.is_empty() {
                    true => writeln!(rest, "{file}\t{name}"),
                    false => writeln!(rest, "{folder}\\{file}\t{name}"),
                };
            }
        }
        std::fs::create_dir_all(dir)?;
        let new = dir.join(FILE).with_extension("new");
        let written = std::fs::write(&new, format!("{FORMAT}{:016x}\n{rest}", checksum(&rest))).and_then(|()| std::fs::rename(&new, dir.join(FILE)));
        if written.is_err() {
            let _ = std::fs::remove_file(&new);
        }
        written
    }
}

/// Folder and file name of a path from `plain`.
fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('\\').unwrap_or(("", path))
}

/// FNV-1a. It finds a file that was cut off or not written to the end, which is
/// all it is for.
fn checksum(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |sum, byte| (sum ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3))
}

/// The list that is stored in a folder, if there is one and it is whole.
pub fn load(dir: &Path) -> Option<List> {
    read(dir).map(|(list, _)| list)
}

/// The stored list and its ETag.
fn read(dir: &Path) -> Option<(List, Option<String>)> {
    let text = std::fs::read_to_string(dir.join(FILE)).ok()?;
    let (sum, rest) = text.strip_prefix(FORMAT)?.split_once('\n')?;
    if sum != format!("{:016x}", checksum(rest)) {
        return None;
    }
    let (etag, entries) = rest.split_once('\n')?;
    let mut list = List::default();
    for entry in entries.lines() {
        let (path, name) = entry.split_once('\t')?;
        list.add(path, name);
    }
    Some((list.finish()?, (!etag.is_empty()).then(|| etag.to_string())))
}

/// Gives `found` the list that is stored in `dir`, and every newer one. Asks
/// Discord when the copy is missing or old, but not while `busy` is set. All of
/// it happens on a thread that never ends: a download cannot be hurried, so
/// nobody waits for it.
pub fn keep_fresh(dir: PathBuf, busy: Arc<AtomicBool>, found: impl Fn(List) + Send + 'static) {
    let keep = move || {
        // SAFETY: the handle is that of the calling thread and needs no closing.
        let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
        let (mut keeper, list) = Keeper::open(dir);
        if let Some(list) = list {
            found(list);
        }
        loop {
            if let Some(list) = keeper.step(busy.load(Ordering::Relaxed), Instant::now(), download) {
                found(list);
            }
            std::thread::sleep(STEP_EVERY);
        }
    };
    if let Err(error) = std::thread::Builder::new().name("discord-list".to_string()).spawn(keep) {
        log!("Discord's list of games is not used: {error}");
    }
}

/// What Discord said.
enum Answer {
    /// The stored list is still the newest.
    Unchanged,
    New { list: Vec<u8>, etag: Option<String> },
}

/// Decides when to ask for the list, and stores it.
struct Keeper {
    dir: PathBuf,
    /// Of the stored copy.
    etag: Option<String>,
    /// When the list was last known to be the newest. Stored as the time of
    /// the file.
    checked: Option<SystemTime>,
    retry_at: Option<Instant>,
}

impl Keeper {
    fn open(dir: PathBuf) -> (Self, Option<List>) {
        let (list, etag) = read(&dir).map_or((None, None), |(list, etag)| (Some(list), etag));
        let written = || std::fs::metadata(dir.join(FILE)).and_then(|file| file.modified()).ok();
        let checked = list.as_ref().and_then(|_| written());
        (Self { dir, etag, checked, retry_at: None }, list)
    }

    /// Asks with `get`, which is given the ETag, if that is due. Returns a list
    /// that is new.
    fn step(&mut self, busy: bool, now: Instant, get: impl FnOnce(Option<&str>) -> Result<Answer, String>) -> Option<List> {
        // A time in the future has no age, so it counts as old.
        let fresh = self.checked.is_some_and(|at| at.elapsed().is_ok_and(|age| age < CHECK_EVERY));
        if busy || fresh || self.retry_at.is_some_and(|at| now < at) {
            return None;
        }
        let answer = get(self.etag.as_deref()).and_then(|answer| match answer {
            Answer::Unchanged => Ok(None),
            // The answer is dropped here, before anything else is done.
            Answer::New { list, etag } => Ok(Some((List::parse(&list)?, etag))),
        });
        let new = match answer {
            Ok(new) => new,
            Err(error) => {
                log!("Discord's list of games did not come: {error}");
                self.retry_at = Some(now + RETRY_DELAY);
                return None;
            }
        };
        self.checked = Some(SystemTime::now());
        let Some((list, etag)) = new else {
            log!("Discord's list of games has not changed");
            if let Err(error) = self.touch() {
                log!("the time of Discord's list was not stored: {error}");
            }
            return None;
        };
        log!("Discord's list of games came, with {} programs", list.len());
        let stored = list.save(&self.dir, etag.as_deref());
        if let Err(error) = &stored {
            log!("Discord's list of games was not stored: {error}");
        }
        // Without a copy the next answer must be a whole one.
        self.etag = etag.filter(|_| stored.is_ok());
        Some(list)
    }

    fn touch(&self) -> io::Result<()> {
        File::options().write(true).open(self.dir.join(FILE))?.set_modified(SystemTime::now())
    }
}

/// A handle of WinHTTP, closed when dropped.
struct Handle(*mut c_void);

impl Handle {
    fn new(handle: *mut c_void) -> Result<Self, Error> {
        if handle.is_null() { Err(Error::from_thread()) } else { Ok(Self(handle)) }
    }

    fn set(&self, option: u32, value: u32) -> Result<(), Error> {
        // SAFETY: the handle is open, and these options take a DWORD.
        unsafe { WinHttpSetOption(Some(self.0), option, Some(&value.to_ne_bytes())) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is open, and nothing uses it after this.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Asks Discord for the list, unless it is still the one with this ETag.
fn download(etag: Option<&str>) -> Result<Answer, String> {
    fetch(HOST, INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_FLAG_SECURE, etag)
}

/// The same from any server, as the tests have their own.
fn fetch(host: &HSTRING, port: u16, flags: WINHTTP_OPEN_REQUEST_FLAGS, etag: Option<&str>) -> Result<Answer, String> {
    let began = Instant::now();
    let failed = |error: Error| error.to_string();
    // SAFETY: the strings are constants.
    let session = Handle::new(unsafe { WinHttpOpen(AGENT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0) }).map_err(failed)?;
    // SAFETY: the handle is open.
    unsafe { WinHttpSetTimeouts(session.0, 15_000, 15_000, 15_000, 30_000) }.map_err(failed)?;
    // SAFETY: the handle is open, and closed after the one that is made here.
    let connection = Handle::new(unsafe { WinHttpConnect(session.0, host, port, 0) }).map_err(failed)?;
    // SAFETY: as above. No accepted types is a null pointer.
    let request = unsafe { WinHttpOpenRequest(connection.0, w!("GET"), PATH, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags) };
    let request = Handle::new(request).map_err(failed)?;
    request.set(WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP).map_err(failed)?;
    // Authentication too: Windows could offer the player's account.
    request.set(WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION).map_err(failed)?;
    // Without it the answer is only larger.
    if let Err(error) = request.set(WINHTTP_OPTION_DECOMPRESSION, WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE) {
        log!("Windows does not unpack downloads, so the list of games is larger: {error}");
    }

    let headers: Option<Vec<u16>> = etag.map(|etag| format!("If-None-Match: {etag}\r\n").encode_utf16().collect());
    // SAFETY: the handle is open, and the headers live until the call returns:
    // the session is not asynchronous.
    unsafe { WinHttpSendRequest(request.0, headers.as_deref(), None, 0, 0, 0) }.map_err(failed)?;
    // SAFETY: the request was sent.
    unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) }.map_err(failed)?;
    match status(&request).map_err(failed)? {
        200 => {}
        304 if etag.is_some() => return Ok(Answer::Unchanged),
        status => return Err(format!("the answer was {status}")),
    }

    let mut list = Vec::new();
    let mut part = vec![0u8; 64 * 1024];
    loop {
        let mut read = 0;
        // SAFETY: `part` is as large as the call is told, and `read` lives
        // through it.
        unsafe { WinHttpReadData(request.0, part.as_mut_ptr().cast(), part.len() as u32, &mut read) }.map_err(failed)?;
        if read == 0 {
            return Ok(Answer::New { list, etag: etag_of(&request) });
        }
        list.extend_from_slice(&part[..read as usize]);
        if list.len() > MAX_ANSWER {
            return Err("the answer is too long".to_string());
        }
        if began.elapsed() > MAX_DOWNLOAD {
            return Err("the answer takes too long".to_string());
        }
    }
}

fn status(request: &Handle) -> Result<u32, Error> {
    let (mut status, mut size) = (0u32, size_of::<u32>() as u32);
    let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
    // SAFETY: with this flag the answer is a DWORD, which `status` has room for.
    unsafe { WinHttpQueryHeaders(request.0, what, PCWSTR::null(), Some((&raw mut status).cast()), &mut size, std::ptr::null_mut()) }?;
    Ok(status)
}

/// None too when it is longer than any that makes sense.
fn etag_of(request: &Handle) -> Option<String> {
    let mut text = [0u16; 256];
    let mut size = size_of_val(&text) as u32;
    // SAFETY: `size` is the size of `text` in bytes, and becomes that of the
    // answer without its zero.
    unsafe { WinHttpQueryHeaders(request.0, WINHTTP_QUERY_ETAG, PCWSTR::null(), Some(text.as_mut_ptr().cast()), &mut size, std::ptr::null_mut()) }.ok()?;
    let etag = String::from_utf16(&text[..size as usize / 2]).ok()?;
    // It becomes a line in the file and in the next request.
    (!etag.is_empty() && !etag.contains(char::is_control)).then_some(etag)
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    use std::time::{Duration, Instant, SystemTime};

    use windows::Win32::Networking::WinHttp::WINHTTP_OPEN_REQUEST_FLAGS;
    use windows::core::h;

    use super::{Answer, CHECK_EVERY, FILE, Keeper, List, MAX_ANSWER, RETRY_DELAY, download, fetch, keep_fresh, load};

    const SAMPLE: &str = r#"[
        {"id": "1", "aliases": ["CS"], "name": "Counter-Strike 2", "hook": true, "executables": [
            {"is_launcher": false, "name": "win64/cs2.exe", "os": "win32"},
            {"is_launcher": false, "name": "cs2", "os": "linux"},
            {"is_launcher": true, "name": "cs2launcher.exe", "os": "win32"}]},
        {"name": "Half-Life 2", "executables": [{"is_launcher": false, "name": ">hl2.exe", "os": "win32"}]},
        {"name": "Portal", "executables": [{"is_launcher": false, "name": "Portal/hl2.exe", "os": "win32"}]},
        {"name": "Portal Mod", "executables": [
            {"is_launcher": false, "name": "portal/HL2.exe", "os": "win32"},
            {"is_launcher": false, "name": "mods/portal/hl2.exe", "os": "win32"}]},
        {"name": "Garry's Mod", "executables": [
            {"arguments": "-game garrysmod", "is_launcher": false, "name": "garrysmod/hl2.exe", "os": "win32"},
            {"arguments": "-game garrysmod", "is_launcher": false, "name": "gmod.exe", "os": "win32"}]},
        {"name": "Spiral Knights", "executables": [
            {"is_launcher": false, "name": "java_vm/javaw.exe", "os": "win32"},
            {"is_launcher": false, "name": ">java.exe", "os": "win32"}]},
        {"name": "Pok\u00e9mon \"Uranium\"\r", "executables": [{"name": "uranium.exe", "os": "win32", "arguments": null}]},
        {"name": "Mobile only", "executables": []}
    ]"#;

    fn sample() -> List {
        List::parse(SAMPLE.as_bytes()).unwrap()
    }

    /// A folder of its own for one test, removed with it.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("renver-list-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// With a copy of the sample that was checked so long ago.
        fn with_copy(name: &str, age: Duration) -> Self {
            let folder = Self::new(name);
            // Two folders down, where nothing is yet.
            sample().save(&folder.lists(), Some("W/\"one\"")).unwrap();
            let file = File::options().write(true).open(folder.lists().join(FILE)).unwrap();
            file.set_modified(SystemTime::now() - age).unwrap();
            folder
        }

        fn lists(&self) -> PathBuf {
            self.0.join("AppData").join("Renver")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_entry_is_the_end_of_a_path_in_whole_parts() {
        let list = sample();
        for exe in [r"C:\Games\csgo\bin\win64\cs2.exe", "d:/GAMES/bin/Win64/CS2.EXE", r"win64\cs2.exe"] {
            assert_eq!(list.name_of(exe), Some("Counter-Strike 2"), "{exe}");
        }
        for exe in [r"C:\Games\xwin64\cs2.exe", r"C:\Games\cs2.exe", r"C:\win64\xcs2.exe", r"C:\win64\cs2.exe\other.exe", "cs2.exe", ""] {
            assert_eq!(list.name_of(exe), None, "{exe}");
        }
    }

    #[test]
    fn the_longest_path_wins_and_then_the_first_in_the_list() {
        let list = sample();
        assert_eq!(list.name_of(r"C:\Games\hl2.exe"), Some("Half-Life 2"));
        assert_eq!(list.name_of(r"C:\Games\xhl2.exe"), None);
        assert_eq!(list.name_of(r"C:\Games\Portal\hl2.exe"), Some("Portal"));
        assert_eq!(list.name_of(r"C:\Mods\Portal\hl2.exe"), Some("Portal Mod"));
    }

    #[test]
    fn launchers_other_systems_and_entries_with_arguments_are_left_out() {
        let list = sample();
        assert_eq!(list.name_of(r"C:\x\cs2launcher.exe"), None);
        assert_eq!(list.name_of("/usr/bin/cs2"), None);
        assert_eq!(list.name_of(r"C:\x\gmod.exe"), None);
        // It is still the program of another game.
        assert_eq!(list.name_of(r"C:\garrysmod\hl2.exe"), Some("Half-Life 2"));
        assert_eq!(list.len(), 5);
    }

    #[test]
    fn java_is_never_on_the_list() {
        for exe in [r"C:\Spiral Knights\java_vm\javaw.exe", r"C:\Java\bin\java.exe", r"C:\Java\bin\javaw.exe"] {
            assert_eq!(sample().name_of(exe), None, "{exe}");
        }
    }

    #[test]
    fn a_name_is_taken_without_what_does_not_belong_to_it() {
        assert_eq!(sample().name_of(r"C:\Uranium.exe"), Some("Pokémon \"Uranium\""));
    }

    #[test]
    fn an_answer_that_is_no_list_is_an_error() {
        for answer in ["", "<html></html>", "[]", "{}", "null", r#"{"message": "404: Not Found", "code": 0}"#, r#"[{"message": "x"}]"#, r#"[{"name": "Mobile only", "executables": []}]"#] {
            assert!(List::parse(answer.as_bytes()).is_err(), "{answer}");
        }
        assert!(List::parse(&SAMPLE.as_bytes()[..SAMPLE.len() / 2]).is_err());
        assert!(List::parse(b"[{\"name\": \"\xff\", \"executables\": [{\"name\": \"a.exe\", \"os\": \"win32\"}]}]").is_err());
    }

    #[test]
    fn a_copy_gives_the_same_list() {
        let folder = Folder::with_copy("same", Duration::ZERO);
        assert_eq!(load(&folder.lists()), Some(sample()));
        assert_eq!(Keeper::open(folder.lists()).0.etag.as_deref(), Some("W/\"one\""));
        // Written over the old one, and nothing else is left.
        sample().save(&folder.lists(), None).unwrap();
        assert_eq!(Keeper::open(folder.lists()).0.etag, None);
        assert_eq!(std::fs::read_dir(folder.lists()).unwrap().count(), 1);
    }

    #[test]
    fn a_damaged_copy_is_none() {
        let folder = Folder::with_copy("damaged", Duration::ZERO);
        let path = folder.lists().join(FILE);
        let good = std::fs::read(&path).unwrap();
        let mut damaged: Vec<Vec<u8>> = (0..good.len()).map(|end| good[..end].to_vec()).collect();
        damaged.push(vec![0; good.len()]);
        damaged.push([&good[..], b"more.exe\tMore\n"].concat());
        damaged.push([&good[..good.len() - 8], &[0; 7], b"\n"].concat());
        damaged.push(b"\xff\xfe".to_vec());
        for bytes in damaged {
            std::fs::write(&path, &bytes).unwrap();
            assert_eq!(load(&folder.lists()), None, "{:?}", String::from_utf8_lossy(&bytes));
        }
        let (keeper, _) = Keeper::open(folder.lists());
        // Or the answer would be that nothing has changed.
        assert!(keeper.etag.is_none() && keeper.checked.is_none());
        assert_eq!(load(&folder.0.join("nothing here")), None);
    }

    /// An answer with one game that the sample does not have.
    fn newer() -> Result<Answer, String> {
        let list = r#"[{"name": "Celeste", "executables": [{"name": "celeste.exe", "os": "win32"}]}]"#;
        Ok(Answer::New { list: list.into(), etag: Some("two".to_string()) })
    }

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    #[test]
    fn a_copy_is_asked_about_when_it_is_missing_or_a_week_old() {
        let now = Instant::now();
        let folder = Folder::with_copy("fresh", 6 * DAY);
        let (mut keeper, list) = Keeper::open(folder.lists());
        assert_eq!(list, Some(sample()));
        assert_eq!(keeper.step(false, now, |_| panic!("asked too early")), None);

        let folder = Folder::with_copy("old", 8 * DAY);
        let (mut keeper, list) = Keeper::open(folder.lists());
        assert_eq!(list, Some(sample()), "an old copy is better than none");
        let list = keeper.step(false, now, |etag| {
            assert_eq!(etag, Some("W/\"one\""));
            newer()
        });
        assert_eq!(list.unwrap().name_of(r"C:\Celeste.exe"), Some("Celeste"));
        assert_eq!(load(&folder.lists()).unwrap().len(), 1);
        assert_eq!(keeper.step(false, now, |_| panic!("asked again")), None);
        // The next start knows all this too.
        let (mut keeper, _) = Keeper::open(folder.lists());
        assert_eq!(keeper.etag.as_deref(), Some("two"));
        assert_eq!(keeper.step(false, now, |_| panic!("asked again")), None);

        // As after a clock that was wrong.
        let folder = Folder::with_copy("future", Duration::ZERO);
        let file = File::options().write(true).open(folder.lists().join(FILE)).unwrap();
        file.set_modified(SystemTime::now() + 30 * DAY).unwrap();
        assert!(Keeper::open(folder.lists()).0.step(false, now, |_| newer()).is_some());

        let folder = Folder::new("missing");
        let (mut keeper, list) = Keeper::open(folder.lists());
        assert_eq!(list, None);
        let list = keeper.step(false, now, |etag| {
            assert_eq!(etag, None);
            newer()
        });
        assert!(list.is_some() && load(&folder.lists()) == list);
    }

    #[test]
    fn an_unchanged_list_is_fresh_for_another_week() {
        let folder = Folder::with_copy("unchanged", 8 * DAY);
        let (mut keeper, _) = Keeper::open(folder.lists());
        assert_eq!(keeper.step(false, Instant::now(), |_| Ok(Answer::Unchanged)), None);
        assert_eq!(keeper.step(false, Instant::now(), |_| panic!("asked again")), None);
        assert_eq!(load(&folder.lists()), Some(sample()));
        assert!(Keeper::open(folder.lists()).0.checked.unwrap().elapsed().unwrap() < CHECK_EVERY);
    }

    #[test]
    fn a_failure_keeps_the_copy_and_is_tried_again_after_an_hour() {
        let folder = Folder::with_copy("failure", 8 * DAY);
        let before = std::fs::read(folder.lists().join(FILE)).unwrap();
        let (mut keeper, _) = Keeper::open(folder.lists());
        let half = || Ok(Answer::New { list: SAMPLE.as_bytes()[..SAMPLE.len() / 2].to_vec(), etag: Some("half".to_string()) });
        let foreign = || Ok(Answer::New { list: b"<html>Sign in to this network</html>".to_vec(), etag: None });
        let mut now = Instant::now();
        for answer in [half(), foreign(), Err("no network".to_string())] {
            assert_eq!(keeper.step(false, now, |_| answer), None);
            assert_eq!(keeper.step(false, now + RETRY_DELAY - Duration::from_secs(1), |_| panic!("asked too early")), None);
            now += RETRY_DELAY;
        }
        assert_eq!(std::fs::read(folder.lists().join(FILE)).unwrap(), before);
        assert_eq!(std::fs::read_dir(folder.lists()).unwrap().count(), 1);
        assert_eq!(keeper.etag.as_deref(), Some("W/\"one\""));
        assert!(keeper.step(false, now, |_| newer()).is_some());
    }

    #[test]
    fn nothing_is_downloaded_while_a_game_is_recorded() {
        let folder = Folder::new("busy");
        let (mut keeper, _) = Keeper::open(folder.lists());
        assert_eq!(keeper.step(true, Instant::now(), |_| panic!("asked during a game")), None);
        assert!(keeper.step(false, Instant::now(), |_| newer()).is_some());
    }

    #[test]
    fn a_list_that_cannot_be_stored_is_used_all_the_same() {
        let folder = Folder::new("no-place");
        // A file where the folder should be.
        std::fs::write(folder.0.join("AppData"), "").unwrap();
        let (mut keeper, _) = Keeper::open(folder.lists());
        assert!(keeper.step(false, Instant::now(), |_| newer()).is_some());
        assert_eq!(keeper.etag, None, "nothing is stored that could be unchanged");
        assert_eq!(keeper.step(false, Instant::now(), |_| panic!("asked again")), None);
    }

    #[test]
    fn the_stored_copy_is_found_without_a_download() {
        let folder = Folder::with_copy("thread", DAY);
        let (sender, found) = mpsc::channel();
        keep_fresh(folder.lists(), Arc::new(AtomicBool::new(false)), move |list| drop(sender.send(list)));
        assert_eq!(found.recv_timeout(Duration::from_secs(20)), Ok(sample()));
    }

    /// What `fetch` makes of an answer from this computer, and the request that
    /// it sent.
    fn asked(etag: Option<&str>, answer: Vec<u8>) -> (Result<Answer, String>, Vec<String>) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let serving = std::thread::spawn(move || {
            let mut stream = server.accept().unwrap().0;
            let lines = BufReader::new(&stream).lines().map(Result::unwrap);
            let request: Vec<String> = lines.take_while(|line| !line.is_empty()).collect();
            // It may have heard enough before the end.
            let _ = stream.write_all(&answer);
            request
        });
        let answer = fetch(h!("127.0.0.1"), port, WINHTTP_OPEN_REQUEST_FLAGS(0), etag);
        (answer, serving.join().unwrap())
    }

    fn answer(head: &str, length: usize, body: &[u8]) -> Vec<u8> {
        [format!("HTTP/1.1 {head}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n").as_bytes(), body].concat()
    }

    #[test]
    fn an_odd_application_is_skipped_by_itself() {
        let good = r#"{"name": "Portal", "executables": [{"name": "Portal/hl2.exe", "os": "win32"}]}"#;
        let odd = [
            r#"{"name": 7, "executables": [{"name": "a.exe", "os": "win32"}]}"#,
            r#"{"name": "A", "executables": {"name": "a.exe"}}"#,
            r#"{"name": "A", "executables": [{"name": ["a.exe"], "os": "win32"}]}"#,
            r#"{"name": "A", "executables": [{"name": "a.exe", "os": "win32", "is_launcher": "no"}]}"#,
            "null",
            "\"A\"",
        ];
        for odd in odd {
            let list = List::parse(format!("[{odd}, {good}]").as_bytes()).unwrap();
            assert_eq!(list.name_of(r"c:\games\portal\hl2.exe"), Some("Portal"), "{odd}");
            assert_eq!(list.name_of(r"c:\games\a.exe"), None, "{odd}");
        }
        assert!(List::parse(format!("[{good}").as_bytes()).is_err());
    }

    #[test]
    fn a_request_says_nothing_about_the_player() {
        let whole = answer("200 OK\r\nETag: W/\"one\"\r\nSet-Cookie: a=b", SAMPLE.len(), SAMPLE.as_bytes());
        let (got, request) = asked(None, whole);
        let Ok(Answer::New { list, etag }) = got else { panic!("no list came") };
        assert_eq!((list.as_slice(), etag.as_deref()), (SAMPLE.as_bytes(), Some("W/\"one\"")));

        assert_eq!(request[0], "GET /api/v9/applications/detectable HTTP/1.1");
        assert!(request.iter().any(|line| line.eq_ignore_ascii_case("User-Agent: Renver")), "{request:?}");
        for line in &request[1..] {
            let name = line.split(':').next().unwrap().to_lowercase();
            assert!(["user-agent", "host", "connection", "accept-encoding"].contains(&name.as_str()), "{line}");
        }
    }

    #[test]
    fn the_etag_is_sent_and_304_means_unchanged() {
        let (got, request) = asked(Some("W/\"one\""), answer("304 Not Modified", 0, b""));
        assert!(matches!(got, Ok(Answer::Unchanged)));
        assert!(request.iter().any(|line| line == "If-None-Match: W/\"one\""), "{request:?}");
        // Nobody asked for it.
        assert!(asked(None, answer("304 Not Modified", 0, b"")).0.is_err());
    }

    #[test]
    fn a_refused_cut_off_or_endless_answer_is_an_error() {
        let error = |answer| match asked(None, answer).0 {
            Ok(Answer::New { list, .. }) => List::parse(&list).unwrap_err(),
            Ok(Answer::Unchanged) => panic!("unchanged"),
            Err(error) => error,
        };
        assert_eq!(error(answer("404 Not Found", 2, b"[]")), "the answer was 404");
        assert_eq!(error(answer("429 Too Many Requests", SAMPLE.len(), SAMPLE.as_bytes())), "the answer was 429");
        assert!(!error(answer("200 OK", SAMPLE.len(), &SAMPLE.as_bytes()[..300])).is_empty());
        assert_eq!(error(answer("200 OK", MAX_ANSWER + 1, &vec![b' '; MAX_ANSWER + 1])), "the answer is too long");
    }

    #[test]
    #[ignore = "needs the internet"]
    fn discord_gives_the_list() {
        let folder = Folder::new("internet");
        let (sender, found) = mpsc::channel();
        let began = Instant::now();
        keep_fresh(folder.lists(), Arc::new(AtomicBool::new(false)), move |list| drop(sender.send(list)));
        let list = found.recv_timeout(Duration::from_secs(120)).expect("no list came");
        let size = std::fs::metadata(folder.lists().join(FILE)).unwrap().len();
        println!("{} programs after {:?}, {size} bytes stored", list.len(), began.elapsed());
        assert!(list.name_of(r"C:\Games\game\bin\win64\cs2.exe").is_some());
        assert!(list.name_of(r"C:\Games\Roblox\RobloxPlayerBeta.exe").is_some());
        assert!(list.name_of(r"C:\Riot Games\League of Legends\Game\League of Legends.exe").is_some());
        assert_eq!(load(&folder.lists()), Some(list));

        let (keeper, _) = Keeper::open(folder.lists());
        println!("the ETag is {:?}", keeper.etag);
        assert!(keeper.etag.is_some());
        assert!(matches!(download(keeper.etag.as_deref()), Ok(Answer::Unchanged)));
    }
}
