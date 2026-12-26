//! The picture of one window, through the Wayland protocols
//! `ext-foreign-toplevel-list-v1`, `ext-image-capture-source-v1` and
//! `ext-image-copy-capture-v1`. The compositor copies the window into
//! DMA-BUF buffers that are made here, so no pixel passes through the CPU.

use std::os::fd::{AsFd, AsRawFd};
use std::time::{Duration, Instant};

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_buffer, wl_registry};
use wayland_client::{delegate_noop, event_created_child, Connection, Dispatch, EventQueue, QueueHandle, WEnum};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::{self, ExtForeignToplevelHandleV1};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_list_v1::{self, ExtForeignToplevelListV1};
use wayland_protocols::ext::image_capture_source::v1::client::ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1;
use wayland_protocols::ext::image_capture_source::v1::client::ext_image_capture_source_v1::ExtImageCaptureSourceV1;
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1, FailureReason};
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options};
use wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1};
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_buffer_params_v1::{Flags, ZwpLinuxBufferParamsV1};
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1;

use nvr_kms_helper::MODIFIER_INVALID;

use crate::gbm::{Buffer, Device, Gbm};
use crate::window::{Desktop, Names};

/// The DRM formats `XR24` and `AR24`: 8 bits per colour, without and with
/// transparency.
const XRGB8888: u32 = u32::from_le_bytes(*b"XR24");
const ARGB8888: u32 = u32::from_le_bytes(*b"AR24");
/// How long a session that the compositor ended stays ended before the same
/// window is asked for again.
const RETRY: Duration = Duration::from_secs(1);
/// Frames in a row that the compositor may turn down for their buffer before
/// the buffers count as unusable.
const MAX_REFUSALS: u32 = 120;

/// What a capture session asks of the buffers it is given.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Constraints {
    size: (u32, u32),
    /// Device number of the graphics device the buffers must come from.
    device: Option<u64>,
    /// DRM formats, each with the modifiers the compositor takes.
    formats: Vec<(u32, Vec<u64>)>,
}

impl Constraints {
    /// The formats to try, best first: opaque 8-bit colour, then the same
    /// with transparency, then the rest as the compositor ordered them. The
    /// modifier that names no layout is left out.
    fn wanted(&self) -> Vec<(u32, Vec<u64>)> {
        let rank = |format: u32| [XRGB8888, ARGB8888].iter().position(|known| *known == format).unwrap_or(2);
        let mut formats: Vec<(u32, Vec<u64>)> = self.formats.iter().map(|(format, modifiers)| (*format, modifiers.iter().copied().filter(|modifier| *modifier != MODIFIER_INVALID).collect())).collect();
        formats.sort_by_key(|(format, _)| rank(*format));
        formats
    }
}

/// What the compositor has said and nobody has acted on yet.
#[derive(Default)]
pub struct State {
    /// The open windows, each with its id once the desktop has named it.
    toplevels: Vec<(ExtForeignToplevelHandleV1, Option<u64>)>,
    /// Windows that the desktop has not been asked about yet.
    unnamed: Vec<ExtForeignToplevelHandleV1>,
    /// Number of the session whose events count. Events of an earlier
    /// session can still arrive after it has been ended.
    serial: u32,
    arriving: Constraints,
    constraints: Option<Constraints>,
    /// The compositor ended the session.
    stopped: bool,
    /// The frame that was asked for is done: true when it holds a picture.
    finished: Option<bool>,
    /// When the picture of that frame was taken.
    taken: Option<Instant>,
    /// Frames in a row that failed because the compositor did not take the
    /// buffer.
    refusals: u32,
}

impl State {
    /// Records that `handle` is the window `id`.
    pub fn name(&mut self, handle: &ExtForeignToplevelHandleV1, id: u64) {
        if let Some(toplevel) = self.toplevels.iter_mut().find(|toplevel| &toplevel.0 == handle) {
            toplevel.1 = Some(id);
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

delegate_noop!(State: ignore ZwpLinuxDmabufV1);
delegate_noop!(State: ignore ZwpLinuxBufferParamsV1);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ExtForeignToplevelImageCaptureSourceManagerV1);
delegate_noop!(State: ExtImageCaptureSourceV1);
delegate_noop!(State: ExtImageCopyCaptureManagerV1);

impl Dispatch<ExtForeignToplevelListV1, ()> for State {
    fn event(state: &mut Self, _: &ExtForeignToplevelListV1, event: ext_foreign_toplevel_list_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let ext_foreign_toplevel_list_v1::Event::Toplevel { toplevel } = event {
            state.toplevels.push((toplevel.clone(), None));
            state.unnamed.push(toplevel);
        }
    }

    event_created_child!(State, ExtForeignToplevelListV1, [
        ext_foreign_toplevel_list_v1::EVT_TOPLEVEL_OPCODE => (ExtForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ExtForeignToplevelHandleV1, ()> for State {
    fn event(state: &mut Self, handle: &ExtForeignToplevelHandleV1, event: ext_foreign_toplevel_handle_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let ext_foreign_toplevel_handle_v1::Event::Closed = event {
            state.toplevels.retain(|toplevel| &toplevel.0 != handle);
            state.unnamed.retain(|unnamed| unnamed != handle);
            handle.destroy();
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, u32> for State {
    fn event(state: &mut Self, _: &ExtImageCopyCaptureSessionV1, event: ext_image_copy_capture_session_v1::Event, serial: &u32, _: &Connection, _: &QueueHandle<Self>) {
        use ext_image_copy_capture_session_v1::Event;
        if *serial != state.serial {
            return;
        }
        match event {
            Event::BufferSize { width, height } => state.arriving.size = (width, height),
            Event::DmabufDevice { device } => state.arriving.device = device.as_slice().try_into().ok().map(u64::from_ne_bytes),
            Event::DmabufFormat { format, modifiers } => {
                let modifiers = modifiers.as_chunks::<8>().0.iter().map(|bytes| u64::from_ne_bytes(*bytes)).collect();
                state.arriving.formats.push((format, modifiers));
            }
            Event::Done => (state.constraints, state.refusals) = (Some(std::mem::take(&mut state.arriving)), 0),
            Event::Stopped => state.stopped = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, u32> for State {
    fn event(state: &mut Self, _: &ExtImageCopyCaptureFrameV1, event: ext_image_copy_capture_frame_v1::Event, serial: &u32, _: &Connection, _: &QueueHandle<Self>) {
        use ext_image_copy_capture_frame_v1::Event;
        if *serial != state.serial {
            return;
        }
        match event {
            Event::Ready => (state.finished, state.refusals) = (Some(true), 0),
            Event::PresentationTime { tv_sec_hi, tv_sec_lo, tv_nsec } => {
                let time = Duration::new((tv_sec_hi as u64) << 32 | tv_sec_lo as u64, tv_nsec.min(999_999_999));
                state.taken = Instant::now().checked_sub(monotonic().saturating_sub(time));
            }
            Event::Failed { reason } => {
                state.finished = Some(false);
                state.stopped |= reason == WEnum::Value(FailureReason::Stopped);
                state.refusals += u32::from(reason == WEnum::Value(FailureReason::BufferConstraints));
            }
            _ => {}
        }
    }
}

/// The clock that the compositor's times are on.
fn monotonic() -> Duration {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `time` is valid for the call, which only writes to it.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) };
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

/// One buffer the compositor copies the window into.
struct Slot {
    buffer: Buffer,
    wl: wl_buffer::WlBuffer,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.wl.destroy();
    }
}

/// The capture of one window.
struct Session {
    window: u64,
    source: ExtImageCaptureSourceV1,
    session: ExtImageCopyCaptureSessionV1,
    /// Two buffers that take turns: one holds the newest picture while the
    /// compositor fills the other.
    slots: Vec<Slot>,
    /// The frame that is asked for, and the slot it goes into.
    pending: Option<(ExtImageCopyCaptureFrameV1, usize)>,
    /// The slot with the newest finished picture.
    newest: Option<usize>,
    /// When the compositor took the picture that is shown.
    taken: Option<Instant>,
    /// The newest picture from before the window changed size. It is shown
    /// until the first picture of the new size is finished.
    kept: Option<Slot>,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some((frame, _)) = self.pending.take() {
            frame.destroy();
        }
        self.session.destroy();
        self.source.destroy();
    }
}

/// Follows one window at a time and keeps its newest picture.
pub struct WindowCapture {
    queue: EventQueue<State>,
    handle: QueueHandle<State>,
    state: State,
    names: Box<dyn Names>,
    sources: ExtForeignToplevelImageCaptureSourceManagerV1,
    manager: ExtImageCopyCaptureManagerV1,
    dmabuf: ZwpLinuxDmabufV1,
    gbm: Gbm,
    device: Option<Device>,
    session: Option<Session>,
    is_new: bool,
    /// No session starts before this time.
    retry_at: Instant,
}

fn broken(error: impl std::fmt::Display) -> String {
    format!("the connection to the Wayland compositor broke: {error}")
}

impl WindowCapture {
    /// Connects to the compositor. Fails with what is missing when one
    /// window cannot be recorded here.
    pub fn connect(desktop: &dyn Desktop) -> Result<Self, String> {
        let connection = Connection::connect_to_env().map_err(|e| format!("no Wayland compositor answers: {e}"))?;
        let (globals, mut queue) = registry_queue_init::<State>(&connection).map_err(broken)?;
        let handle = queue.handle();
        let lacks = |protocol: &str| format!("the compositor lacks {protocol}");
        let _list: ExtForeignToplevelListV1 = globals.bind(&handle, 1..=1, ()).map_err(|_| lacks("ext_foreign_toplevel_list_v1"))?;
        let sources = globals.bind(&handle, 1..=1, ()).map_err(|_| lacks("ext_foreign_toplevel_image_capture_source_manager_v1"))?;
        let manager = globals.bind(&handle, 1..=1, ()).map_err(|_| lacks("ext_image_copy_capture_manager_v1"))?;
        // Version 2 brought `create_immed`. Past version 4 there is nothing
        // that is used here.
        let dmabuf = globals.bind(&handle, 2..=4, ()).map_err(|_| lacks("zwp_linux_dmabuf_v1"))?;
        let names = desktop.names(&globals, &handle)?;
        let gbm = Gbm::load()?;
        let mut state = State::default();
        queue.roundtrip(&mut state).map_err(broken)?;
        Ok(Self { queue, handle, state, names, sources, manager, dmabuf, gbm, device: None, session: None, is_new: false, retry_at: Instant::now() })
    }

    /// Takes what the compositor has sent, without waiting for more.
    fn pump(&mut self) -> Result<(), String> {
        self.queue.flush().map_err(broken)?;
        if let Some(reading) = self.queue.prepare_read() {
            let mut socket = libc::pollfd { fd: reading.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: `socket` is one valid entry, and a timeout of 0 never waits.
            if unsafe { libc::poll(&mut socket, 1, 0) } > 0 {
                match reading.read() {
                    Ok(_) => {}
                    Err(wayland_client::backend::WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(broken(error)),
                }
            }
        }
        self.queue.dispatch_pending(&mut self.state).map_err(broken)?;
        for handle in std::mem::take(&mut self.state.unnamed) {
            self.names.ask(&handle, &self.handle);
        }
        Ok(())
    }

    /// Makes the two buffers of a session for its new constraints.
    fn slots(&mut self, constraints: &Constraints) -> Result<Vec<Slot>, String> {
        // A batch of constraints may leave the device out. The one that is
        // open stays in use then.
        if let Some(number) = constraints.device.filter(|number| self.device.as_ref().is_none_or(|device| device.number() != *number)) {
            self.device = Some(self.gbm.device(number)?);
        }
        let device = self.device.as_ref().ok_or("the compositor named no graphics device for the window's buffers")?;
        let (width, height) = constraints.size;
        // A window without a size has no picture. The next size brings new
        // constraints.
        if width == 0 || height == 0 {
            return Ok(Vec::new());
        }
        let mut failure = "the compositor offered no buffer format".to_string();
        for (format, modifiers) in constraints.wanted() {
            match (0..2).map(|_| device.buffer(width, height, format, &modifiers)).collect::<Result<Vec<Buffer>, String>>() {
                Ok(buffers) => return Ok(buffers.into_iter().map(|buffer| self.slot(buffer)).collect()),
                Err(error) => failure = error,
            }
        }
        Err(failure)
    }

    /// Hands `buffer` to the compositor.
    fn slot(&self, buffer: Buffer) -> Slot {
        let params = self.dmabuf.create_params(&self.handle, ());
        params.add(buffer.fd().as_fd(), 0, buffer.offset, buffer.stride, (buffer.modifier >> 32) as u32, buffer.modifier as u32);
        let wl = params.create_immed(buffer.width as i32, buffer.height as i32, buffer.fourcc, Flags::empty(), &self.handle, ());
        params.destroy();
        Slot { buffer, wl }
    }

    /// When the compositor took the picture that `frame` returned last, if
    /// it said so.
    pub fn taken(&self) -> Option<Instant> {
        self.session.as_ref().and_then(|session| session.taken)
    }

    /// Whether the last call of `frame` got a picture that the one before it
    /// did not have.
    pub fn is_new(&self) -> bool {
        self.is_new
    }

    /// Follows `window`, or no window, and returns the newest finished
    /// picture of it. Never waits: a window with nothing new keeps its last
    /// picture. Without `more`, no further picture is asked for, which costs
    /// the compositor nothing. An error means that one window cannot be
    /// recorded here.
    pub fn frame(&mut self, window: Option<u64>, more: bool) -> Result<Option<&Buffer>, String> {
        self.pump()?;
        self.is_new = false;
        if self.state.refusals >= MAX_REFUSALS {
            return Err("the compositor does not take the buffers that the graphics driver makes".to_string());
        }
        if self.session.as_ref().is_some_and(|session| Some(session.window) != window || self.state.stopped) {
            if self.state.stopped {
                self.retry_at = Instant::now() + RETRY;
            }
            self.session = None;
        }
        if let (None, Some(window)) = (&self.session, window) {
            let toplevel = self.state.toplevels.iter().find(|toplevel| toplevel.1 == Some(window)).filter(|_| Instant::now() >= self.retry_at);
            if let Some((toplevel, _)) = toplevel {
                let serial = self.state.serial.wrapping_add(1);
                (self.state.serial, self.state.arriving, self.state.constraints, self.state.stopped, self.state.finished, self.state.refusals) = (serial, Constraints::default(), None, false, None, 0);
                let source = self.sources.create_source(toplevel, &self.handle, ());
                // The pointer is part of the picture, as it is on the screen.
                let session = self.manager.create_session(&source, Options::PaintCursors, &self.handle, serial);
                self.session = Some(Session { window, source, session, slots: Vec::new(), pending: None, newest: None, taken: None, kept: None });
            }
        }
        if self.session.is_some() {
            if let Some(constraints) = self.state.constraints.take() {
                let slots = self.slots(&constraints)?;
                let session = self.session.as_mut().unwrap();
                // The frame that is on its way went into a buffer that no
                // longer fits. Its end is not waited for.
                if let Some((frame, _)) = session.pending.take() {
                    frame.destroy();
                    self.state.finished = None;
                }
                let mut old = std::mem::replace(&mut session.slots, slots);
                if let Some(newest) = session.newest.take() {
                    session.kept = Some(old.swap_remove(newest));
                }
            }
            let session = self.session.as_mut().unwrap();
            // The frame that was asked for stays in `pending` until the
            // compositor has said how it ended.
            if let Some(holds_picture) = self.state.finished.take()
                && let Some((frame, slot)) = session.pending.take()
            {
                frame.destroy();
                if holds_picture {
                    (session.newest, session.kept, session.taken) = (Some(slot), None, self.state.taken.take());
                    self.is_new = true;
                }
            }
            // The first picture is asked for in any case: without one the window
            // does not count as shown.
            if (more || session.newest.is_none()) && session.pending.is_none() && !session.slots.is_empty() {
                let slot = session.newest.map_or(0, |newest| 1 - newest);
                let buffer = &session.slots[slot].buffer;
                let frame = session.session.create_frame(&self.handle, self.state.serial);
                frame.attach_buffer(&session.slots[slot].wl);
                frame.damage_buffer(0, 0, buffer.width as i32, buffer.height as i32);
                frame.capture();
                session.pending = Some((frame, slot));
            }
        }
        self.queue.flush().map_err(broken)?;
        let session = self.session.as_ref();
        Ok(session.and_then(|session| session.newest.map(|newest| &session.slots[newest]).or(session.kept.as_ref())).map(|slot| &slot.buffer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_eight_bit_colour_is_tried_first() {
        let other = u32::from_le_bytes(*b"AB30");
        let constraints = Constraints { size: (1280, 720), device: None, formats: vec![(other, vec![7]), (ARGB8888, vec![1, 2, MODIFIER_INVALID]), (XRGB8888, vec![MODIFIER_INVALID])] };
        assert_eq!(constraints.wanted(), [(XRGB8888, vec![]), (ARGB8888, vec![1, 2]), (other, vec![7])]);
        assert_eq!(Constraints::default().wanted(), []);
    }
}
