//! What runs on this computer: its processes, which started which, and its open
//! windows.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, PoisonError};

use windows::Win32::Foundation::{ERROR_INVALID_PARAMETER, FILETIME, HANDLE, HWND, LPARAM, RECT, WAIT_TIMEOUT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
    WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, Error, Owned, PWSTR, w};

use crate::window::{View, Window};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    /// The process that started it. That one may be gone, and its id may
    /// belong to another process by now: `Tree` tells.
    pub parent: u32,
    /// When it started, in units of 100 ns, 0 when Windows does not say.
    pub created: u64,
    /// Full path, or only the file name when Windows does not give the path.
    pub exe: String,
}

/// A process of the last list, kept open: Windows gives its id to no other
/// meanwhile, so what it said about the process once still holds.
struct Known {
    _process: Owned<HANDLE>,
    created: u64,
    exe: String,
    /// Whether the list that is being made has it.
    listed: bool,
}

// SAFETY: the handle of a process can be used and closed on any thread.
unsafe impl Send for Known {}

/// The processes of the last list that Windows lets Renver open, by their ids.
/// Asking about each of a few hundred again takes milliseconds, and the list is
/// made every second beside a game.
static KNOWN: Mutex<BTreeMap<u32, Known>> = Mutex::new(BTreeMap::new());

/// How long a process has run before what it says is kept, in units of 100 ns.
/// Wine gives one that is still being started a time that is not its own, far
/// in the future, and such an answer would stay.
const SETTLED: u64 = 2 * 10_000_000;

/// All processes. Empty if Windows does not list them.
pub fn list() -> Vec<Process> {
    // SAFETY: the snapshot is closed when dropped.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map(|handle| Owned::new(handle)) }) else {
        return Vec::new();
    };
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut found = Vec::new();
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: takes no arguments.
    let settled = units(unsafe { GetSystemTimeAsFileTime() }).saturating_sub(SETTLED);
    // Long enough for any path Windows allows, and one for all processes.
    let mut path = vec![0u16; 32_768];
    // SAFETY: the snapshot is open, and the entry says how large it is.
    let mut more = unsafe { Process32FirstW(*snapshot, &mut entry) };
    while more.is_ok() {
        let pid = entry.th32ProcessID;
        let (created, exe) = match known.get_mut(&pid) {
            Some(known) => {
                known.listed = true;
                (known.created, Some(known.exe.clone()))
            }
            None => match details(pid, &mut path) {
                // Only a whole answer is kept: what is missing may come later.
                Some((process, created, Some(exe))) if (1..=settled).contains(&created) => {
                    known.insert(pid, Known { _process: process, created, exe: exe.clone(), listed: true });
                    (created, Some(exe))
                }
                Some((_, created, exe)) => (created, exe),
                None => (0, None),
            },
        };
        let exe = exe.unwrap_or_else(|| {
            let len = entry.szExeFile.iter().position(|&unit| unit == 0).unwrap_or(entry.szExeFile.len());
            String::from_utf16_lossy(&entry.szExeFile[..len])
        });
        found.push(Process { pid, parent: entry.th32ParentProcessID, created, exe });
        // SAFETY: as above.
        more = unsafe { Process32NextW(*snapshot, &mut entry) };
    }
    // Windows does not list a process that has ended, also while it is open.
    known.retain(|_, known| std::mem::take(&mut known.listed));
    found
}

/// A process, opened, with when it started and the path of its program.
/// Windows keeps all of it to itself for some processes, such as protected
/// ones, and may give no path for others. `path` is room for the path.
fn details(pid: u32, path: &mut [u16]) -> Option<(Owned<HANDLE>, u64, Option<String>)> {
    // SAFETY: the process is closed when dropped.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map(|handle| Owned::<HANDLE>::new(handle)) }.ok()?;
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    let mut len = path.len() as u32;
    // SAFETY: the process is open, and `len` is the size of `path` until the
    // call replaces it with the length of what it wrote.
    let (created, exe) = unsafe {
        let known = GetProcessTimes(*process, &mut created, &mut exited, &mut kernel, &mut user).is_ok();
        let created = if known { units(created) } else { 0 };
        let named = QueryFullProcessImageNameW(*process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len).is_ok();
        (created, named.then(|| String::from_utf16_lossy(&path[..len as usize])))
    };
    Some((process, created, exe))
}

/// The path of the program that a process runs.
pub fn path(pid: u32) -> Option<String> {
    details(pid, &mut vec![0; 32_768])?.2
}

/// Why a process cannot be kept open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotHeld {
    /// It has ended since it was listed.
    Gone,
    /// Windows does not allow it.
    Refused,
}

impl From<Error> for NotHeld {
    fn from(error: Error) -> Self {
        // What Windows says about an id that no process has.
        if error.code() == ERROR_INVALID_PARAMETER.to_hresult() { Self::Gone } else { Self::Refused }
    }
}

/// A process that is kept open, so that Windows gives its id to no other.
pub struct Held(Owned<HANDLE>);

impl Held {
    pub fn open(process: &Process) -> Result<Self, NotHeld> {
        // SAFETY: the handle is closed when dropped.
        let held = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, process.pid).map(|handle| Self(Owned::new(handle))) }?;
        let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: the process is open, and the call fills in the four times.
        unsafe { GetProcessTimes(*held.0, &mut created, &mut exited, &mut kernel, &mut user) }?;
        // Another process may have got the id since then.
        (units(created) == process.created && held.runs()).then_some(held).ok_or(NotHeld::Gone)
    }

    pub fn runs(&self) -> bool {
        // Not by the exit code: a process may end with the one that stands for
        // a running process.
        // SAFETY: the process is open, and the call does not wait.
        unsafe { WaitForSingleObject(*self.0, 0) == WAIT_TIMEOUT }
    }
}

/// A time in units of 100 ns.
fn units(time: FILETIME) -> u64 {
    u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
}

/// Which process started which.
pub struct Tree {
    parents: HashMap<u32, u32>,
}

impl Tree {
    pub fn new(processes: &[Process]) -> Self {
        let created: HashMap<u32, u64> = processes.iter().map(|process| (process.pid, process.created)).collect();
        let mut tree = Self { parents: HashMap::new() };
        for process in processes {
            let Some(&parent) = created.get(&process.parent) else { continue };
            // The id of a parent that is gone can belong to a later process.
            let reused = parent != 0 && process.created != 0 && parent > process.created;
            // Without creation times that can even make a circle.
            if !reused && !tree.contains(process.pid, process.parent) {
                tree.parents.insert(process.pid, process.parent);
            }
        }
        tree
    }

    /// The process that started `pid`, if it still runs.
    pub fn parent(&self, pid: u32) -> Option<u32> {
        self.parents.get(&pid).copied()
    }

    /// Whether `pid` is `root` or was started by it, directly or through
    /// others.
    pub fn contains(&self, root: u32, pid: u32) -> bool {
        std::iter::successors(Some(pid), |&pid| self.parent(pid)).any(|pid| pid == root)
    }
}

/// The windows a player can see. Sizes are real pixels only on a thread that is
/// aware of the DPI of each monitor.
pub fn windows() -> Vec<Window> {
    open_windows().into_iter().filter(|window| window.view == View::Shown).collect()
}

/// The process that a window belongs to, 0 when it is gone.
///
/// An app from the Microsoft Store can sit in a frame that Windows draws, and
/// the frame belongs to a process of Windows. The app's own window is in it.
pub fn owner(window: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: both calls answer the handle of a closed window with an error,
    // and the id is written into a live variable.
    unsafe {
        let inside = if class_of(window) == "ApplicationFrameWindow" {
            FindWindowExW(Some(window), None, w!("Windows.UI.Core.CoreWindow"), None).ok()
        } else {
            None
        };
        GetWindowThreadProcessId(inside.unwrap_or(window), Some(&mut pid));
    }
    pid
}

/// The same with those that are minimised or on another virtual desktop. The
/// size of a minimised one says nothing. A window that a program has hidden,
/// such as one in the tray, is in neither list.
pub fn open_windows() -> Vec<Window> {
    unsafe extern "system" fn collect(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `EnumWindows` passes on the vector it was given below.
        unsafe { (*(found.0 as *mut Vec<HWND>)).push(window) };
        true.into()
    }
    let mut found: Vec<HWND> = Vec::new();
    // SAFETY: the vector outlives the call, which is the only one to use it.
    // Without a list there is no window to record, which is what is returned.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&raw mut found as isize)) };
    // SAFETY: takes no arguments.
    let foreground = unsafe { GetForegroundWindow() };
    found.into_iter().filter_map(|window| describe(window, window == foreground)).collect()
}

/// `None` for a window that a program does not show. Any window can close at any time,
/// and is then left out as well.
fn describe(window: HWND, focused: bool) -> Option<Window> {
    let mut cloaked = 0u32;
    let minimised;
    let mut area = RECT::default();
    let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: the calls answer a handle of a closed window with an error, and
    // each writes only into the variable of the size it is given.
    unsafe {
        let tool = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
        minimised = IsIconic(window).as_bool();
        if tool || !IsWindowVisible(window).as_bool() {
            return None;
        }
        // Windows on other virtual desktops and suspended apps are cloaked:
        // visible by every other measure. Without an answer it is not.
        let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32);
        GetWindowRect(window, &mut area).ok()?;
        if !GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut monitor).as_bool() {
            return None;
        }
    }
    let (width, height) = (area.right - area.left, area.bottom - area.top);
    let view = match (cloaked, minimised) {
        (0, false) => View::Shown,
        (0, true) => View::Minimised,
        _ => View::Cloaked,
    };
    (minimised || width > 0 && height > 0).then(|| Window {
        id: window.0 as isize,
        pid: owner(window),
        class: class_of(window),
        width: width.max(0) as u32,
        height: height.max(0) as u32,
        fullscreen: covers(&area, &monitor.rcMonitor),
        focused,
        view,
    })
}

/// The window class, empty for a window that has closed.
fn class_of(window: HWND) -> String {
    // No class name is longer than this.
    let mut name = [0u16; 257];
    // SAFETY: the call writes at most as much as `name` holds.
    let len = unsafe { GetClassNameW(window, &mut name) };
    String::from_utf16_lossy(&name[..len.max(0) as usize])
}

/// Whether `area` covers all of `monitor`.
fn covers(area: &RECT, monitor: &RECT) -> bool {
    area.left <= monitor.left && area.top <= monitor.top && area.right >= monitor.right && area.bottom >= monitor.bottom
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};

    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, RECT, WIN32_ERROR};
    use windows::core::Error;

    use super::{Held, KNOWN, NotHeld, Process, SETTLED, Tree, class_of, covers, list};

    fn process(pid: u32, parent: u32, created: u64) -> Process {
        Process { pid, parent, created, exe: String::new() }
    }

    #[test]
    fn a_tree_holds_a_process_and_all_it_started() {
        let tree = Tree::new(&[process(1, 0, 10), process(2, 1, 20), process(3, 2, 30), process(4, 0, 5)]);
        assert_eq!((tree.parent(3), tree.parent(1)), (Some(2), None));
        assert!(tree.contains(1, 1) && tree.contains(1, 3) && tree.contains(2, 3));
        assert!(!tree.contains(3, 1) && !tree.contains(1, 4) && !tree.contains(4, 1));
    }

    #[test]
    fn a_parent_younger_than_its_child_is_not_its_parent() {
        let tree = Tree::new(&[process(1, 0, 50), process(2, 1, 20)]);
        assert_eq!(tree.parent(2), None);
        assert!(!tree.contains(1, 2));
    }

    #[test]
    fn a_parent_counts_when_a_creation_time_is_not_known() {
        assert_eq!(Tree::new(&[process(1, 0, 0), process(2, 1, 20)]).parent(2), Some(1));
        assert_eq!(Tree::new(&[process(1, 0, 50), process(2, 1, 0)]).parent(2), Some(1));
    }

    #[test]
    fn processes_that_name_each_other_as_parent_do_not_make_a_circle() {
        let tree = Tree::new(&[process(1, 2, 0), process(2, 1, 0), process(3, 3, 0)]);
        assert!(!(tree.contains(1, 2) && tree.contains(2, 1)));
        assert_eq!(tree.parent(3), None);
    }

    #[test]
    fn the_class_of_a_window_is_read() {
        // SAFETY: takes no arguments.
        let desktop = unsafe { windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow() };
        assert_eq!(class_of(desktop), "#32769");
        assert_eq!(class_of(Default::default()), "");
    }

    #[test]
    fn this_process_is_listed_with_its_program() {
        let own = std::process::id();
        let processes = list();
        let found = processes.iter().find(|process| process.pid == own).unwrap();
        assert_eq!(found.exe.to_lowercase(), std::env::current_exe().unwrap().to_str().unwrap().to_lowercase());
        assert_ne!(found.created, 0);
    }

    /// Says how long a list takes, with `cargo test -- --ignored`.
    #[test]
    #[ignore = "measures"]
    fn listing_the_processes_is_measured() {
        // The first one asks about every process, unless another test has.
        let start = std::time::Instant::now();
        let count = list().len();
        let first = start.elapsed();
        let start = std::time::Instant::now();
        (0..50).for_each(|_| _ = list());
        eprintln!("{count} processes: {first:?} for the first list, {:?} for a later one", start.elapsed() / 50);
        // SAFETY: takes no arguments.
        let front = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        let start = std::time::Instant::now();
        (0..10_000).for_each(|_| _ = std::hint::black_box(super::owner(front)));
        eprintln!("the owner of the window in front: {:?}", start.elapsed() / 10_000);
    }

    #[test]
    fn a_process_is_listed_the_same_each_time_until_it_ends() {
        let mut child = Command::new("cmd.exe").args(["/c", "set /p x="]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        let pid = child.id();
        let find = || list().into_iter().find(|process| process.pid == pid);
        let kept = || KNOWN.lock().unwrap().contains_key(&pid);
        // Not while it is new: then it is asked about each time.
        assert!(find().is_some() && !kept());
        std::thread::sleep(std::time::Duration::from_millis(SETTLED / 10_000 + 100));
        // Then once more, and from then on from what is kept.
        let first = find().unwrap();
        assert!(first.created != 0 && first.exe.to_lowercase().ends_with(r"\cmd.exe"), "{first:?}");
        assert!(kept());
        assert_eq!(find(), Some(first));
        child.kill().unwrap();
        child.wait().unwrap();
        let start = std::time::Instant::now();
        while find().is_some() {
            assert!(start.elapsed() < std::time::Duration::from_secs(10), "a process that has ended is still listed");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // And with that it is closed.
        assert!(!KNOWN.lock().unwrap().contains_key(&pid));
    }

    #[test]
    fn a_held_process_is_noticed_when_it_ends() {
        // Waits for its standard input.
        let mut child = Command::new("cmd.exe").args(["/c", "set /p x="]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        let listed = list().into_iter().find(|process| process.pid == child.id());
        let held = listed.as_ref().and_then(|listed| Held::open(listed).ok());
        let runs = held.as_ref().is_some_and(Held::runs);
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(runs);
        assert!(!held.unwrap().runs());
        // Its id is no way back to it, nor is one that began at another time.
        assert_eq!(Held::open(&listed.unwrap()).err(), Some(NotHeld::Gone));
        let own = list().into_iter().find(|process| process.pid == std::process::id()).unwrap();
        assert_eq!(Held::open(&Process { created: own.created + 1, ..own }).err(), Some(NotHeld::Gone));
    }

    #[test]
    fn a_process_that_windows_guards_is_not_one_that_has_ended() {
        let why = |error: WIN32_ERROR| NotHeld::from(Error::from(error.to_hresult()));
        assert_eq!(why(ERROR_INVALID_PARAMETER), NotHeld::Gone);
        assert_eq!(why(ERROR_ACCESS_DENIED), NotHeld::Refused);
    }

    #[test]
    fn a_process_that_ends_with_the_code_of_a_running_one_has_ended() {
        let mut child = Command::new("cmd.exe").args(["/c", "set /p x= & exit 259"]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        let held = list().iter().find(|process| process.pid == child.id()).and_then(|listed| Held::open(listed).ok());
        drop(child.stdin.take());
        assert_eq!(child.wait().unwrap().code(), Some(259));
        assert!(!held.unwrap().runs());
    }

    #[test]
    fn a_window_is_fullscreen_only_when_it_covers_its_whole_monitor() {
        let rect = |left, top, right, bottom| RECT { left, top, right, bottom };
        let monitor = rect(1920, 0, 3840, 1080);
        assert!(covers(&monitor, &monitor));
        assert!(covers(&rect(1912, -8, 3848, 1088), &monitor));
        // The taskbar stays visible below this one.
        assert!(!covers(&rect(1912, -8, 3848, 1040), &monitor));
        assert!(!covers(&rect(0, 0, 1920, 1080), &monitor));
    }
}
