//! The log file. The program has no console, so this is all there is to read
//! when something goes wrong.

use std::fmt::{self, Write as _};
use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::SystemInformation::GetLocalTime;

/// A log that has grown beyond this is moved aside at the next start.
const MAX_SIZE: u64 = 5 * 1024 * 1024;

static LOG: Mutex<Option<Log>> = Mutex::new(None);

/// Writes one line to the log, with `format!` arguments. Does nothing until
/// `log::init` has run.
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {
        $crate::log::write(format_args!($($arg)*))
    };
}

/// `%LOCALAPPDATA%\Renver\renver.log`
pub fn path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
    base.join("Renver").join("renver.log")
}

/// Opens the log that `log!` writes to. The recorder matters more than its
/// log, so a log that cannot be opened is done without.
pub fn init(path: &Path) {
    *LOG.lock().unwrap_or_else(PoisonError::into_inner) = Log::open(path).ok();
}

/// What `log!` expands to.
#[doc(hidden)]
pub fn write(message: fmt::Arguments) {
    // Before the lock: what is printed may log something itself.
    let line = line(message);
    // A panic on another thread must not take the log with it.
    if let Some(log) = LOG.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        log.write(&line);
    }
}

pub(crate) fn local_time() -> SYSTEMTIME {
    // SAFETY: takes no arguments and cannot fail.
    unsafe { GetLocalTime() }
}

/// A message with the time, in one line.
fn line(message: fmt::Arguments) -> String {
    let now = local_time();
    let mut line = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} ",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
    );
    // Unlike `format!`, this does not panic when a value fails to print.
    let mut text = String::new();
    let _ = text.write_fmt(message);
    line.extend(text.chars().map(|c| if matches!(c, '\r' | '\n') { ' ' } else { c }));
    line.push('\n');
    line
}

struct Log(File);

impl Log {
    fn open(path: &Path) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if std::fs::metadata(path).is_ok_and(|file| file.len() > MAX_SIZE) {
            // If it cannot be moved, a log that is too long beats none.
            let _ = std::fs::rename(path, path.with_extension("old.log"));
        }
        OpenOptions::new().create(true).append(true).open(path).map(Self)
    }

    fn write(&mut self, line: &str) {
        // The file is unbuffered, so the line reaches the system at once. A
        // full disk must not bring the recorder down.
        let _ = self.0.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{Log, MAX_SIZE, line};

    /// A folder of its own for one test, removed with it.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("renver-log-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The messages of a log, after checking that each line starts with a time.
    fn messages(text: &str) -> Vec<&str> {
        text.lines()
            .map(|line| {
                let shape: String = line.chars().take(20).map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
                assert_eq!(shape, "0000-00-00 00:00:00 ", "{line}");
                &line[20..]
            })
            .collect()
    }

    #[test]
    fn each_message_is_one_line_with_the_time() {
        let folder = Folder::new("lines");
        let path = folder.0.join("sub").join("renver.log");
        let mut log = Log::open(&path).unwrap();
        log.write(&line(format_args!("saved {} clips", 2)));
        log.write(&line(format_args!("broke:\r\nbadly\n")));
        // Read while still open: nothing may wait in a buffer.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.ends_with('\n'));
        assert_eq!(messages(&text), ["saved 2 clips", "broke:  badly "]);
    }

    #[test]
    fn only_a_large_log_is_moved_aside() {
        let folder = Folder::new("rotation");
        let path = folder.0.join("renver.log");
        let old = folder.0.join("renver.old.log");
        std::fs::create_dir_all(&folder.0).unwrap();
        std::fs::write(&old, b"older").unwrap();

        std::fs::File::create(&path).unwrap().set_len(MAX_SIZE).unwrap();
        Log::open(&path).unwrap().write(&line(format_args!("kept")));
        assert!(std::fs::metadata(&path).unwrap().len() > MAX_SIZE);
        assert_eq!(std::fs::read(&old).unwrap(), b"older");

        // The line just added took it over the limit.
        let size = std::fs::metadata(&path).unwrap().len();
        Log::open(&path).unwrap().write(&line(format_args!("fresh")));
        assert_eq!(std::fs::metadata(&old).unwrap().len(), size);
        assert_eq!(messages(&std::fs::read_to_string(&path).unwrap()), ["fresh"]);
    }

    /// Logs while it is printed, as the panic hook does when printing panics.
    struct Loud;

    impl std::fmt::Display for Loud {
        fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            crate::log!("from within");
            f.write_str("around it")
        }
    }

    #[test]
    fn a_message_may_log_while_it_is_put_together() {
        let folder = Folder::new("nested");
        let path = folder.0.join("renver.log");
        super::init(&path);
        let (sender, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            crate::log!("{Loud}");
            let _ = sender.send(());
        });
        assert!(done.recv_timeout(std::time::Duration::from_secs(10)).is_ok(), "it waits for itself");
        // Other tests may log at the same time.
        let text = std::fs::read_to_string(&path).unwrap();
        *super::LOG.lock().unwrap() = None;
        let ours: Vec<&str> = messages(&text).into_iter().filter(|line| ["from within", "around it"].contains(line)).collect();
        assert_eq!(ours, ["from within", "around it"]);
    }

    #[test]
    fn logging_before_the_log_is_open_does_nothing() {
        crate::log!("nobody {}", "listens");
    }
}
