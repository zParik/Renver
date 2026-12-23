//! Hyprland: the window list comes from its request socket, and the
//! `hyprland-toplevel-mapping-v1` protocol tells which capture handle is
//! which window. Only the read-only requests `j/clients` and `j/monitors`
//! are sent.

use std::path::PathBuf;

use serde::Deserialize;
use wayland_client::globals::GlobalList;
use wayland_client::{delegate_noop, Connection, Dispatch, QueueHandle};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1;
use wayland_protocols_hyprland::toplevel_mapping::v1::client::hyprland_toplevel_mapping_manager_v1::HyprlandToplevelMappingManagerV1;
use wayland_protocols_hyprland::toplevel_mapping::v1::client::hyprland_toplevel_window_mapping_handle_v1::{Event, HyprlandToplevelWindowMappingHandleV1};

use super::{Desktop, Names, Window};
use crate::ipc;
use crate::toplevel::State;

pub struct Hyprland {
    socket: PathBuf,
}

impl Hyprland {
    /// The Hyprland this process runs under, if there is one.
    pub fn connect() -> Option<Self> {
        let socket = ipc::hyprland_dir()?.join(".socket.sock");
        socket.exists().then_some(Self { socket })
    }

    fn request(&self, text: &str) -> Result<String, String> {
        ipc::exchange(&self.socket, text).map_err(|e| format!("Hyprland does not answer: {e}"))
    }
}

impl Desktop for Hyprland {
    fn windows(&mut self) -> Result<Vec<Window>, String> {
        parse(&self.request("j/clients")?)
    }

    fn monitor(&mut self, window: &Window) -> Option<String> {
        monitor_name(&self.request("j/monitors").ok()?, window.monitor)
    }

    fn names(&self, globals: &GlobalList, queue: &QueueHandle<State>) -> Result<Box<dyn Names>, String> {
        let manager = globals.bind(queue, 1..=1, ()).map_err(|_| "this Hyprland lacks hyprland_toplevel_mapping_manager_v1")?;
        Ok(Box::new(Mapping(manager)))
    }
}

struct Mapping(HyprlandToplevelMappingManagerV1);

impl Names for Mapping {
    fn ask(&self, handle: &ExtForeignToplevelHandleV1, queue: &QueueHandle<State>) {
        self.0.get_window_for_toplevel(handle, queue, handle.clone());
    }
}

delegate_noop!(State: HyprlandToplevelMappingManagerV1);

impl Dispatch<HyprlandToplevelWindowMappingHandleV1, ExtForeignToplevelHandleV1> for State {
    fn event(state: &mut Self, mapping: &HyprlandToplevelWindowMappingHandleV1, event: Event, handle: &ExtForeignToplevelHandleV1, _: &Connection, _: &QueueHandle<Self>) {
        // A window that Hyprland cannot name keeps no id and is never chosen.
        if let Event::WindowAddress { address_hi, address } = event {
            state.name(handle, (address_hi as u64) << 32 | address as u64);
        }
        mapping.destroy();
    }
}

/// One entry of Hyprland's window list.
#[derive(Deserialize)]
struct Client {
    address: String,
    #[serde(default)]
    class: String,
    #[serde(default)]
    pid: i64,
    #[serde(default)]
    monitor: i64,
    #[serde(default)]
    size: [i64; 2],
    /// A number since Hyprland 0.42 (2 and 3 are fullscreen, 1 is
    /// maximised), true or false before.
    #[serde(default)]
    fullscreen: serde_json::Value,
    #[serde(default = "unfocused", rename = "focusHistoryID")]
    focus_history: i64,
    #[serde(default)]
    mapped: bool,
}

fn unfocused() -> i64 {
    -1
}

/// One entry of Hyprland's monitor list.
#[derive(Deserialize)]
struct Monitor {
    id: i64,
    name: String,
}

/// The name of monitor `id` in the reply to `j/monitors`.
fn monitor_name(monitors: &str, id: i64) -> Option<String> {
    let monitors: Vec<Monitor> = serde_json::from_str(monitors).ok()?;
    monitors.into_iter().find(|monitor| monitor.id == id).map(|monitor| monitor.name)
}

/// The open windows in the reply to `j/clients`.
fn parse(clients: &str) -> Result<Vec<Window>, String> {
    let clients: Vec<Client> = serde_json::from_str(clients).map_err(|e| format!("Hyprland's window list is unreadable: {e}"))?;
    let windows = clients.into_iter().filter(|client| client.mapped).filter_map(|client| {
        // The program chooses its class, and the name has to fit on one line
        // of the daemon's replies.
        let class: String = client.class.chars().filter(|c| !c.is_control()).collect();
        let name = if class.trim().is_empty() { "Unnamed window".to_string() } else { class.trim().to_string() };
        Some(Window {
            name,
            id: u64::from_str_radix(client.address.trim_start_matches("0x"), 16).ok()?,
            pid: u32::try_from(client.pid).unwrap_or(0),
            monitor: client.monitor,
            width: u32::try_from(client.size[0]).unwrap_or(0),
            height: u32::try_from(client.size[1]).unwrap_or(0),
            fullscreen: client.fullscreen.as_bool().unwrap_or_else(|| client.fullscreen.as_i64().is_some_and(|mode| mode >= 2)),
            focused: client.focus_history == 0,
        })
    });
    Ok(windows.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONITORS: &str = r#"[{"id": 1, "name": "eDP-1", "width": 1920}, {"id": 0, "name": "HDMI-A-3", "width": 2560}]"#;

    #[test]
    fn windows_and_their_monitors_are_read_from_the_lists() {
        let clients = r#"[
            {"address": "0x55707806e560", "mapped": true, "hidden": false, "at": [965, 51], "size": [950, 1024], "monitor": 1, "class": "editor", "pid": 9622, "xwayland": false, "fullscreen": 0, "focusHistoryID": 1},
            {"address": "0x557077f9d3e0", "mapped": true, "hidden": false, "at": [1920, 0], "size": [2560, 1440], "monitor": 0, "class": "game", "pid": 396454, "xwayland": true, "fullscreen": 2, "focusHistoryID": 0}
        ]"#;
        let windows = parse(clients).unwrap();
        assert_eq!(windows[0], Window { name: "editor".to_string(), id: 0x55707806e560, pid: 9622, monitor: 1, width: 950, height: 1024, fullscreen: false, focused: false });
        assert_eq!(windows[1], Window { name: "game".to_string(), id: 0x557077f9d3e0, pid: 396454, monitor: 0, width: 2560, height: 1440, fullscreen: true, focused: true });
        assert_eq!(windows.iter().map(|window| monitor_name(MONITORS, window.monitor).unwrap()).collect::<Vec<_>>(), ["eDP-1", "HDMI-A-3"]);
    }

    #[test]
    fn odd_entries_do_not_break_the_list() {
        // Not mapped, an unknown process, a maximised window, the old
        // true-or-false fullscreen, a monitor that is gone, a bad address.
        let clients = r#"[
            {"address": "0x1", "mapped": false, "size": [10, 10], "monitor": 0, "pid": 5, "fullscreen": 2, "focusHistoryID": 0},
            {"address": "0x2", "mapped": true, "size": [10, 10], "monitor": 0, "class": " a\nb ", "pid": -1, "fullscreen": 1, "focusHistoryID": 3},
            {"address": "0x3", "mapped": true, "size": [10, 10], "monitor": 7, "pid": 6, "fullscreen": true},
            {"address": "window", "mapped": true}
        ]"#;
        let windows = parse(clients).unwrap();
        assert_eq!(windows.iter().map(|window| window.id).collect::<Vec<_>>(), [2, 3]);
        assert_eq!((windows[0].name.as_str(), windows[1].name.as_str()), ("ab", "Unnamed window"));
        assert_eq!((windows[0].pid, windows[0].fullscreen, windows[0].focused), (0, false, false));
        assert_eq!((monitor_name(MONITORS, windows[1].monitor), windows[1].fullscreen, windows[1].focused), (None, true, false));
    }

    #[test]
    fn a_reply_that_is_not_a_list_is_an_error() {
        assert!(parse("unknown request").unwrap_err().starts_with("Hyprland's window list is unreadable"));
        assert_eq!(monitor_name("", 0), None);
        assert_eq!(parse("[]").unwrap(), []);
    }
}
