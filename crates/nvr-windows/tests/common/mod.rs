//! What the tests with real windows share.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use nvr_windows::processes;

/// For all that is not the clip: the computer can be slow.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// The program of `examples/test-window.rs`: the one that `RENVER_TEST_WINDOW`
/// names, or one near the test. Tests can also run on a computer that did not
/// build them.
pub fn test_window() -> PathBuf {
    if let Some(program) = std::env::var_os("RENVER_TEST_WINDOW") {
        return program.into();
    }
    // Cargo builds the examples somewhere above the folder of the tests. How
    // far above depends on its version.
    let own = std::env::current_exe().unwrap();
    let near = |dir: &Path| ["test-window.exe", "examples/test-window.exe"].map(|name| dir.join(name)).into_iter().find(|path| path.is_file());
    own.ancestors().find_map(near).expect("no test-window.exe, set RENVER_TEST_WINDOW to its path")
}

/// A folder of its own for one run, removed with it.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("renver-{name}-{}-{nanos}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // The folder is gone after this.
            eprintln!("{}", std::fs::read_to_string(self.0.join("renver.log")).unwrap_or_default());
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One test at a time: they would take the processor from each other, and hear
/// each other's sound.
pub fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    let guard = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    // Software, so that any computer can run the tests. A computer with a real
    // graphics card sets the variable to something else.
    if std::env::var_os("NVR_TEST_ENCODER").is_none() {
        // SAFETY: Windows guards its environment, and only the test that holds
        // the lock changes it.
        unsafe { std::env::set_var("NVR_TEST_ENCODER", "software") };
    }
    guard
}

/// The test window, closed when dropped.
pub struct TestWindow(pub Child);

impl TestWindow {
    /// Starts it and waits until it can be seen.
    pub fn open(program: &Path, args: &[&str]) -> Self {
        let window = Self(Command::new(program).args(["--size", "640x360", "--wait"]).args(args).stdin(Stdio::piped()).spawn().unwrap());
        let start = Instant::now();
        loop {
            if let Some(found) = processes::windows().iter().find(|found| found.pid == window.0.id()) {
                assert_eq!((found.width, found.height, found.fullscreen), (640, 360, false));
                return window;
            }
            assert!(start.elapsed() < PATIENCE, "the test window did not appear");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
