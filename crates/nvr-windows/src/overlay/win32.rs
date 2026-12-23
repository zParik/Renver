//! The window under the panel: topmost, see-through and as large as the monitor
//! of the game. Nothing is put into the game itself.

use std::cell::RefCell;
use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
    GetMonitorInfoW, HBITMAP, HDC, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI, SetThreadDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT,
    TrackMouseEvent, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::surface::{App, Damage, Flow, Frame, Input, Key, KeyPress};
use crate::keys::{Combo, Mods};

/// There is news for the panel.
pub const WAKE: u32 = WM_APP;
/// The class of the window.
pub const CLASS: PCWSTR = w!("RenverPanel");

/// How often to look whether the panel still belongs on the screen. Draws
/// nothing.
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// WM_MOUSELEAVE, which the bindings keep among the common controls.
const MOUSE_LEAVE: u32 = 0x02a3;
const F4: u32 = 0x73;
const PRINT: u32 = 0x2c;

/// What the window heard, with places in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Heard {
    Move(i32, i32),
    Leave,
    Press(i32, i32),
    Release(i32, i32),
    /// Turned by so much, at a place of the desktop and not of the window.
    Wheel(i32, i32, i32),
    Key(u32, Mods),
    /// The monitor has another size or scale.
    Refit,
    Close,
}

thread_local! {
    /// What waits for the loop. The procedure can run inside other calls, so
    /// it only leaves notes.
    static HEARD: RefCell<Vec<Heard>> = const { RefCell::new(Vec::new()) };
}

fn heard(message: u32, wparam: usize, lparam: isize, mods: Mods) -> Option<Heard> {
    let (x, y) = (i32::from(lparam as u16 as i16), i32::from((lparam >> 16) as u16 as i16));
    Some(match message {
        WM_MOUSEMOVE => Heard::Move(x, y),
        MOUSE_LEAVE => Heard::Leave,
        WM_LBUTTONDOWN => Heard::Press(x, y),
        WM_LBUTTONUP => Heard::Release(x, y),
        WM_MOUSEWHEEL => Heard::Wheel(i32::from((wparam >> 16) as u16 as i16), x, y),
        WM_KEYDOWN | WM_SYSKEYDOWN if wparam as u32 != PRINT => Heard::Key(wparam as u32, mods),
        // Windows says only when this one comes up.
        WM_KEYUP | WM_SYSKEYUP if wparam as u32 == PRINT => Heard::Key(PRINT, mods),
        WM_DPICHANGED | WM_DISPLAYCHANGE => Heard::Refit,
        WM_CLOSE => Heard::Close,
        _ => return None,
    })
}

/// The key press that the panel understands. `None` for a modifier alone.
pub fn key_press(code: u32, mods: Mods) -> Option<KeyPress> {
    let key = match code {
        // Shift, Ctrl and Alt, Caps Lock, the Windows keys, Num Lock, and the
        // first three told apart by side.
        0x10..=0x12 | 0x14 | 0x5b | 0x5c | 0x90 | 0xa0..=0xa5 => return None,
        0x08 => Key::Backspace,
        0x09 if mods.shift => Key::BackTab,
        0x09 => Key::Tab,
        0x0d => Key::Enter,
        0x1b => Key::Escape,
        0x20 => Key::Space,
        0x23 => Key::End,
        0x24 => Key::Home,
        0x25 => Key::Left,
        0x26 => Key::Up,
        0x27 => Key::Right,
        0x28 => Key::Down,
        0x2e => Key::Delete,
        _ => Key::Other,
    };
    Some(KeyPress { key, mods, name: Combo::name_of(code).unwrap_or_default().to_string() })
}

/// The window below the panel. One that never was counts as open.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Below {
    Open,
    Minimised,
    Gone,
}

/// Whether the panel has to go by itself. `had_focus` tells whether it ever got
/// the keyboard, and `other_in_front` whether another window has it now.
fn left_behind(below: Below, had_focus: bool, other_in_front: bool) -> bool {
    match below {
        Below::Gone => true,
        // With the keyboard the panel stays: a game in exclusive fullscreen
        // minimises itself when the panel opens.
        Below::Minimised if !had_focus => true,
        _ => had_focus && other_in_front,
    }
}

/// Whole notches out of `turned`, which keeps the rest for the next time.
fn notches(turned: &mut i32) -> i32 {
    let whole = *turned / WHEEL_DELTA as i32;
    *turned %= WHEEL_DELTA as i32;
    whole
}

/// The part of `damage` that lies in a picture of this size.
fn clipped(damage: Damage, width: i32, height: i32) -> RECT {
    RECT {
        left: damage.x.clamp(0, width),
        top: damage.y.clamp(0, height),
        right: (damage.x + damage.width).clamp(0, width),
        bottom: (damage.y + damage.height).clamp(0, height),
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        // Everything but closing is for the loop alone. Windows would open a
        // menu for Alt or F10.
        WM_CLOSE | WM_MOUSEMOVE | MOUSE_LEAVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEWHEEL | WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP | WM_DPICHANGED | WM_DISPLAYCHANGE => {
            if let Some(note) = heard(message, wparam.0, lparam.0, mods()) {
                HEARD.with_borrow_mut(|heard| heard.push(note));
            }
            LRESULT(0)
        }
        // SAFETY: passes on what Windows gave.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// The modifiers that were held when the present message came.
fn mods() -> Mods {
    // SAFETY: takes a key code.
    let held = |key: u16| unsafe { GetKeyState(i32::from(key)) } < 0;
    Mods { ctrl: held(VK_CONTROL.0), alt: held(VK_MENU.0), shift: held(VK_SHIFT.0), logo: held(VK_LWIN.0) || held(VK_RWIN.0) }
}

/// A picture in memory that Windows can lay over the screen.
struct Picture {
    dc: HDC,
    bitmap: HBITMAP,
    /// What was selected before the bitmap.
    before: HGDIOBJ,
    pixels: *mut u32,
    width: i32,
    height: i32,
}

impl Picture {
    fn new(width: i32, height: i32) -> Result<Self, String> {
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative means that the top row comes first.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let mut pixels: *mut c_void = std::ptr::null_mut();
        // SAFETY: the header says how large it is, and `pixels` is a live
        // variable. What was made is freed when dropped, or right here.
        unsafe {
            let dc = CreateCompatibleDC(None);
            match CreateDIBSection(Some(dc), &BITMAPINFO { bmiHeader: header, ..Default::default() }, DIB_RGB_COLORS, &mut pixels, None, 0) {
                Ok(bitmap) => Ok(Self { dc, bitmap, before: SelectObject(dc, bitmap.into()), pixels: pixels.cast(), width, height }),
                Err(error) => {
                    let _ = DeleteDC(dc);
                    Err(format!("no picture of {width}x{height}: {error}"))
                }
            }
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: the bitmap has 32 bits for each pixel, so its rows have no
        // gaps, and it lives as long as `self`.
        unsafe { std::slice::from_raw_parts_mut(self.pixels, self.width as usize * self.height as usize) }
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: made by `new` and freed once. A bitmap that is selected
        // cannot be freed.
        unsafe {
            SelectObject(self.dc, self.before);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// The window. It belongs to the thread that opened it.
pub struct Window {
    window: HWND,
    /// What was in front before.
    over: HWND,
    /// The monitor, in pixels of the desktop.
    area: RECT,
    /// Pixels per logical pixel.
    scale: f32,
    picture: Option<Picture>,
    /// Whether Windows has ever given it the keyboard.
    had_focus: bool,
    pointer_inside: bool,
    /// How far the wheel has turned since the last whole notch.
    turned: i32,
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: the window is of this thread.
        let _ = unsafe { DestroyWindow(self.window) };
    }
}

impl Window {
    /// A window that is not shown yet, for the monitor of `over`.
    pub fn open(over: isize) -> Result<Self, String> {
        HEARD.take();
        // SAFETY: the texts end with a zero, and the procedure lives as long as
        // Renver.
        let window = unsafe {
            // Real pixels, also in a program without Renver's manifest.
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            (|| {
                let module = GetModuleHandleW(None)?;
                let class = WNDCLASSW {
                    lpfnWndProc: Some(procedure),
                    hInstance: module.into(),
                    hCursor: LoadCursorW(None, IDC_ARROW)?,
                    lpszClassName: CLASS,
                    ..Default::default()
                };
                RegisterClassW(&class);
                CreateWindowExW(WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TOOLWINDOW, CLASS, w!("Renver"), WS_POPUP, 0, 0, 0, 0, None, None, Some(module.into()), None)
            })()
        };
        let window = window.map_err(|error| format!("cannot make a window: {error}"))?;
        let over = HWND(over as *mut c_void);
        Ok(Self { window, over, area: RECT::default(), scale: 1.0, picture: None, had_focus: false, pointer_inside: false, turned: 0 })
    }

    pub fn id(&self) -> isize {
        self.window.0 as isize
    }

    /// Puts `app` on the screen.
    pub fn show(&mut self, app: &mut dyn App) -> Result<(), String> {
        self.fit(app)?;
        self.paint(app)?;
        // SAFETY: the window is of this thread. When Windows refuses the
        // keyboard, the panel still has the mouse.
        unsafe {
            let _ = ShowWindow(self.window, SW_SHOWNA);
            if !SetForegroundWindow(self.window).as_bool() {
                crate::log!("Windows did not give the panel the keyboard");
            }
        }
        Ok(())
    }

    /// Serves `app` until it closes.
    pub fn run(&mut self, app: &mut dyn App) -> Result<(), String> {
        // For news from before there was a window to wake.
        let mut flow = app.wake();
        loop {
            let mut message = MSG::default();
            // SAFETY: the message is a live variable.
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                if message.message == WAKE {
                    flow = flow.max(app.wake());
                }
                // SAFETY: Windows filled the message.
                unsafe { DispatchMessageW(&message) };
            }
            for note in HEARD.take() {
                flow = flow.max(self.handle(note, app)?);
            }
            if app.deadline().is_some_and(|at| at <= Instant::now()) {
                flow = flow.max(app.wake());
            }
            if flow == Flow::Close || self.is_left_behind() {
                return Ok(());
            }
            if std::mem::replace(&mut flow, Flow::Idle) == Flow::Redraw {
                self.paint(app)?;
            }
            let rest = app.deadline().map_or(LOOK_EVERY, |at| at.saturating_duration_since(Instant::now()).min(LOOK_EVERY));
            // SAFETY: waits for messages only. Those that came in between end
            // it at once. One more millisecond, or it wakes just too early.
            unsafe { MsgWaitForMultipleObjectsEx(None, rest.as_millis() as u32 + 1, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        }
    }

    fn handle(&mut self, note: Heard, app: &mut dyn App) -> Result<Flow, String> {
        let scale = self.scale;
        let at = |x: i32, y: i32| (x as f32 / scale, y as f32 / scale);
        let input = match note {
            Heard::Move(x, y) => {
                if !std::mem::replace(&mut self.pointer_inside, true) {
                    let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.window, dwHoverTime: 0 };
                    // SAFETY: the struct says how large it is.
                    let _ = unsafe { TrackMouseEvent(&mut track) };
                }
                let (x, y) = at(x, y);
                Input::PointerMove { x, y }
            }
            Heard::Leave => {
                self.pointer_inside = false;
                Input::PointerLeave
            }
            Heard::Press(x, y) => {
                // The slider is held also past the edge of the monitor.
                // SAFETY: the window is of this thread.
                unsafe { SetCapture(self.window) };
                let (x, y) = at(x, y);
                Input::Press { x, y }
            }
            Heard::Release(x, y) => {
                // SAFETY: takes nothing.
                let _ = unsafe { ReleaseCapture() };
                let (x, y) = at(x, y);
                Input::Release { x, y }
            }
            Heard::Wheel(by, x, y) => {
                self.turned += by;
                let steps = notches(&mut self.turned);
                if steps == 0 {
                    return Ok(Flow::Idle);
                }
                let (x, y) = at(x - self.area.left, y - self.area.top);
                Input::Scroll { x, y, steps }
            }
            // As in every other window, unless it is to be a hotkey.
            Heard::Key(F4, mods) if mods.alt && !app.wants_all_keys() => return Ok(Flow::Close),
            Heard::Key(code, mods) => match key_press(code, mods) {
                Some(press) => Input::Key(press),
                None => return Ok(Flow::Idle),
            },
            Heard::Refit => {
                self.fit(app)?;
                return Ok(Flow::Redraw);
            }
            Heard::Close => return Ok(Flow::Close),
        };
        Ok(app.input(input))
    }

    /// Whether the player has turned to something else, so that nobody would
    /// close the panel any more.
    fn is_left_behind(&mut self) -> bool {
        // SAFETY: takes nothing, and handles of closed windows are answered
        // with no.
        unsafe {
            let front = GetForegroundWindow();
            self.had_focus |= front == self.window;
            let below = if self.over.is_invalid() {
                Below::Open
            } else if !IsWindow(Some(self.over)).as_bool() {
                Below::Gone
            } else if IsIconic(self.over).as_bool() {
                Below::Minimised
            } else {
                Below::Open
            };
            // For a moment nothing is in front while that changes.
            left_behind(below, self.had_focus, !front.is_invalid() && front != self.window)
        }
    }

    /// Takes the size and scale of the monitor.
    fn fit(&mut self, app: &mut dyn App) -> Result<(), String> {
        let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let (mut dpi, mut same) = (0, 0);
        // SAFETY: the struct says how large it is, and the numbers are live
        // variables. A window that has closed gives the main monitor.
        unsafe {
            let otherwise = if IsWindow(Some(self.over)).as_bool() { MONITOR_DEFAULTTONEAREST } else { MONITOR_DEFAULTTOPRIMARY };
            let handle = MonitorFromWindow(self.over, otherwise);
            if !GetMonitorInfoW(handle, &mut monitor).as_bool() {
                return Err("Windows does not say how large the monitor is".to_string());
            }
            if GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut same).is_err() {
                dpi = USER_DEFAULT_SCREEN_DPI;
            }
        }
        self.area = monitor.rcMonitor;
        self.scale = dpi as f32 / USER_DEFAULT_SCREEN_DPI as f32;
        let (width, height) = (self.area.right - self.area.left, self.area.bottom - self.area.top);
        if self.picture.as_ref().is_none_or(|picture| (picture.width, picture.height) != (width, height)) {
            self.picture = Some(Picture::new(width, height)?);
        }
        app.resize(width as f32 / self.scale, height as f32 / self.scale);
        Ok(())
    }

    fn paint(&mut self, app: &mut dyn App) -> Result<(), String> {
        let (scale, area) = (self.scale, self.area);
        let picture = self.picture.as_mut().expect("`fit` came first");
        let (width, height) = (picture.width, picture.height);
        let damage = app.draw(&mut Frame { pixels: picture.pixels(), width: width as usize, height: height as usize, scale });
        let changed = damage.map(|damage| clipped(damage, width, height));
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        let (place, size, start) = (POINT { x: area.left, y: area.top }, SIZE { cx: width, cy: height }, POINT::default());
        let info = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            hdcDst: HDC::default(),
            pptDst: &place,
            psize: &size,
            hdcSrc: picture.dc,
            pptSrc: &start,
            crKey: COLORREF(0),
            pblend: &blend,
            dwFlags: ULW_ALPHA,
            prcDirty: changed.as_ref().map_or(std::ptr::null(), std::ptr::from_ref),
        };
        // SAFETY: the struct says how large it is, and what it points to lives
        // until the end of this function.
        unsafe { UpdateLayeredWindowIndirect(self.window, &info) }.ok().map_err(|error| format!("cannot draw: {error}"))
    }

    /// Gives the keyboard back to what was in front, unless the player has
    /// turned to something else.
    pub fn give_back(&self) {
        // SAFETY: takes nothing, and Windows answers the handle of a closed
        // window with an error.
        unsafe {
            if GetForegroundWindow() != self.window || !IsWindow(Some(self.over)).as_bool() {
                return;
            }
            // A game in real fullscreen puts itself away when it loses the
            // keyboard.
            if IsIconic(self.over).as_bool() {
                let _ = ShowWindowAsync(self.over, SW_RESTORE);
            }
            let _ = SetForegroundWindow(self.over);
        }
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::*;

    use super::{Below, Heard, MOUSE_LEAVE, clipped, heard, key_press, left_behind, notches};
    use crate::keys::{Combo, Mods};
    use crate::overlay::surface::{Damage, Key};

    const NONE: Mods = Mods { ctrl: false, alt: false, shift: false, logo: false };
    const CTRL: Mods = Mods { ctrl: true, ..NONE };
    const ALT: Mods = Mods { alt: true, ..NONE };
    const SHIFT: Mods = Mods { shift: true, ..NONE };

    #[test]
    fn windows_keys_become_the_keys_of_the_panel() {
        let known = [
            (0x1b, NONE, Key::Escape, "Escape"),
            (0x09, NONE, Key::Tab, "Tab"),
            (0x09, SHIFT, Key::BackTab, "Tab"),
            (0x0d, NONE, Key::Enter, "Return"),
            (0x20, NONE, Key::Space, "space"),
            (0x25, NONE, Key::Left, "Left"),
            (0x26, NONE, Key::Up, "Up"),
            (0x27, NONE, Key::Right, "Right"),
            (0x28, NONE, Key::Down, "Down"),
            (0x24, NONE, Key::Home, "Home"),
            (0x23, NONE, Key::End, "End"),
            (0x08, NONE, Key::Backspace, "BackSpace"),
            (0x2e, NONE, Key::Delete, "Delete"),
            (0x79, CTRL, Key::Other, "F10"),
            (0x5a, ALT, Key::Other, "z"),
            (0xbb, CTRL, Key::Other, "equal"),
        ];
        for (code, mods, key, name) in known {
            let press = key_press(code, mods).unwrap();
            assert_eq!((press.key, press.mods, press.name.as_str()), (key, mods, name), "{code:#x}");
            assert!(Combo::new(mods, &press.name).is_ok(), "{name}");
        }
    }

    #[test]
    fn a_modifier_alone_is_no_key_press_and_an_unknown_key_has_no_name() {
        for code in [0x10, 0x11, 0x12, 0x14, 0x5b, 0x5c, 0x90, 0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5] {
            assert_eq!(key_press(code, NONE), None, "{code:#x}");
        }
        // The panel says that it cannot be a hotkey.
        assert_eq!(key_press(0x5d, NONE).unwrap().name, "");
    }

    #[test]
    fn messages_become_notes_for_the_loop() {
        // Left of and above the main monitor the places are negative.
        let at = |x: i16, y: i16| ((y as u16 as u32) << 16 | x as u16 as u32) as isize;
        assert_eq!(heard(WM_MOUSEMOVE, 0, at(30, 400), NONE), Some(Heard::Move(30, 400)));
        assert_eq!(heard(WM_LBUTTONDOWN, 1, at(-5, 7), NONE), Some(Heard::Press(-5, 7)));
        assert_eq!(heard(WM_LBUTTONUP, 0, at(5, 7), NONE), Some(Heard::Release(5, 7)));
        assert_eq!(heard(MOUSE_LEAVE, 0, 0, NONE), Some(Heard::Leave));
        assert_eq!(heard(WM_MOUSEWHEEL, 120 << 16, at(-1900, 20), NONE), Some(Heard::Wheel(120, -1900, 20)));
        assert_eq!(heard(WM_MOUSEWHEEL, (-240i16 as u16 as usize) << 16, at(1, 2), NONE), Some(Heard::Wheel(-240, 1, 2)));
        assert_eq!(heard(WM_KEYDOWN, 0x79, 0, CTRL), Some(Heard::Key(0x79, CTRL)));
        // With Alt, and F10 alone, Windows sends another message.
        assert_eq!(heard(WM_SYSKEYDOWN, 0x5a, 0, ALT), Some(Heard::Key(0x5a, ALT)));
        // Print only ever comes up.
        assert_eq!(heard(WM_KEYUP, 0x2c, 0, NONE), Some(Heard::Key(0x2c, NONE)));
        assert_eq!(heard(WM_SYSKEYUP, 0x2c, 0, ALT), Some(Heard::Key(0x2c, ALT)));
        assert_eq!(heard(WM_KEYDOWN, 0x2c, 0, NONE), None);
        assert_eq!(heard(WM_KEYUP, 0x79, 0, CTRL), None);
        assert_eq!(heard(WM_DISPLAYCHANGE, 0, 0, NONE), Some(Heard::Refit));
        assert_eq!(heard(WM_DPICHANGED, 0, 0, NONE), Some(Heard::Refit));
        assert_eq!(heard(WM_CLOSE, 0, 0, NONE), Some(Heard::Close));
        assert_eq!(heard(WM_PAINT, 0, 0, NONE), None);
    }

    #[test]
    fn the_panel_goes_with_the_game_or_when_the_player_turns_away() {
        // With the keyboard only a vanished game or another window ends it.
        assert!(!left_behind(Below::Open, true, false));
        assert!(!left_behind(Below::Minimised, true, false));
        assert!(left_behind(Below::Gone, true, false));
        assert!(left_behind(Below::Open, true, true));
        // Without it the game itself is always in front.
        assert!(!left_behind(Below::Open, false, true));
        assert!(left_behind(Below::Minimised, false, true));
        assert!(left_behind(Below::Gone, false, true));
    }

    #[test]
    fn a_fine_wheel_adds_up_to_notches() {
        let mut turned = 80;
        assert_eq!((notches(&mut turned), turned), (0, 80));
        turned += 80;
        assert_eq!((notches(&mut turned), turned), (1, 40));
        turned = -250;
        assert_eq!((notches(&mut turned), turned), (-2, -10));
    }

    #[test]
    fn only_what_is_in_the_picture_is_sent_to_the_screen() {
        let damage = Damage { x: -4, y: 10, width: 200, height: 500 };
        assert_eq!(clipped(damage, 100, 300), RECT { left: 0, top: 10, right: 100, bottom: 300 });
    }
}
