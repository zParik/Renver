//! Input helper for nvr.
//!
//! Wayland shows key presses only to the window that has the focus, so the
//! daemon cannot see the keys that go to a game. This program reads them from
//! `/dev/input`. It is installed with the group `input` and the setgid bit,
//! which is the only right it has, and it reports the inputs that the overlay
//! shows and nothing else. See the library part of this crate for the messages.
//!
//! It runs only for the `nvr` in its own folder. That keeps other programs
//! from starting it as they please. It is no wall against a program that the
//! same user runs and that is written to get past it: such a program can
//! change what a running `nvr` does.

use std::ffi::{CStr, OsStr};
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use nvr_input_helper::{GREETING, INPUTS, KEYS_FLAG, Message, NOT_ALLOWED, NOT_NVR, WHEEL_DOWN, WHEEL_UP, bit, listed};

/// The folder with the input devices.
const DEVICES: &CStr = c"/dev/input";
/// The least time between two reports of movement alone. A mouse can send
/// thousands of steps a second, and a video has 240 frames at most.
const MOTION_INTERVAL: Duration = Duration::from_millis(4);

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const SYN_DROPPED: u16 = 3;
const REL_X: u16 = 0;
const REL_Y: u16 = 1;
const REL_WHEEL: u16 = 8;

/// One bit per key code, up to the kernel's `KEY_MAX`.
type KeyBits = [u8; 96];

/// Number of the ioctl that reads `KeyBits` with the evdev command `command`.
const fn read_key_bits(command: libc::c_ulong) -> libc::c_ulong {
    (2 << 30) | ((size_of::<KeyBits>() as libc::c_ulong) << 16) | ((b'E' as libc::c_ulong) << 8) | command
}

/// The keys a device has.
const EVIOCGBIT_KEY: libc::c_ulong = read_key_bits(0x20 + EV_KEY as libc::c_ulong);
/// The keys that are held on a device.
const EVIOCGKEY: libc::c_ulong = read_key_bits(0x18);

/// Those of the inputs in `wanted` that are among the keys of the device `fd`
/// that `request` asks for.
fn inputs(fd: RawFd, request: libc::c_ulong, wanted: u128) -> u128 {
    let mut keys: KeyBits = [0; 96];
    // SAFETY: both requests write at most the size encoded in them, which is
    // the size of `keys`.
    if unsafe { libc::ioctl(fd, request as _, keys.as_mut_ptr()) } < 0 {
        return 0;
    }
    INPUTS.iter().filter(|code| keys[**code as usize / 8] >> (**code % 8) & 1 == 1).filter_map(|code| bit(*code)).sum::<u128>() & wanted
}

/// What one event does to the inputs held on its device.
#[derive(Debug, PartialEq)]
enum Change {
    None,
    Held(u128),
    Wheel(u128),
    Moved(i32, i32),
    /// The kernel dropped events, so the held keys have to be asked for.
    Lost,
}

fn change(held: u128, wanted: u128, kind: u16, code: u16, value: i32) -> Change {
    match (kind, code) {
        (EV_SYN, SYN_DROPPED) => Change::Lost,
        (EV_REL, REL_WHEEL) if value != 0 => Change::Wheel(if value > 0 { WHEEL_UP } else { WHEEL_DOWN }),
        (EV_REL, REL_X) => Change::Moved(value, 0),
        (EV_REL, REL_Y) => Change::Moved(0, value),
        (EV_KEY, _) => match bit(code).filter(|bit| wanted & bit != 0) {
            // A value of 2 is the repeat of a key that stays down.
            Some(bit) => Change::Held(if value == 0 { held & !bit } else { held | bit }),
            None => Change::None,
        },
        _ => Change::None,
    }
}

struct Device {
    path: PathBuf,
    file: File,
    held: u128,
    /// The inputs to report.
    wanted: u128,
}

impl Device {
    /// Reads the waiting events and passes on what they lead to. False once
    /// the device is gone.
    fn read(&mut self, mut tell: impl FnMut(u128, u128, (i32, i32))) -> bool {
        const SIZE: usize = size_of::<libc::input_event>();
        let mut buffer = [0u8; SIZE * 64];
        loop {
            let length = match self.file.read(&mut buffer) {
                Ok(0) => return false,
                Ok(length) => length,
                Err(error) if error.kind() == ErrorKind::WouldBlock => return true,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return false,
            };
            for bytes in buffer[..length].chunks_exact(SIZE) {
                // SAFETY: `bytes` holds one whole event, which is plain data.
                let event: libc::input_event = unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast()) };
                let (wheel, motion) = match change(self.held, self.wanted, event.type_, event.code, event.value) {
                    Change::None => continue,
                    Change::Held(held) => {
                        self.held = held;
                        (0, (0, 0))
                    }
                    Change::Wheel(step) => (step, (0, 0)),
                    Change::Moved(x, y) => (0, (x, y)),
                    Change::Lost => {
                        self.held = inputs(self.file.as_raw_fd(), EVIOCGKEY, self.wanted);
                        (0, (0, 0))
                    }
                };
                tell(self.held, wheel, motion);
            }
        }
    }
}

/// Opens the device at `path` if it has an input in `wanted` and is not open
/// yet. Returns true when that failed for want of permission.
fn open(devices: &mut Vec<Device>, path: PathBuf, wanted: u128) -> bool {
    let is_device = path.file_name().is_some_and(|name| name.as_encoded_bytes().starts_with(b"event"));
    if !is_device || devices.iter().any(|device| device.path == path) {
        return false;
    }
    match File::options().read(true).custom_flags(libc::O_NONBLOCK).open(&path) {
        Ok(file) if inputs(file.as_raw_fd(), EVIOCGBIT_KEY, wanted) != 0 => {
            let held = inputs(file.as_raw_fd(), EVIOCGKEY, wanted);
            devices.push(Device { path, file, held, wanted });
            false
        }
        Ok(_) => false,
        Err(error) => error.kind() == ErrorKind::PermissionDenied,
    }
}

/// Tells which entries of `/dev/input` are new.
///
/// Searching the folder again and again would do as well, but the kernel
/// takes several milliseconds to close an input device. Doing that for every
/// device without a reported input held up the key presses for a tenth of a
/// second each time.
struct Watch(Option<File>);

impl Watch {
    fn start() -> Self {
        // SAFETY: the descriptor is new and owned by the `File` alone, and
        // the path is a C string.
        unsafe {
            let fd = libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC);
            if fd < 0 {
                return Self(None);
            }
            let file = File::from_raw_fd(fd);
            // A device can be opened once udev has set its group, which
            // comes after its creation.
            let watched = libc::inotify_add_watch(fd, DEVICES.as_ptr(), libc::IN_CREATE | libc::IN_ATTRIB);
            Self((watched >= 0).then_some(file))
        }
    }

    /// The descriptor to wait on. `poll` skips a negative one.
    fn fd(&self) -> RawFd {
        self.0.as_ref().map_or(-1, |file| file.as_raw_fd())
    }

    /// The entries that were added or changed since the last call.
    fn news(&mut self) -> Vec<PathBuf> {
        const HEAD: usize = size_of::<libc::inotify_event>();
        let mut found = Vec::new();
        let mut buffer = [0u8; 4096];
        while let Some(length) = self.0.as_mut().and_then(|file| file.read(&mut buffer).ok()).filter(|length| *length > 0) {
            let mut rest = &buffer[..length];
            while rest.len() >= HEAD {
                // SAFETY: `rest` starts with a whole event, which is plain data.
                let event: libc::inotify_event = unsafe { std::ptr::read_unaligned(rest.as_ptr().cast()) };
                let end = (HEAD + event.len as usize).min(rest.len());
                let name = rest[HEAD..end].split(|byte| *byte == 0).next().unwrap_or_default();
                found.push(Path::new(OsStr::from_bytes(DEVICES.to_bytes())).join(OsStr::from_bytes(name)));
                rest = &rest[end..];
            }
        }
        found
    }
}

/// True when the program `parent` is the `nvr` that belongs to the helper at
/// `helper`. The kernel marks a program whose file was replaced by an update.
fn is_nvr(parent: &Path, helper: &Path) -> bool {
    let parent = parent.as_os_str().as_encoded_bytes();
    let parent = parent.strip_suffix(b" (deleted)").unwrap_or(parent);
    helper.parent().is_some_and(|folder| folder.join("nvr").as_os_str().as_encoded_bytes() == parent)
}

/// True when `nvr` started this process.
fn started_by_nvr() -> bool {
    // The kernel shows a process's program only to a process with the same
    // user and group, so the group `input` is put aside for the look.
    // SAFETY: these calls only read and set the ids of this process.
    let (group, own, parent) = unsafe { (libc::getegid(), libc::getgid(), libc::getppid()) };
    if unsafe { libc::setegid(own) } != 0 {
        return false;
    }
    let program = std::fs::read_link(format!("/proc/{parent}/exe"));
    if unsafe { libc::setegid(group) } != 0 {
        return false;
    }
    matches!((program, std::env::current_exe()), (Ok(program), Ok(helper)) if is_nvr(&program, &helper))
}

/// Writes a message with the movement so far, which starts over at 0. False
/// once nobody listens.
fn send(out: &mut impl Write, state: u128, motion: &mut (i32, i32)) -> bool {
    let (x, y) = std::mem::take(motion);
    let short = |steps: i32| steps.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    out.write_all(&Message { state, motion: (short(x), short(y)) }.encode()).and_then(|()| out.flush()).is_ok()
}

const USAGE: &str = "usage: nvr-input-helper [--version]

Reports the held keys and the mouse to nvr, which starts it by itself and says
which keys. No other program can start it.";

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("--version") => {
            println!("nvr-input-helper {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("--help" | "-h") => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    if !started_by_nvr() {
        eprintln!("nvr-input-helper: only nvr can start this program");
        return ExitCode::from(NOT_NVR);
    }
    let Some(wanted) = std::env::args().skip_while(|arg| arg != KEYS_FLAG).nth(1).and_then(|list| listed(&list)) else {
        eprintln!("nvr-input-helper: nvr did not say which keys to report, it is from another version");
        return ExitCode::FAILURE;
    };
    // Before the search, so that no device slips through between the two.
    let mut watch = Watch::start();
    let mut devices = Vec::new();
    let mut refused = false;
    for entry in std::fs::read_dir(OsStr::from_bytes(DEVICES.to_bytes())).into_iter().flatten().flatten() {
        refused |= open(&mut devices, entry.path(), wanted);
    }
    if refused && devices.is_empty() {
        return ExitCode::from(NOT_ALLOWED);
    }
    let mut out = std::io::stdout().lock();
    if out.write_all(&GREETING).and_then(|()| out.flush()).is_err() {
        return ExitCode::SUCCESS;
    }
    let mut last = 0;
    // Movement that is not reported yet, and when some last was.
    let (mut motion, mut moved) = ((0, 0), Instant::now());
    loop {
        // Also covers what was held at the start, and a device that left
        // with a key down.
        let held = devices.iter().fold(0, |all, device| all | device.held);
        if held != last || (motion != (0, 0) && moved.elapsed() >= MOTION_INTERVAL) {
            (last, moved) = (held, Instant::now());
            if !send(&mut out, held, &mut motion) {
                return ExitCode::SUCCESS;
            }
        }

        let fds = [0, watch.fd()].into_iter().chain(devices.iter().map(|device| device.file.as_raw_fd()));
        let mut waiting: Vec<_> = fds.map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }).collect();
        let rest = match motion {
            (0, 0) => -1,
            _ => MOTION_INTERVAL.saturating_sub(moved.elapsed()).as_millis() as i32 + 1,
        };
        // SAFETY: `waiting` is a valid array of its own length.
        if unsafe { libc::poll(waiting.as_mut_ptr(), waiting.len() as libc::nfds_t, rest) } < 0 && std::io::Error::last_os_error().kind() != ErrorKind::Interrupted {
            return ExitCode::FAILURE;
        }
        // Nothing is ever sent to stdin, so any news is that it closed.
        if waiting[0].revents != 0 {
            return ExitCode::SUCCESS;
        }

        let mut gone = Vec::new();
        for index in 0..devices.len() {
            if waiting[index + 2].revents == 0 {
                continue;
            }
            let others = devices.iter().enumerate().filter(|(other, _)| *other != index).fold(0, |all, (_, device)| all | device.held);
            let mut failed = false;
            let alive = devices[index].read(|held, wheel, (x, y)| {
                motion = (motion.0.saturating_add(x), motion.1.saturating_add(y));
                let held = held | others;
                if held != last || wheel != 0 {
                    last = held;
                    failed |= !send(&mut out, held | wheel, &mut motion);
                }
            });
            if failed {
                return ExitCode::SUCCESS;
            }
            if !alive {
                gone.push(index);
            }
        }
        for index in gone.into_iter().rev() {
            devices.remove(index);
        }
        if waiting[1].revents != 0 {
            for path in watch.news() {
                open(&mut devices, path, wanted);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u16 = 17;
    const ALL: u128 = u128::MAX;

    #[test]
    fn a_key_is_held_from_its_press_to_its_release() {
        let w = bit(W).unwrap();
        assert_eq!(change(0, ALL, EV_KEY, W, 1), Change::Held(w));
        assert_eq!(change(w, ALL, EV_KEY, W, 2), Change::Held(w));
        assert_eq!(change(w | 1, ALL, EV_KEY, W, 0), Change::Held(1));
    }

    #[test]
    fn keys_that_nvr_did_not_ask_for_change_nothing() {
        let wanted = bit(W).unwrap();
        assert_eq!(change(0, wanted, EV_KEY, W, 1), Change::Held(wanted));
        // P, Enter and the right Shift.
        for code in [25, 28, 54] {
            assert_eq!(change(0, wanted, EV_KEY, code, 1), Change::None);
        }
    }

    #[test]
    fn only_the_nvr_next_to_the_helper_counts() {
        let helper = Path::new("/usr/local/bin/nvr-input-helper");
        assert!(is_nvr(Path::new("/usr/local/bin/nvr"), helper));
        assert!(is_nvr(Path::new("/usr/local/bin/nvr (deleted)"), helper));
        for other in ["/usr/bin/bash", "/home/player/nvr", "/usr/local/bin/nvr-kms-helper", "/usr/local/bin/x/nvr"] {
            assert!(!is_nvr(Path::new(other), helper), "{other}");
        }
    }

    #[test]
    fn the_wheel_and_dropped_events_are_told_apart() {
        assert_eq!(change(0, ALL, EV_REL, REL_WHEEL, 1), Change::Wheel(WHEEL_UP));
        assert_eq!(change(0, ALL, EV_REL, REL_WHEEL, -2), Change::Wheel(WHEEL_DOWN));
        assert_eq!(change(0, ALL, EV_REL, REL_X, 5), Change::Moved(5, 0));
        assert_eq!(change(0, ALL, EV_REL, REL_Y, -3), Change::Moved(0, -3));
        assert_eq!(change(0, ALL, EV_SYN, SYN_DROPPED, 0), Change::Lost);
        assert_eq!(change(0, ALL, EV_SYN, 0, 0), Change::None);
    }
}
