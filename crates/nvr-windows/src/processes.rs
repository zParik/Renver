//! What runs on this computer: so far, its open windows.

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

use crate::window::Window;

/// The windows a player can see. Sizes are real pixels only on a thread that is
/// aware of the DPI of each monitor.
pub fn windows() -> Vec<Window> {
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

/// `None` for a window that shows nothing. Any window can close at any time,
/// and is then left out as well.
fn describe(window: HWND, focused: bool) -> Option<Window> {
    let (mut pid, mut cloaked) = (0u32, 0u32);
    let mut area = RECT::default();
    let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: the calls answer a handle of a closed window with an error, and
    // each writes only into the variable of the size it is given.
    unsafe {
        let tool = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
        if tool || !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() {
            return None;
        }
        // Windows on other virtual desktops and suspended apps are cloaked:
        // visible by every other measure. Without an answer it is not.
        let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32);
        GetWindowRect(window, &mut area).ok()?;
        GetWindowThreadProcessId(window, Some(&mut pid));
        if !GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut monitor).as_bool() {
            return None;
        }
    }
    let (width, height) = (area.right - area.left, area.bottom - area.top);
    (cloaked == 0 && width > 0 && height > 0).then(|| Window {
        id: window.0 as isize,
        pid,
        width: width as u32,
        height: height as u32,
        fullscreen: covers(&area, &monitor.rcMonitor),
        focused,
    })
}

/// Whether `area` covers all of `monitor`.
fn covers(area: &RECT, monitor: &RECT) -> bool {
    area.left <= monitor.left && area.top <= monitor.top && area.right >= monitor.right && area.bottom >= monitor.bottom
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::RECT;

    use super::covers;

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
