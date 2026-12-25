//! Reads the keys and mouse buttons of the input overlay with Raw Input, which
//! needs neither a keyboard hook nor administrator rights.
//!
//! Windows sends this process the keys of every program. All but those that
//! the overlay draws are dropped where they are read, and so are those too
//! while another program than the game is in front.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use nvr_input_helper::{INPUTS, Message, WHEEL_DOWN, WHEEL_UP, bit};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::StationsAndDesktops::{CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, OpenInputDesktop};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyboardLayout, MAPVK_VSC_TO_VK_EX, MapVirtualKeyExW, VIRTUAL_KEY, VK_DECIMAL, VK_LBUTTON, VK_MBUTTON, VK_NUMPAD0,
    VK_NUMPAD1, VK_NUMPAD4, VK_NUMPAD7, VK_RBUTTON, VK_XBUTTON1, VK_XBUTTON2,
};
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use crate::processes;
use nvr_core::inputs::State;

/// How often to look whether the game is still in front, in milliseconds.
/// Nothing tells this thread when another program takes the keys away.
const LOOK_EVERY: u32 = 50;

/// Windows keeps one registration for the whole process, so a reader waits
/// here until the one before it has taken its own back.
static LISTENING: Mutex<()> = Mutex::new(());

/// The thread that reads the inputs, until this is dropped.
pub struct Reader {
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
}

impl Reader {
    /// Reads what goes to the processes in `game`, of the inputs in `wanted`. Does not wait for the
    /// thread: the caller is the one that records.
    pub fn start(game: Arc<Mutex<Vec<u32>>>, wanted: u128) -> Result<Self, String> {
        let (state, stop) = (Arc::new(Mutex::new(State::default())), Arc::new(AtomicBool::new(false)));
        let run = {
            let (state, stop) = (state.clone(), stop.clone());
            move || {
                let tell = |message| state.lock().unwrap().queue(message, Instant::now());
                if let Err(problem) = listen(&game, wanted, &stop, tell) {
                    *state.lock().unwrap() = State::failed(problem);
                }
            }
        };
        std::thread::Builder::new().name("inputs".to_string()).spawn(run).map_err(|error| format!("cannot start a thread for the keys: {error}"))?;
        Ok(Self { state, stop })
    }

    /// The inputs that the next frame shows, as the bits of a [`Message`].
    pub fn held(&self) -> u128 {
        self.state.lock().unwrap().frame(Instant::now()).inputs
    }
}

impl nvr_core::inputs::Reader for Reader {
    fn state(&self) -> &Mutex<State> {
        &self.state
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // The thread sees it within `LOOK_EVERY`. Nobody waits for that.
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// What one event says about the inputs that the overlay draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Change {
    down: u128,
    up: u128,
    wheel: u128,
    motion: (i16, i16),
}

/// The places on the keyboard that share their number with another key, which
/// only a flag tells apart, and the kernel's codes for them.
const EXTENDED: [(u16, u16); 18] = [
    (0x1c, 96), // Enter of the number pad
    (0x1d, 97), // right Ctrl
    (0x35, 98), // slash of the number pad
    (0x37, 99), // Print
    (0x38, 100), // right Alt
    (0x47, 102), // Home
    (0x48, 103), // Up
    (0x49, 104), // Page Up
    (0x4b, 105), // Left
    (0x4d, 106), // Right
    (0x4f, 107), // End
    (0x50, 108), // Down
    (0x51, 109), // Page Down
    (0x52, 110), // Insert
    (0x53, 111), // Delete
    (0x5b, 125), // left Windows key
    (0x5c, 126), // right Windows key
    (0x5d, 127), // Menu
];
/// The places without that flag. The kernel's codes for them are the same.
const PLAIN: std::ops::Range<u16> = 1..89;
/// The virtual key of an event that belongs to no key, but is a part of what
/// keys such as Pause send.
const NO_KEY: u16 = 0xff;

/// A key by its place on the keyboard.
fn key(place: u16, flags: u16, virtual_key: u16) -> Option<Change> {
    let flags = u32::from(flags);
    if flags & RI_KEY_E1 != 0 || virtual_key == NO_KEY {
        return None;
    }
    let bit = bit(match flags & RI_KEY_E0 {
        0 => Some(place).filter(|place| PLAIN.contains(place)),
        _ => EXTENDED.iter().find(|(extended, _)| *extended == place).map(|(_, code)| *code),
    }?)?;
    Some(if flags & RI_KEY_BREAK == 0 { Change { down: bit, ..Change::default() } } else { Change { up: bit, ..Change::default() } })
}

impl Change {
    /// The change without what is not in `wanted`, if anything is left. The
    /// wheel and the movement of the mouse are not keys.
    fn only(self, wanted: u128) -> Option<Self> {
        let change = Self { down: self.down & wanted, up: self.up & wanted, ..self };
        (change != Self::default()).then_some(change)
    }
}

/// The buttons of a mouse: the kernel's code, and the flags of an event for its
/// press and its release.
const BUTTONS: [(u16, u32, u32); 5] = [
    (0x110, RI_MOUSE_LEFT_BUTTON_DOWN, RI_MOUSE_LEFT_BUTTON_UP),
    (0x111, RI_MOUSE_RIGHT_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_UP),
    (0x112, RI_MOUSE_MIDDLE_BUTTON_DOWN, RI_MOUSE_MIDDLE_BUTTON_UP),
    (0x113, RI_MOUSE_BUTTON_4_DOWN, RI_MOUSE_BUTTON_4_UP),
    (0x114, RI_MOUSE_BUTTON_5_DOWN, RI_MOUSE_BUTTON_5_UP),
];

/// `buttons` and `turn` are the button flags and data of the event. `moved` is
/// empty for a device that reports places instead of movement.
fn mouse(buttons: u16, turn: u16, moved: Option<(i32, i32)>) -> Option<Change> {
    let buttons = u32::from(buttons);
    let mut change = Change::default();
    for (code, down, up) in BUTTONS {
        let bit = bit(code).unwrap_or_default();
        change.down |= if buttons & down != 0 { bit } else { 0 };
        change.up |= if buttons & up != 0 { bit } else { 0 };
    }
    if buttons & RI_MOUSE_WHEEL != 0 {
        change.wheel = if turn as i16 > 0 { WHEEL_UP } else { WHEEL_DOWN };
    }
    let short = |steps: i32| steps.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
    change.motion = moved.map_or((0, 0), |(x, y)| (short(x), short(y)));
    (change != Change::default()).then_some(change)
}

/// What is held, as far as the game knows.
#[derive(Default)]
struct Keys {
    front: bool,
    held: u128,
}

impl Keys {
    /// Takes note of whether the game is in front. `now` tells what is held
    /// when it comes back, since its keys went elsewhere meanwhile.
    fn look(&mut self, front: bool, now: impl FnOnce() -> u128) -> Option<Message> {
        if front == self.front {
            return None;
        }
        self.front = front;
        let held = if front { now() } else { 0 };
        (std::mem::replace(&mut self.held, held) != held).then_some(Message { state: held, motion: (0, 0) })
    }

    /// Lets go of what `now` says is up: its release may never have come. Adds
    /// nothing, since only events tell that a key went down in the game.
    fn check(&mut self, now: impl FnOnce() -> u128) -> Option<Message> {
        if self.held == 0 {
            return None;
        }
        let held = self.held & now();
        (std::mem::replace(&mut self.held, held) != held).then_some(Message { state: held, motion: (0, 0) })
    }

    fn take(&mut self, change: Change) -> Option<Message> {
        if !self.front {
            return None;
        }
        let held = (self.held | change.down) & !change.up;
        // A key that is held repeats.
        let news = std::mem::replace(&mut self.held, held) != held || change.wheel != 0 || change.motion != (0, 0);
        news.then_some(Message { state: held | change.wheel, motion: change.motion })
    }
}

/// A window that nobody sees, for the messages.
struct Window(HWND);

impl Window {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: the class is one of Windows, and the texts end with a zero.
        unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) }.map(Self)
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: made by this thread. Its timer goes with it.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// The keyboards, and the mice if `mice` says so, reported to a window until
/// dropped.
struct Registration {
    mice: bool,
}

impl Registration {
    fn new(window: &Window, mice: bool) -> windows::core::Result<Self> {
        register(RIDEV_INPUTSINK, window.0, mice).map(|()| Self { mice })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let _ = register(RIDEV_REMOVE, HWND::default(), self.mice);
    }
}

fn register(flags: RAWINPUTDEVICE_FLAGS, window: HWND, mice: bool) -> windows::core::Result<()> {
    // The numbers of the USB standard for a keyboard and a mouse.
    let devices = [6, 2].map(|usage| RAWINPUTDEVICE { usUsagePage: 1, usUsage: usage, dwFlags: flags, hwndTarget: window });
    let devices = if mice { &devices[..] } else { &devices[..1] };
    // SAFETY: the size is that of the structs.
    unsafe { RegisterRawInputDevices(devices, size_of::<RAWINPUTDEVICE>() as u32) }
}

/// Whether a mouse is read for the inputs in `wanted`. It reports every step it
/// moves, a thousand times a second and more, and each report wakes the thread.
/// A layout that shows the wheel or the movement asks for a button too.
fn with_mouse(wanted: u128) -> bool {
    BUTTONS.iter().filter_map(|(code, ..)| bit(*code)).any(|button| wanted & button != 0)
}

/// Hands every change to `tell` until `stop` is set.
fn listen(game: &Mutex<Vec<u32>>, wanted: u128, stop: &AtomicBool, tell: impl Fn(Message)) -> Result<(), String> {
    let _alone = LISTENING.lock().unwrap_or_else(PoisonError::into_inner);
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    let fail = |error: windows::core::Error| format!("Windows does not let Renver read the keys: {error}");
    let window = Window::new().map_err(fail)?;
    let _registration = Registration::new(&window, with_mouse(wanted)).map_err(fail)?;
    // SAFETY: the window is of this thread, and the timer needs no function.
    if unsafe { SetTimer(Some(window.0), 1, LOOK_EVERY, None) } == 0 {
        return Err(fail(windows::core::Error::from_thread()));
    }
    let mut keys = Keys::default();
    let mut message = MSG::default();
    while !stop.load(Ordering::Relaxed) {
        // SAFETY: the message is a live variable that Windows fills.
        if unsafe { GetMessageW(&mut message, None, 0, 0) }.0 <= 0 {
            return Err("Windows stopped the reading of the keys".to_string());
        }
        let change = if message.message == WM_INPUT { read(message.lParam).and_then(|change| change.only(wanted)) } else { None };
        if change.is_some() || message.message == WM_TIMER {
            // What arrives here was not typed on the lock screen.
            let front = in_front(game) && (change.is_some() || hears());
            keys.look(front, || held_now(wanted)).into_iter().for_each(&tell);
            if change.is_none() {
                keys.check(|| held_now(wanted)).into_iter().for_each(&tell);
            }
            change.and_then(|change| keys.take(change)).into_iter().for_each(&tell);
        }
        // SAFETY: as it came from Windows, which frees the input with it.
        unsafe { DispatchMessageW(&message) };
    }
    Ok(())
}

/// What a `WM_INPUT` message says, if that is about an input of the overlay.
fn read(handle: LPARAM) -> Option<Change> {
    let mut raw = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    // SAFETY: the struct is as large as `size` says, and the handle is that of
    // a message that is not dispatched yet.
    let got = unsafe {
        GetRawInputData(HRAWINPUT(handle.0 as *mut _), RID_INPUT, Some((&raw mut raw).cast()), &mut size, size_of::<RAWINPUTHEADER>() as u32)
    };
    if got == 0 || got == u32::MAX {
        return None;
    }
    // SAFETY: the type in the header says which of the parts is filled in, and
    // all of them are plain numbers.
    unsafe {
        if raw.header.dwType == RIM_TYPEKEYBOARD.0 {
            key(raw.data.keyboard.MakeCode, raw.data.keyboard.Flags, raw.data.keyboard.VKey)
        } else if raw.header.dwType == RIM_TYPEMOUSE.0 {
            let event = raw.data.mouse;
            let moved = (event.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 == 0).then_some((event.lLastX, event.lLastY));
            mouse(event.Anonymous.Anonymous.usButtonFlags, event.Anonymous.Anonymous.usButtonData, moved)
        } else {
            None
        }
    }
}

/// Whether the window in front is one of the game.
fn in_front(game: &Mutex<Vec<u32>>) -> bool {
    // SAFETY: takes no arguments.
    let owner = processes::owner(unsafe { GetForegroundWindow() });
    owner != 0 && game.lock().unwrap().contains(&owner)
}

/// False while the keys go to the lock screen or to a question for
/// administrator rights. The game can stay the window in front meanwhile.
fn hears() -> bool {
    // SAFETY: the desktop is closed right away and not used.
    unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS).map(|desktop| drop(CloseDesktop(desktop))) }.is_ok()
}

/// The virtual keys of the number pad by their places, while Num Lock is on.
/// Without it they are Home, Up and so on, which Windows knows.
fn on_number_pad(place: u16) -> Option<VIRTUAL_KEY> {
    Some(match place {
        71..=73 => VIRTUAL_KEY(VK_NUMPAD7.0 + place - 71),
        75..=77 => VIRTUAL_KEY(VK_NUMPAD4.0 + place - 75),
        79..=81 => VIRTUAL_KEY(VK_NUMPAD1.0 + place - 79),
        82 => VK_NUMPAD0,
        83 => VK_DECIMAL,
        _ => return None,
    })
}

/// Those of the inputs in `wanted` that are down at the moment.
fn held_now(wanted: u128) -> u128 {
    // SAFETY: takes a window that may be gone, and then gives the layout of
    // this thread.
    let layout = unsafe { GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), None)) };
    let is_down = |key: u32| {
        // SAFETY: takes a number. The highest bit says that the key is down.
        key != 0 && unsafe { GetAsyncKeyState(key as i32) } < 0
    };
    let down = |code: u16| {
        let key = match code {
            0x110 => VK_LBUTTON.0.into(),
            0x111 => VK_RBUTTON.0.into(),
            0x112 => VK_MBUTTON.0.into(),
            0x113 => VK_XBUTTON1.0.into(),
            0x114 => VK_XBUTTON2.0.into(),
            code => {
                let place = EXTENDED.iter().find(|(_, extended)| *extended == code).map_or(code, |(place, _)| 0xe000 | place);
                // SAFETY: takes numbers and a layout from Windows.
                unsafe { MapVirtualKeyExW(place.into(), MAPVK_VSC_TO_VK_EX, Some(layout)) }
            }
        };
        is_down(key) || on_number_pad(code).is_some_and(|key| is_down(key.0.into()))
    };
    INPUTS.into_iter().filter(|code| bit(*code).is_some_and(|bit| wanted & bit != 0) && down(*code)).filter_map(bit).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(codes: &[u16]) -> u128 {
        codes.iter().map(|code| bit(*code).unwrap()).sum()
    }

    fn down(code: u16) -> Change {
        Change { down: bits(&[code]), ..Change::default() }
    }

    #[test]
    fn keys_have_the_bits_of_the_linux_helper() {
        for code in INPUTS.into_iter().filter(|code| *code < 0x100) {
            let extended = EXTENDED.iter().find(|(_, extended)| *extended == code);
            let (place, flag) = extended.map_or((code, 0), |(place, _)| (*place, RI_KEY_E0 as u16));
            assert_eq!(key(place, flag, 1), Some(down(code)));
            assert_eq!(key(place, flag | RI_KEY_BREAK as u16, 1), Some(Change { up: bits(&[code]), ..Change::default() }));
        }
    }

    #[test]
    fn other_keys_are_dropped() {
        let wanted = bits(&[17, 0x110]);
        assert_eq!(down(17).only(wanted), Some(down(17)));
        // Escape, P, Enter and the right Shift.
        for code in [1, 25, 28, 54] {
            assert_eq!(down(code).only(wanted), None);
        }
        // What a full buffer sends, a place that needs its flag, both halves
        // of Pause, and the Shift that some keyboards send with an arrow.
        let (e0, e1) = (RI_KEY_E0 as u16, RI_KEY_E1 as u16);
        assert_eq!([key(0xff, 0, 1), key(96, 0, 1), key(29, e1, 0x13), key(69, 0, NO_KEY), key(42, e0, NO_KEY)], [None; 5]);
    }

    #[test]
    fn the_mouse_reports_buttons_wheel_and_movement() {
        let buttons = [
            (0x110, RI_MOUSE_LEFT_BUTTON_DOWN),
            (0x111, RI_MOUSE_RIGHT_BUTTON_DOWN),
            (0x112, RI_MOUSE_MIDDLE_BUTTON_DOWN),
            (0x113, RI_MOUSE_BUTTON_4_DOWN),
            (0x114, RI_MOUSE_BUTTON_5_DOWN),
        ];
        for (code, flag) in buttons {
            assert_eq!(mouse(flag as u16, 0, None), Some(down(code)));
            // The flag for the release is the next one.
            assert_eq!(mouse((flag << 1) as u16, 0, None), Some(Change { up: bits(&[code]), ..Change::default() }));
        }
        assert_eq!(mouse(RI_MOUSE_WHEEL as u16, 120, None).unwrap().wheel, WHEEL_UP);
        assert_eq!(mouse(RI_MOUSE_WHEEL as u16, -120i16 as u16, None).unwrap().wheel, WHEEL_DOWN);
        assert_eq!(mouse(0, 0, Some((-3, 100_000))).unwrap().motion, (-3, i16::MAX));
        assert_eq!((mouse(0, 0, Some((0, 0))), mouse(0, 0, None)), (None, None));
    }

    #[test]
    fn a_mouse_is_read_only_for_a_layout_that_shows_one() {
        use nvr_core::inputs::layout::Layout;
        assert!(with_mouse(Layout::built_in().inputs()));
        let layout = |text: &str| Layout::parse(text).unwrap().inputs();
        assert!(!with_mouse(layout("[[key]]\nkey = \"W\"\nx = 0\ny = 0")));
        // The wheel and the movement come from a mouse, and so does a button.
        assert!(with_mouse(layout("[[key]]\nkey = \"WheelUp\"\nx = 0\ny = 0")));
        assert!(with_mouse(layout("[mouse]\nx = 0\ny = 0\nscale = 1")));
        assert!(with_mouse(bits(&[17, 0x114])));
    }

    #[test]
    fn keys_count_only_while_the_game_is_in_front() {
        let mut keys = Keys::default();
        assert_eq!(keys.look(false, || panic!("nobody asks while another program has the keys")), None);
        assert_eq!(keys.take(down(17)), None);
        assert_eq!(keys.look(true, || 0), None);
        assert_eq!(keys.take(down(17)), Some(Message { state: bits(&[17]), motion: (0, 0) }));
        // The key repeats.
        assert_eq!(keys.take(down(17)), None);
        assert_eq!(keys.take(down(30)).unwrap().state, bits(&[17, 30]));
        // Everything is let go of, and what goes up meanwhile stays up.
        assert_eq!(keys.look(false, || panic!()), Some(Message::default()));
        assert_eq!(keys.take(Change { motion: (5, 5), ..Change::default() }), None);
        assert_eq!(keys.look(true, || bits(&[30])).unwrap().state, bits(&[30]));
        assert_eq!(keys.take(Change { up: bits(&[30]), ..Change::default() }), Some(Message::default()));
    }

    #[test]
    fn a_lost_release_does_not_leave_a_key_held() {
        let mut keys = Keys::default();
        assert_eq!(keys.check(|| panic!("nobody asks while nothing is held")), None);
        keys.look(true, || bits(&[17, 30]));
        assert_eq!(keys.check(|| bits(&[17, 30])), None);
        // Up without an event, while another key went down: only the first counts.
        assert_eq!(keys.check(|| bits(&[30, 31])), Some(Message { state: bits(&[30]), motion: (0, 0) }));
        assert_eq!(keys.check(|| 0), Some(Message::default()));
    }
}
