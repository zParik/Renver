//! Privileged KMS helper for nvr.
//!
//! Reading the framebuffer that a monitor currently scans out needs
//! `CAP_SYS_ADMIN`. This small program holds that capability so the daemon does
//! not have to. It exports the planes of one output as dma-buf file descriptors
//! and passes them to its parent over the socket it receives as stdin.
//!
//! It takes no file paths. The only argument is an optional connector name, or
//! `--dump` to print what it sees.

use std::fs::{File, OpenOptions};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd, RawFd};
use std::process::ExitCode;

use drm::control::{connector, crtc, from_u32, plane, property, Device as ControlDevice};
use drm::{ClientCapability, Device};
use nix::sys::socket::{getsockname, UnixAddr};
use nvr_kms_helper::{encode_frame, encode_start, recv, send, Hello, PlaneMeta, MAX_PLANES, MODIFIER_INVALID};

struct Card(File);

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl Device for Card {}
impl ControlDevice for Card {}

/// An output that is currently lit.
struct Output {
    connector: connector::Handle,
    name: String,
    crtc: crtc::Handle,
    width: u32,
    height: u32,
    refresh: u32,
}

/// Property handles of one plane, looked up once.
#[derive(Default)]
struct PlaneProps {
    kind: Option<property::Handle>,
    crtc_x: Option<property::Handle>,
    crtc_y: Option<property::Handle>,
    crtc_w: Option<property::Handle>,
    crtc_h: Option<property::Handle>,
    src_x: Option<property::Handle>,
    src_y: Option<property::Handle>,
    src_w: Option<property::Handle>,
    src_h: Option<property::Handle>,
}

const PLANE_TYPE_PRIMARY: u64 = 1;
const PLANE_TYPE_CURSOR: u64 = 2;

fn open_card(index: u32) -> Option<(Card, String)> {
    let path = format!("/dev/dri/card{index}");
    let file = OpenOptions::new().read(true).write(true).open(&path).ok()?;
    let card = Card(file);
    card.set_client_capability(ClientCapability::UniversalPlanes, true).ok()?;
    // Atomic exposes the plane placement properties. Older drivers lack it.
    let _ = card.set_client_capability(ClientCapability::Atomic, true);
    Some((card, path))
}

fn property_value(card: &Card, handle: impl drm::control::ResourceHandle, name: &str) -> Option<u64> {
    property_named(card, handle, name).map(|(_, value)| value)
}

fn property_named(card: &Card, handle: impl drm::control::ResourceHandle, name: &str) -> Option<(property::Handle, u64)> {
    let props = card.get_properties(handle).ok()?;
    for (prop, value) in props.iter() {
        let info = card.get_property(*prop).ok()?;
        if info.name().to_bytes() == name.as_bytes() {
            return Some((*prop, *value));
        }
    }
    None
}

fn connector_crtc(card: &Card, info: &connector::Info) -> Option<crtc::Handle> {
    if let Some(raw) = property_value(card, info.handle(), "CRTC_ID") {
        if let Some(handle) = from_u32::<crtc::Handle>(raw as u32) {
            return Some(handle);
        }
    }
    let encoder = card.get_encoder(info.current_encoder()?).ok()?;
    encoder.crtc()
}

fn outputs(card: &Card) -> Vec<Output> {
    let Ok(resources) = card.resource_handles() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for handle in resources.connectors() {
        let Ok(info) = card.get_connector(*handle, false) else {
            continue;
        };
        if info.state() != connector::State::Connected {
            continue;
        }
        let Some(crtc) = connector_crtc(card, &info) else {
            continue;
        };
        let Some(mode) = card.get_crtc(crtc).ok().and_then(|c| c.mode()) else {
            continue;
        };
        let (width, height) = mode.size();
        found.push(Output {
            connector: *handle,
            name: format!("{}-{}", info.interface().as_str(), info.interface_id()),
            crtc,
            width: width as u32,
            height: height as u32,
            refresh: mode.vrefresh(),
        });
    }
    found
}

/// Finds the requested output, or the largest lit one when none is named.
fn find_output(wanted: Option<&str>) -> Option<(Card, String, Output)> {
    let mut best: Option<(Card, String, Output)> = None;
    for index in 0..16 {
        let Some((card, path)) = open_card(index) else {
            continue;
        };
        for output in outputs(&card) {
            match wanted {
                Some(name) if output.name == name => return Some((card, path, output)),
                Some(_) => continue,
                None => {
                    let area = output.width as u64 * output.height as u64;
                    let best_area = best.as_ref().map_or(0, |(_, _, b)| b.width as u64 * b.height as u64);
                    if area > best_area {
                        // Reopening is simpler than sharing one card between candidates.
                        let (card, path) = open_card(index)?;
                        best = Some((card, path, output));
                    }
                }
            }
        }
    }
    best
}

fn plane_props(card: &Card, handle: plane::Handle) -> PlaneProps {
    let mut props = PlaneProps::default();
    let Ok(set) = card.get_properties(handle) else {
        return props;
    };
    for (prop, _) in set.iter() {
        let Ok(info) = card.get_property(*prop) else {
            continue;
        };
        let slot = match info.name().to_bytes() {
            b"type" => &mut props.kind,
            b"CRTC_X" => &mut props.crtc_x,
            b"CRTC_Y" => &mut props.crtc_y,
            b"CRTC_W" => &mut props.crtc_w,
            b"CRTC_H" => &mut props.crtc_h,
            b"SRC_X" => &mut props.src_x,
            b"SRC_Y" => &mut props.src_y,
            b"SRC_W" => &mut props.src_w,
            b"SRC_H" => &mut props.src_h,
            _ => continue,
        };
        *slot = Some(*prop);
    }
    props
}

struct Grabber {
    card: Card,
    connector: connector::Handle,
    /// The property that says which CRTC feeds the connector. Older drivers
    /// lack it.
    fed_by: Option<property::Handle>,
    crtc: crtc::Handle,
    planes: Vec<(plane::Handle, PlaneProps)>,
}

impl Grabber {
    fn new(card: Card, connector: connector::Handle, crtc: crtc::Handle) -> Result<Self, String> {
        let planes = Self::planes_for(&card, crtc)?;
        let fed_by = property_named(&card, connector, "CRTC_ID").map(|(property, _)| property);
        Ok(Self { card, connector, fed_by, crtc, planes })
    }

    fn planes_for(card: &Card, crtc: crtc::Handle) -> Result<Vec<(plane::Handle, PlaneProps)>, String> {
        let handles = card.plane_handles().map_err(|e| format!("cannot list planes: {e}"))?;
        let resources = card.resource_handles().map_err(|e| format!("cannot list outputs: {e}"))?;
        // A card has planes for each of its outputs, and `grab` asks about
        // every plane kept here on every frame. Those that can never show on
        // this output are left out.
        let fits = |plane: &plane::Handle| card.get_plane(*plane).map_or(true, |info| resources.filter_crtcs(info.possible_crtcs()).contains(&crtc));
        Ok(handles.into_iter().filter(fits).map(|h| (h, plane_props(card, h))).collect())
    }

    /// Stays with the connector. When a monitor is unplugged, its CRTC can be
    /// given to another monitor, which nobody asked to record. False while
    /// nothing feeds the connector.
    fn follow(&mut self) -> Result<bool, String> {
        let Some(fed_by) = self.fed_by else { return Ok(true) };
        let set = self.card.get_properties(self.connector).map_err(|e| format!("cannot read the output: {e}"))?;
        let now = set.iter().find(|(property, _)| **property == fed_by).and_then(|(_, value)| from_u32::<crtc::Handle>(*value as u32));
        let Some(crtc) = now else { return Ok(false) };
        if crtc != self.crtc {
            self.planes = Self::planes_for(&self.card, crtc)?;
            self.crtc = crtc;
        }
        Ok(true)
    }

    /// Exports every plane that is visible on the output, bottom plane first.
    fn grab(&mut self) -> Result<Vec<(PlaneMeta, Vec<OwnedFd>)>, String> {
        if !self.follow()? {
            return Ok(Vec::new());
        }
        let mut grabbed: Vec<(u64, PlaneMeta, Vec<OwnedFd>)> = Vec::new();
        for (handle, props) in &self.planes {
            let Ok(info) = self.card.get_plane(*handle) else {
                continue;
            };
            if info.crtc() != Some(self.crtc) {
                continue;
            }
            let Some(fb) = info.framebuffer() else {
                continue;
            };
            let fb = match self.card.get_planar_framebuffer(fb) {
                Ok(fb) => fb,
                // The framebuffer can vanish between the two calls.
                Err(_) => continue,
            };

            let values = self.card.get_properties(*handle).ok();
            let value = |prop: Option<property::Handle>| -> Option<u64> {
                let (props, vals) = values.as_ref()?.as_props_and_values();
                let index = props.iter().position(|p| Some(*p) == prop)?;
                Some(vals[index])
            };
            let kind = value(props.kind);
            let (width, height) = fb.size();
            let placed = value(props.crtc_w).is_some();
            if !placed && kind != Some(PLANE_TYPE_PRIMARY) && kind.is_some() {
                // Without placement properties only the primary plane has a known position.
                continue;
            }

            let buffers = fb.buffers();
            if buffers[0].is_none() {
                // The kernel withheld the buffer handles.
                return Err(capability_hint());
            }
            let mut fds = Vec::new();
            let mut export_error = None;
            for buffer in buffers.iter().flatten() {
                match self.card.buffer_to_prime_fd(*buffer, nix::libc::O_CLOEXEC as u32) {
                    Ok(fd) => fds.push(fd),
                    Err(e) => export_error = Some(e),
                }
            }
            // GETFB2 hands out fresh GEM handles on every call. Close each one
            // once, or the kernel keeps every old framebuffer alive.
            let mut raw: Vec<u32> = buffers.iter().flatten().map(|b| u32::from(*b)).collect();
            raw.sort_unstable();
            raw.dedup();
            for handle in raw {
                if let Some(buffer) = from_u32::<drm::buffer::Handle>(handle) {
                    let _ = self.card.close_buffer(buffer);
                }
            }
            if let Some(e) = export_error {
                return Err(format!("cannot export framebuffer: {e}"));
            }

            let meta = PlaneMeta {
                objects: fds.len() as u32,
                width,
                height,
                fourcc: fb.pixel_format() as u32,
                modifier: fb.modifier().map_or(MODIFIER_INVALID, u64::from),
                pitches: fb.pitches(),
                offsets: fb.offsets(),
                crtc_x: value(props.crtc_x).map_or(0, |v| v as i64 as i32),
                crtc_y: value(props.crtc_y).map_or(0, |v| v as i64 as i32),
                crtc_w: value(props.crtc_w).map_or(width, |v| v as u32),
                crtc_h: value(props.crtc_h).map_or(height, |v| v as u32),
                // Source coordinates are 16.16 fixed point.
                src_x: value(props.src_x).map_or(0, |v| (v >> 16) as u32),
                src_y: value(props.src_y).map_or(0, |v| (v >> 16) as u32),
                src_w: value(props.src_w).map_or(width, |v| (v >> 16) as u32),
                src_h: value(props.src_h).map_or(height, |v| (v >> 16) as u32),
            };
            // Draw order: primary, then overlays, then the cursor on top.
            let order = match kind {
                Some(PLANE_TYPE_PRIMARY) | None => 0,
                Some(PLANE_TYPE_CURSOR) => 2,
                Some(_) => 1,
            };
            grabbed.push((order, meta, fds));
        }
        grabbed.sort_by_key(|(order, _, _)| *order);
        grabbed.truncate(MAX_PLANES);
        Ok(grabbed.into_iter().map(|(_, meta, fds)| (meta, fds)).collect())
    }
}

fn capability_hint() -> String {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "nvr-kms-helper".into());
    format!("missing CAP_SYS_ADMIN. Run once: sudo setcap cap_sys_admin+ep {exe}")
}

fn dump() -> ExitCode {
    for index in 0..16 {
        let Some((card, path)) = open_card(index) else {
            continue;
        };
        println!("{path}");
        for output in outputs(&card) {
            println!("  output {} {}x{}@{}", output.name, output.width, output.height, output.refresh);
            let mut grabber = match Grabber::new(card_clone(index), output.connector, output.crtc) {
                Ok(g) => g,
                Err(e) => {
                    println!("    {e}");
                    continue;
                }
            };
            match grabber.grab() {
                Ok(planes) => {
                    for (meta, fds) in planes {
                        let fourcc = meta.fourcc.to_le_bytes();
                        println!(
                            "    plane {}x{} {} modifier={:#x} objects={} pitch={} at {},{} {}x{} src {},{} {}x{}",
                            meta.width,
                            meta.height,
                            String::from_utf8_lossy(&fourcc),
                            meta.modifier,
                            fds.len(),
                            meta.pitches[0],
                            meta.crtc_x,
                            meta.crtc_y,
                            meta.crtc_w,
                            meta.crtc_h,
                            meta.src_x,
                            meta.src_y,
                            meta.src_w,
                            meta.src_h,
                        );
                    }
                }
                Err(e) => println!("    {e}"),
            }
        }
    }
    ExitCode::SUCCESS
}

fn card_clone(index: u32) -> Card {
    // Only called for an index that opened a moment ago.
    open_card(index).expect("DRM card disappeared").0
}

/// Picks the output and proves that its framebuffers can be read.
fn prepare(wanted: Option<&str>) -> Result<(Grabber, Hello), String> {
    let (card, path, output) = find_output(wanted).ok_or_else(|| match wanted {
        Some(name) => format!("no active output named {name}"),
        None => "no active output found".to_string(),
    })?;
    let mut grabber = Grabber::new(card, output.connector, output.crtc)?;
    grabber.grab()?;
    let hello = Hello {
        card: path,
        connector: output.name,
        width: output.width,
        height: output.height,
        refresh: output.refresh,
    };
    Ok((grabber, hello))
}

fn serve(wanted: Option<&str>) -> Result<(), String> {
    let stdin = std::io::stdin();
    let socket = stdin.as_fd();
    // Started by hand there is nobody to send a picture to, so no device is opened.
    if getsockname::<UnixAddr>(socket.as_raw_fd()).is_err() {
        return Err("only nvr can start this program. To see what it can read, add --dump".to_string());
    }
    // The daemon shows the reason to the user, so a failure goes to it too.
    let (start, grabber) = match prepare(wanted) {
        Ok((grabber, hello)) => (Ok(hello), Some(grabber)),
        Err(reason) => (Err(reason), None),
    };
    let sent = send(socket, &encode_start(&start), &[]);
    let (Some(mut grabber), Ok(_)) = (grabber, &start) else {
        return Err(start.err().unwrap_or_default());
    };
    sent.map_err(|e| format!("stdin is not the daemon socket: {e}"))?;

    let mut request = [0u8; 8];
    loop {
        match recv(socket, &mut request) {
            Ok((0, _)) => return Ok(()),
            Ok(_) => {}
            Err(e) => return Err(format!("socket read failed: {e}")),
        }
        // A failed grab is reported as an empty frame, so one bad frame does
        // not stop the recording.
        let planes = grabber.grab().unwrap_or_default();
        let metas: Vec<PlaneMeta> = planes.iter().map(|(meta, _)| *meta).collect();
        let fds: Vec<RawFd> = planes.iter().flat_map(|(_, fds)| fds.iter().map(|fd| fd.as_raw_fd())).collect();
        if send(socket, &encode_frame(&metas), &fds).is_err() {
            return Ok(());
        }
    }
}

const USAGE: &str = "usage: nvr-kms-helper [OUTPUT] | nvr-kms-helper --dump | nvr-kms-helper --version

Reads the picture of a monitor for nvr, which starts it by itself.

  OUTPUT     the monitor, for example DP-1. Default: the largest one in use
  --dump     print what can be read of each monitor";

fn main() -> ExitCode {
    let arg = std::env::args().nth(1);
    // Without these, the words would be looked up as the name of an output.
    match arg.as_deref() {
        Some("--dump") => return dump(),
        Some("--version") => {
            println!("nvr-kms-helper {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("--help" | "-h") => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    match serve(arg.as_deref()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("nvr-kms-helper: {message}");
            ExitCode::FAILURE
        }
    }
}
