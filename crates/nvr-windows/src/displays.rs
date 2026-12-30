//! The displays of this computer: how Windows and their makers call them, and
//! which one is recorded.

use nvr_core::overlay::panel::{BUILT_IN_SCREEN, Display, tell_apart};
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITORINFOEXW, MonitorFromWindow,
};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::core::{BOOL, PCWSTR};

/// A display that shows something.
#[derive(Debug, Clone)]
pub struct Found {
    pub display: Display,
    /// Its handle, valid until the displays change.
    pub monitor: isize,
    /// In real pixels, if the thread sees those.
    pub size: (u32, u32),
    /// 0 or 1 when Windows does not know it.
    pub refresh: u32,
    primary: bool,
}

/// What Windows knows about the device behind a display.
struct Device {
    /// `\\.\DISPLAY1`. Which display has which number can change.
    source: String,
    /// Stays the same as long as the display is plugged in at the same place.
    path: String,
    label: Option<String>,
}

/// The displays in use, first the one that is recorded while the config names
/// none: the largest, and of several such the primary one.
pub fn list() -> Vec<Found> {
    let devices = devices();
    let mut found: Vec<(Found, String)> = monitors().into_iter().filter_map(|monitor| read(monitor, &devices)).collect();
    found.sort_by_key(|(found, _)| (std::cmp::Reverse(u64::from(found.size.0) * u64::from(found.size.1)), !found.primary));
    let (mut found, places): (Vec<Found>, Vec<String>) = found.into_iter().unzip();
    let mut displays: Vec<Display> = found.iter().map(|found| found.display.clone()).collect();
    tell_apart(&mut displays, &places);
    for (found, display) in found.iter_mut().zip(displays) {
        found.display = display;
    }
    found
}

/// The display with this name, or the one that is recorded without a name.
/// Never another one in place of a missing one: nobody asked to record that.
pub fn pick(name: Option<&str>) -> Result<Found, String> {
    let mut found = list().into_iter();
    match name {
        Some(name) => found.find(|found| found.display.name == name).ok_or_else(|| "the display that was chosen is off or not connected".to_string()),
        None => found.next().ok_or_else(|| "there is no display".to_string()),
    }
}

/// Size in pixels and refresh rate of the display that shows `window`.
pub fn of_window(window: isize) -> Result<((u32, u32), u32), String> {
    // SAFETY: a window that is gone is answered with some monitor.
    let monitor = unsafe { MonitorFromWindow(HWND(window as *mut _), MONITOR_DEFAULTTONEAREST) };
    read(monitor, &[]).map(|(found, _)| (found.size, found.refresh)).ok_or_else(|| "cannot read the size of the monitor".to_string())
}

fn monitors() -> Vec<HMONITOR> {
    unsafe extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the one below, which outlives the call.
        unsafe { (*(list.0 as *mut Vec<HMONITOR>)).push(monitor) };
        true.into()
    }
    let mut list: Vec<HMONITOR> = Vec::new();
    // SAFETY: `add` is only called before this returns.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut list as isize)) };
    list
}

/// Also returns the short name that Windows has for the display at the moment.
fn read(monitor: HMONITOR, devices: &[Device]) -> Option<(Found, String)> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: both structures say their size, and the name of the monitor ends
    // in a zero.
    unsafe {
        if !GetMonitorInfoW(monitor, (&raw mut info).cast()).as_bool() {
            return None;
        }
        // When it fails, the rate stays 0, which is an unknown one.
        let _ = EnumDisplaySettingsW(PCWSTR(info.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode);
    }
    let area = info.monitorInfo.rcMonitor;
    let source = text(&info.szDevice);
    let place = source.trim_start_matches(r"\\.\").to_string();
    let device = devices.iter().find(|device| device.source == source);
    let name = device.and_then(|device| lasting(&device.path)).unwrap_or_else(|| place.clone());
    let label = device.and_then(|device| device.label.clone()).unwrap_or_else(|| place.clone());
    let found = Found {
        display: Display { name, label },
        monitor: monitor.0 as isize,
        size: ((area.right - area.left) as u32, (area.bottom - area.top) as u32),
        refresh: mode.dmDisplayFrequency,
        primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
    };
    Some((found, place))
}

/// The part of a path such as `\\?\DISPLAY#SAM7058#5&1a2b&0&UID4353#{e6f0...}`
/// that tells one display from another.
fn lasting(path: &str) -> Option<String> {
    let mut parts = path.split('#').skip(1);
    let (model, place) = (parts.next()?, parts.next()?);
    (!model.is_empty() && !place.is_empty() && !path.contains(char::is_whitespace)).then(|| format!("{model}#{place}"))
}

fn text(wide: &[u16]) -> String {
    String::from_utf16_lossy(wide.split(|unit| *unit == 0).next().unwrap_or_default())
}

/// Empty when Windows does not say: the displays then go by short names.
fn devices() -> Vec<Device> {
    // The displays can change between the two calls, which makes the second fail.
    for _ in 0..3 {
        let (mut path_count, mut mode_count) = (0, 0);
        // SAFETY: only writes the two counts.
        if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count) } != ERROR_SUCCESS {
            return Vec::new();
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        // SAFETY: both lists are as long as the counts say.
        let result = unsafe { QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut path_count, paths.as_mut_ptr(), &mut mode_count, modes.as_mut_ptr(), None) };
        if result == ERROR_SUCCESS {
            paths.truncate(path_count as usize);
            return paths.iter().filter_map(device).collect();
        }
    }
    Vec::new()
}

fn device(path: &DISPLAYCONFIG_PATH_INFO) -> Option<Device> {
    let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            adapterId: path.sourceInfo.adapterId,
            id: path.sourceInfo.id,
        },
        ..Default::default()
    };
    let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
            adapterId: path.targetInfo.adapterId,
            id: path.targetInfo.id,
        },
        ..Default::default()
    };
    // SAFETY: each header is the start of a structure of the size it says.
    let known = unsafe { DisplayConfigGetDeviceInfo((&raw mut source).cast()) == 0 && DisplayConfigGetDeviceInfo((&raw mut target).cast()) == 0 };
    if !known {
        return None;
    }
    let built_in = [
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED,
    ];
    let label = if built_in.contains(&target.outputTechnology) { BUILT_IN_SCREEN.to_string() } else { text(&target.monitorFriendlyDeviceName).trim().to_string() };
    Some(Device { source: text(&source.viewGdiDeviceName), path: text(&target.monitorDevicePath), label: Some(label).filter(|label| !label.is_empty()) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_display_keeps_its_name_as_long_as_it_stays_where_it_is() {
        assert_eq!(lasting(r"\\?\DISPLAY#SAM7058#5&1a2b&0&UID4353#{e6f07b5f}").as_deref(), Some("SAM7058#5&1a2b&0&UID4353"));
        for path in ["", r"\\?\DISPLAY", r"\\?\DISPLAY#SAM7058", r"\\?\DISPLAY##x#", r"\\?\DISPLAY#A B#x#"] {
            assert_eq!(lasting(path), None, "{path}");
        }
        assert_eq!(text(&[65, 66, 0, 67]), "AB");
    }

    #[test]
    fn the_displays_of_this_computer_are_found_again_by_their_names() {
        let found = list();
        assert!(!found.is_empty());
        for one in &found {
            assert!(one.size.0 > 0 && one.size.1 > 0 && !one.display.label.is_empty() && !one.display.name.contains(' '), "{one:?}");
            assert_eq!(pick(Some(&one.display.name)).unwrap().monitor, one.monitor);
        }
        assert_eq!(pick(None).unwrap().monitor, found[0].monitor);
        assert!(pick(Some("SAM0000#gone")).is_err(), "no other display takes the place of one that is gone");
    }
}
