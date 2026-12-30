//! The panel on Wayland. With the wlr-layer-shell protocol it is a surface on
//! the overlay layer, which is above fullscreen windows, and takes the keyboard
//! while it is open. GNOME lacks that protocol. There the panel is a
//! see-through fullscreen window, which closes when another gets the keyboard.

use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface, wl_touch};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::wp::cursor_shape::v1::client::{wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1};
use wayland_protocols::wp::fractional_scale::v1::client::{wp_fractional_scale_manager_v1, wp_fractional_scale_v1};
use wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::{zwp_keyboard_shortcuts_inhibit_manager_v1, zwp_keyboard_shortcuts_inhibitor_v1};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};
use xkbcommon::xkb;

use super::backend::{Backend, Options};
use super::surface::{App, Flow, Frame, Input, Key, KeyPress};
use crate::keys::Mods;

/// The main pointer button, `BTN_LEFT` of the Linux input codes.
const MAIN_BUTTON: u32 = 0x110;
/// Buffers kept at most. One is enough while the compositor copies each
/// frame at once; the others cover a compositor that holds on to them.
const MAX_BUFFERS: usize = 3;

/// Pixels shared with the compositor.
struct Buffer {
    id: usize,
    buffer: wl_buffer::WlBuffer,
    pool: wl_shm_pool::WlShmPool,
    pixels: *mut u32,
    width: usize,
    height: usize,
    /// The compositor still reads from it.
    busy: bool,
}

impl Buffer {
    fn new(id: usize, width: usize, height: usize, shm: &wl_shm::WlShm, queue: &QueueHandle<State>) -> Result<Self, String> {
        let failed = |what: &str| format!("cannot {what} the panel's pixel buffer: {}", std::io::Error::last_os_error());
        let bytes = width * height * 4;
        let file = unsafe { libc::memfd_create(c"nvr-overlay".as_ptr(), libc::MFD_CLOEXEC) };
        if file < 0 {
            return Err(failed("create"));
        }
        let file = unsafe { OwnedFd::from_raw_fd(file) };
        if unsafe { libc::ftruncate(file.as_raw_fd(), bytes as libc::off_t) } != 0 {
            return Err(failed("size"));
        }
        let pixels = unsafe { libc::mmap(std::ptr::null_mut(), bytes, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, file.as_raw_fd(), 0) };
        if pixels == libc::MAP_FAILED {
            return Err(failed("map"));
        }
        let pool = shm.create_pool(file.as_fd(), bytes as i32, queue, ());
        let buffer = pool.create_buffer(0, width as i32, height as i32, width as i32 * 4, wl_shm::Format::Argb8888, queue, id);
        Ok(Self { id, buffer, pool, pixels: pixels.cast(), width, height, busy: false })
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
        unsafe { libc::munmap(self.pixels.cast(), self.width * self.height * 4) };
    }
}

/// Turns wheel events into whole notches. A wheel reports notches; a touchpad
/// reports a distance, of which 15 units count as one notch.
#[derive(Default)]
struct Wheel {
    /// Notches of this frame in 120ths, from a device that counts them.
    counted: f64,
    /// Distance of this frame.
    distance: f64,
    /// What earlier frames left over, in 120ths of a notch.
    rest: f64,
}

impl Wheel {
    /// Ends a frame of pointer events. Returns the notches turned, positive
    /// away from the user.
    fn frame(&mut self) -> i32 {
        self.rest += if self.counted != 0.0 { self.counted } else { self.distance * 8.0 };
        (self.counted, self.distance) = (0.0, 0.0);
        let notches = (self.rest / 120.0).trunc();
        self.rest -= notches * 120.0;
        // Wayland counts scrolling down as positive.
        -notches as i32
    }
}

/// The keyboard: its layout, and the key that is held down.
struct Keys {
    context: xkb::Context,
    state: Option<xkb::State>,
    /// Repeats per second, and milliseconds before the first one.
    repeat: (i32, i32),
    /// Key code of the held key, what it sends, and when it sends it next.
    held: Option<(u32, KeyPress, Instant)>,
}

/// What pressing the key with Linux input code `code` means in `state`.
/// `None` for a modifier key.
fn key_press(state: &xkb::State, code: u32) -> Option<KeyPress> {
    use xkb::keysyms as sym;
    let code = xkb::Keycode::new(code + 8);
    let symbol = state.key_get_one_sym(code);
    if symbol.raw() == sym::KEY_NoSymbol || symbol.is_modifier_key() {
        return None;
    }
    // The key as it is without modifiers, which is how a hotkey names it.
    let plain = state.get_keymap().key_get_syms_by_level(code, state.key_get_layout(code), 0).first().copied().unwrap_or(symbol);
    let held = |name: &str| state.mod_name_is_active(name, xkb::STATE_MODS_EFFECTIVE);
    let mods = Mods { ctrl: held(xkb::MOD_NAME_CTRL), alt: held(xkb::MOD_NAME_ALT), shift: held(xkb::MOD_NAME_SHIFT), logo: held(xkb::MOD_NAME_LOGO) };
    let key = match symbol.raw() {
        sym::KEY_Escape => Key::Escape,
        sym::KEY_Return | sym::KEY_KP_Enter => Key::Enter,
        sym::KEY_space => Key::Space,
        sym::KEY_ISO_Left_Tab => Key::BackTab,
        sym::KEY_Tab if mods.shift => Key::BackTab,
        sym::KEY_Tab => Key::Tab,
        sym::KEY_Left => Key::Left,
        sym::KEY_Right => Key::Right,
        sym::KEY_Up => Key::Up,
        sym::KEY_Down => Key::Down,
        sym::KEY_Home => Key::Home,
        sym::KEY_End => Key::End,
        sym::KEY_BackSpace => Key::Backspace,
        sym::KEY_Delete => Key::Delete,
        _ => Key::Other,
    };
    Some(KeyPress { key, mods, name: xkb::keysym_get_name(plain) })
}

/// Size in buffer pixels of `logical` pixels at a scale given in 120ths.
fn scaled(logical: u32, scale: u32) -> usize {
    ((logical * scale + 60) / 120).max(1) as usize
}

/// Notes that the pointer or the finger is at `at` now. Of movements that wait
/// one after another only the last counts, so that a drag does not fall behind.
fn move_to(inputs: &mut Vec<Input>, at: (f32, f32)) {
    if let Some(Input::PointerMove { .. }) = inputs.last() {
        inputs.pop();
    }
    inputs.push(Input::PointerMove { x: at.0, y: at.1 });
}

/// Everything the compositor's events change.
struct State {
    /// Size of the surface in logical pixels, once the compositor has set it.
    size: Option<(u32, u32)>,
    /// The size a window is offered, until the compositor asks to use it.
    offered: Option<(u32, u32)>,
    /// The panel is a window and closes when it loses the keyboard.
    window: bool,
    /// The size or the scale changed since the app was told.
    resized: bool,
    closed: bool,
    /// Buffer pixels per logical pixel, in 120ths.
    scale: u32,
    /// The compositor reports the scale as a fraction.
    fractional: bool,
    inputs: Vec<Input>,
    /// A frame is with the compositor, which has not asked for the next.
    waiting: bool,
    buffers: Vec<Buffer>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    touch: Option<wl_touch::WlTouch>,
    cursor_shapes: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,
    cursor: Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,
    pointer_image: Option<PointerImage>,
    /// Where the pointer or the finger is.
    at: (f32, f32),
    wheel: Wheel,
    /// The finger that is followed. Others are ignored.
    finger: Option<i32>,
    keys: Keys,
    /// Outputs with their names, while looking for one by name.
    outputs: Vec<(wl_output::WlOutput, String)>,
}

impl State {
    fn pointer_frame(&mut self) {
        let steps = self.wheel.frame();
        if steps != 0 {
            self.inputs.push(Input::Scroll { x: self.at.0, y: self.at.1, steps });
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

delegate_noop!(State: wl_compositor::WlCompositor);
delegate_noop!(State: wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: zwlr_layer_shell_v1::ZwlrLayerShellV1);

/// What the compositor shows the surface as.
enum Role {
    Layer(zwlr_layer_surface_v1::ZwlrLayerSurfaceV1),
    Window { shell: xdg_wm_base::XdgWmBase, surface: xdg_surface::XdgSurface, toplevel: xdg_toplevel::XdgToplevel },
}

impl Role {
    fn destroy(&self) {
        match self {
            Role::Layer(layer) => layer.destroy(),
            Role::Window { shell, surface, toplevel } => {
                toplevel.destroy();
                surface.destroy();
                shell.destroy();
            }
        }
    }
}

/// The pointer image, for compositors that do not draw one by its name.
struct PointerImage {
    surface: wl_surface::WlSurface,
    hotspot: (i32, i32),
    /// Its pixels, which the compositor reads as long as it shows them.
    _theme: wayland_cursor::CursorTheme,
}

impl PointerImage {
    fn load(connection: &Connection, compositor: &wl_compositor::WlCompositor, shm: &wl_shm::WlShm, queue: &QueueHandle<State>) -> Option<Self> {
        let mut theme = wayland_cursor::CursorTheme::load(connection, shm.clone(), 24).ok()?;
        let cursor = ["default", "left_ptr"].into_iter().find_map(|name| theme.get_cursor(name).map(|cursor| cursor[0].clone()))?;
        let ((width, height), hotspot) = (cursor.dimensions(), cursor.hotspot());
        let surface = compositor.create_surface(queue, PointerSurface);
        surface.attach(Some(&cursor), 0, 0);
        surface.damage_buffer(0, 0, width as i32, height as i32);
        surface.commit();
        Some(Self { surface, hotspot: (hotspot.0 as i32, hotspot.1 as i32), _theme: theme })
    }
}

/// Marks the surface of the pointer image, whose events say nothing about the panel.
struct PointerSurface;

impl Dispatch<wl_surface::WlSurface, PointerSurface> for State {
    fn event(_: &mut Self, _: &wl_surface::WlSurface, _: wl_surface::Event, _: &PointerSurface, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for State {
    fn event(_: &mut Self, shell: &xdg_wm_base::XdgWmBase, event: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            shell.pong(serial);
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for State {
    fn event(state: &mut Self, _: &xdg_toplevel::XdgToplevel, event: xdg_toplevel::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            // Zero leaves the size to the window. A fullscreen one is told its size.
            xdg_toplevel::Event::Configure { width, height, .. } if width > 0 && height > 0 => state.offered = Some((width as u32, height as u32)),
            xdg_toplevel::Event::Close => state.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for State {
    fn event(state: &mut Self, surface: &xdg_surface::XdgSurface, event: xdg_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
            let size = state.offered.take().or(state.size).unwrap_or((1280, 720));
            if state.size != Some(size) {
                state.size = Some(size);
                state.resized = true;
            }
        }
    }
}
delegate_noop!(State: wp_viewporter::WpViewporter);
delegate_noop!(State: wp_viewport::WpViewport);
delegate_noop!(State: wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1);
delegate_noop!(State: wp_cursor_shape_manager_v1::WpCursorShapeManagerV1);
delegate_noop!(State: wp_cursor_shape_device_v1::WpCursorShapeDeviceV1);
delegate_noop!(State: zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1);
delegate_noop!(State: ignore zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1);

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, ()> for State {
    fn event(state: &mut Self, layer: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, event: zwlr_layer_surface_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, width, height } => {
                layer.ack_configure(serial);
                if width > 0 && height > 0 {
                    state.size = Some((width, height));
                    state.resized = true;
                }
            }
            zwlr_layer_surface_v1::Event::Closed => state.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for State {
    fn event(state: &mut Self, _: &wl_surface::WlSurface, event: wl_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_surface::Event::PreferredBufferScale { factor } = event
            && !state.fractional
            && factor > 0
        {
            state.scale = factor as u32 * 120;
            state.resized = true;
        }
    }
}

impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, ()> for State {
    fn event(state: &mut Self, _: &wp_fractional_scale_v1::WpFractionalScaleV1, event: wp_fractional_scale_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event
            && scale > 0
            && scale != state.scale
        {
            state.scale = scale;
            state.resized = true;
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn event(state: &mut Self, _: &wl_callback::WlCallback, _: wl_callback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        state.waiting = false;
    }
}

impl Dispatch<wl_buffer::WlBuffer, usize> for State {
    fn event(state: &mut Self, _: &wl_buffer::WlBuffer, event: wl_buffer::Event, id: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = event
            && let Some(buffer) = state.buffers.iter_mut().find(|buffer| buffer.id == *id)
        {
            buffer.busy = false;
        }
    }
}

impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(state: &mut Self, output: &wl_output::WlOutput, event: wl_output::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_output::Event::Name { name } = event
            && let Some(entry) = state.outputs.iter_mut().find(|(other, _)| other == output)
        {
            entry.1 = name;
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(state: &mut Self, seat: &wl_seat::WlSeat, event: wl_seat::Event, _: &(), _: &Connection, queue: &QueueHandle<Self>) {
        let wl_seat::Event::Capabilities { capabilities: WEnum::Value(capabilities) } = event else { return };
        if capabilities.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
            let pointer = seat.get_pointer(queue, ());
            state.cursor = state.cursor_shapes.as_ref().map(|shapes| shapes.get_pointer(&pointer, queue, ()));
            state.pointer = Some(pointer);
        }
        if capabilities.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none() {
            state.keyboard = Some(seat.get_keyboard(queue, ()));
        }
        if capabilities.contains(wl_seat::Capability::Touch) && state.touch.is_none() {
            state.touch = Some(seat.get_touch(queue, ()));
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(state: &mut Self, pointer: &wl_pointer::WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let vertical = WEnum::Value(wl_pointer::Axis::VerticalScroll);
        match event {
            wl_pointer::Event::Enter { serial, surface_x, surface_y, .. } => {
                // A game may have hidden the pointer; over the panel it shows.
                if let Some(cursor) = &state.cursor {
                    cursor.set_shape(serial, wp_cursor_shape_device_v1::Shape::Default);
                } else if let Some(image) = &state.pointer_image {
                    pointer.set_cursor(serial, Some(&image.surface), image.hotspot.0, image.hotspot.1);
                }
                state.at = (surface_x as f32, surface_y as f32);
                move_to(&mut state.inputs, state.at);
            }
            wl_pointer::Event::Leave { .. } => state.inputs.push(Input::PointerLeave),
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                state.at = (surface_x as f32, surface_y as f32);
                move_to(&mut state.inputs, state.at);
            }
            wl_pointer::Event::Button { button: MAIN_BUTTON, state: WEnum::Value(pressed), .. } => {
                let (x, y) = state.at;
                state.inputs.push(match pressed {
                    wl_pointer::ButtonState::Pressed => Input::Press { x, y },
                    _ => Input::Release { x, y },
                });
            }
            wl_pointer::Event::Axis { axis, value, .. } if axis == vertical => {
                state.wheel.distance += value;
                // Before version 5 there are no frames to wait for.
                if pointer.version() < 5 {
                    state.pointer_frame();
                }
            }
            wl_pointer::Event::AxisDiscrete { axis, discrete } if axis == vertical => state.wheel.counted += discrete as f64 * 120.0,
            wl_pointer::Event::AxisValue120 { axis, value120 } if axis == vertical => state.wheel.counted += value120 as f64,
            wl_pointer::Event::Frame => state.pointer_frame(),
            _ => {}
        }
    }
}

impl Dispatch<wl_touch::WlTouch, ()> for State {
    fn event(state: &mut Self, _: &wl_touch::WlTouch, event: wl_touch::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_touch::Event::Down { id, x, y, .. } if state.finger.is_none() => {
                state.finger = Some(id);
                state.at = (x as f32, y as f32);
                state.inputs.extend([Input::PointerMove { x: state.at.0, y: state.at.1 }, Input::Press { x: state.at.0, y: state.at.1 }]);
            }
            wl_touch::Event::Motion { id, x, y, .. } if state.finger == Some(id) => {
                state.at = (x as f32, y as f32);
                move_to(&mut state.inputs, state.at);
            }
            wl_touch::Event::Up { id, .. } if state.finger == Some(id) => {
                state.finger = None;
                state.inputs.extend([Input::Release { x: state.at.0, y: state.at.1 }, Input::PointerLeave]);
            }
            wl_touch::Event::Cancel if state.finger.take().is_some() => state.inputs.push(Input::PointerLeave),
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(state: &mut Self, _: &wl_keyboard::WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let keys = &mut state.keys;
        match event {
            wl_keyboard::Event::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } => {
                let keymap = unsafe { xkb::Keymap::new_from_fd(&keys.context, fd, size as usize, xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS) };
                keys.state = keymap.ok().flatten().map(|keymap| xkb::State::new(&keymap));
            }
            wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
                if let Some(xkb) = &mut keys.state {
                    xkb.update_mask(mods_depressed, mods_latched, mods_locked, 0, 0, group);
                }
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => keys.repeat = (rate, delay),
            wl_keyboard::Event::Leave { .. } => {
                keys.held = None;
                state.closed |= state.window;
            }
            wl_keyboard::Event::Key { key, state: WEnum::Value(wl_keyboard::KeyState::Released), .. } => {
                if keys.held.as_ref().is_some_and(|(held, ..)| *held == key) {
                    keys.held = None;
                }
            }
            wl_keyboard::Event::Key { key, state: WEnum::Value(wl_keyboard::KeyState::Pressed), .. } => {
                let Some(xkb) = &keys.state else { return };
                let Some(press) = key_press(xkb, key) else { return };
                let repeats = keys.repeat.0 > 0 && xkb.get_keymap().key_repeats(xkb::Keycode::new(key + 8));
                keys.held = repeats.then(|| (key, press.clone(), Instant::now() + Duration::from_millis(keys.repeat.1.max(0) as u64)));
                state.inputs.push(Input::Key(press));
            }
            _ => {}
        }
    }
}

pub struct Wayland {
    connection: Connection,
    queue: EventQueue<State>,
    state: State,
    surface: wl_surface::WlSurface,
    role: Role,
    shm: wl_shm::WlShm,
    /// Sets the logical size of the surface, when the scale is a fraction.
    viewport: Option<wp_viewport::WpViewport>,
    seat: Option<wl_seat::WlSeat>,
    inhibit: Option<zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1>,
    /// Held while the compositor's own shortcuts are off.
    inhibitor: Option<zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1>,
    /// Buffers made so far, for their ids.
    made: usize,
    /// The buffer of the last frame.
    shown: Option<usize>,
}

impl Wayland {
    pub fn open(options: &Options) -> Result<Self, String> {
        let connection = Connection::connect_to_env().map_err(|e| format!("cannot reach a Wayland compositor: {e}"))?;
        let (globals, mut queue) = registry_queue_init::<State>(&connection).map_err(|e| format!("cannot list what the compositor offers: {e}"))?;
        let handle = queue.handle();
        let missing = |what: &str| format!("the compositor does not offer {what}, which the panel needs");
        let compositor: wl_compositor::WlCompositor = globals.bind(&handle, 4..=6, ()).map_err(|_| missing("wl_compositor version 4"))?;
        let shm: wl_shm::WlShm = globals.bind(&handle, 1..=1, ()).map_err(|_| missing("wl_shm"))?;
        let seat: Option<wl_seat::WlSeat> = globals.bind(&handle, 1..=8, ()).ok();
        let viewporter: Option<wp_viewporter::WpViewporter> = globals.bind(&handle, 1..=1, ()).ok();
        let scales: Option<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1> = globals.bind(&handle, 1..=1, ()).ok();
        let fractional = viewporter.is_some() && scales.is_some();

        let mut state = State {
            size: None,
            offered: None,
            window: false,
            resized: false,
            closed: false,
            scale: 120,
            fractional,
            inputs: Vec::new(),
            waiting: false,
            buffers: Vec::new(),
            pointer: None,
            keyboard: None,
            touch: None,
            cursor_shapes: globals.bind(&handle, 1..=1, ()).ok(),
            cursor: None,
            pointer_image: None,
            at: (0.0, 0.0),
            wheel: Wheel::default(),
            finger: None,
            keys: Keys { context: xkb::Context::new(xkb::CONTEXT_NO_FLAGS), state: None, repeat: (0, 0), held: None },
            outputs: Vec::new(),
        };

        let output = match &options.output {
            None => None,
            Some(wanted) => {
                let outputs = globals.contents().clone_list().into_iter().filter(|global| global.interface == wl_output::WlOutput::interface().name && global.version >= 4);
                state.outputs = outputs.map(|global| (globals.registry().bind(global.name, 4, &handle, ()), String::new())).collect();
                queue.roundtrip(&mut state).map_err(|e| format!("the Wayland connection failed: {e}"))?;
                let found = state.outputs.iter().find(|(_, name)| name == wanted).map(|(output, _)| output.clone());
                Some(found.ok_or_else(|| format!("there is no output named {wanted}"))?)
            }
        };

        if state.cursor_shapes.is_none() {
            state.pointer_image = PointerImage::load(&connection, &compositor, &shm, &handle);
        }
        let surface = compositor.create_surface(&handle, ());
        let role = match globals.bind::<zwlr_layer_shell_v1::ZwlrLayerShellV1, _, _>(&handle, 1..=4, ()) {
            Ok(shell) => {
                let layer = shell.get_layer_surface(&surface, output.as_ref(), zwlr_layer_shell_v1::Layer::Overlay, "renver".to_string(), &handle, ());
                // All four edges: the surface covers the output, bars included.
                layer.set_anchor(zwlr_layer_surface_v1::Anchor::all());
                layer.set_exclusive_zone(-1);
                layer.set_keyboard_interactivity(match options.no_keyboard {
                    true => zwlr_layer_surface_v1::KeyboardInteractivity::None,
                    false => zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive,
                });
                Role::Layer(layer)
            }
            Err(_) => {
                let shell: xdg_wm_base::XdgWmBase = globals.bind(&handle, 1..=6, ()).map_err(|_| missing("a way to show windows"))?;
                let window = shell.get_xdg_surface(&surface, &handle, ());
                let toplevel = window.get_toplevel(&handle, ());
                toplevel.set_title("Renver".to_string());
                toplevel.set_app_id("renver".to_string());
                toplevel.set_maximized();
                state.window = true;
                Role::Window { shell, surface: window, toplevel }
            }
        };
        let viewport = match (&viewporter, &scales) {
            (Some(viewporter), Some(scales)) => {
                scales.get_fractional_scale(&surface, &handle, ());
                Some(viewporter.get_viewport(&surface, &handle, ()))
            }
            _ => None,
        };
        // The compositor answers this empty commit with the size to draw at.
        surface.commit();
        let inhibit = globals.bind(&handle, 1..=1, ()).ok();
        Ok(Self { connection, queue, state, surface, role, shm, viewport, seat, inhibit, inhibitor: None, made: 0, shown: None })
    }

    /// Turns the compositor's own shortcuts off or back on for the panel.
    fn hold_shortcuts(&mut self, hold: bool) {
        match (hold, self.inhibitor.take()) {
            (true, None) => {
                if let (Some(inhibit), Some(seat)) = (&self.inhibit, &self.seat) {
                    self.inhibitor = Some(inhibit.inhibit_shortcuts(&self.surface, seat, &self.queue.handle(), ()));
                }
            }
            (true, held) => self.inhibitor = held,
            (false, Some(held)) => held.destroy(),
            (false, None) => {}
        }
    }

    /// Has the app draw a frame and hands it to the compositor. False when
    /// every buffer is still with the compositor.
    fn draw(&mut self, app: &mut dyn App) -> Result<bool, String> {
        let Some((width, height)) = self.state.size else { return Ok(false) };
        let handle = self.queue.handle();
        let scale = self.state.scale;
        let (buffer_width, buffer_height) = (scaled(width, scale), scaled(height, scale));
        let buffers = &mut self.state.buffers;
        buffers.retain(|buffer| (buffer.width, buffer.height) == (buffer_width, buffer_height));
        let index = match buffers.iter().position(|buffer| !buffer.busy) {
            Some(index) => index,
            None if buffers.len() >= MAX_BUFFERS => return Ok(false),
            None => {
                self.made += 1;
                buffers.push(Buffer::new(self.made, buffer_width, buffer_height, &self.shm, &handle)?);
                buffers.len() - 1
            }
        };
        let buffer = &mut buffers[index];
        let pixels = unsafe { std::slice::from_raw_parts_mut(buffer.pixels, buffer_width * buffer_height) };
        let damage = app.draw(&mut Frame { pixels, width: buffer_width, height: buffer_height, scale: scale as f32 / 120.0 });
        buffer.busy = true;
        self.surface.attach(Some(&buffer.buffer), 0, 0);
        match damage {
            // Only a buffer that held the last frame differs from this one
            // by the damage alone.
            Some(damage) if self.shown == Some(buffer.id) => self.surface.damage_buffer(damage.x, damage.y, damage.width, damage.height),
            _ => self.surface.damage_buffer(0, 0, i32::MAX, i32::MAX),
        }
        self.shown = Some(buffer.id);
        match &self.viewport {
            Some(viewport) => viewport.set_destination(width as i32, height as i32),
            None => self.surface.set_buffer_scale((scale / 120) as i32),
        }
        self.surface.frame(&handle, ());
        self.state.waiting = true;
        self.surface.commit();
        Ok(true)
    }

    fn run_until_closed(&mut self, app: &mut dyn App) -> Result<(), String> {
        fn broken(error: impl std::fmt::Display) -> String {
            format!("the Wayland connection failed: {error}")
        }
        // Something the app watches became readable.
        let mut woken = false;
        // The picture on screen is out of date.
        let mut stale = false;
        loop {
            self.queue.dispatch_pending(&mut self.state).map_err(broken)?;
            if self.state.closed {
                return Ok(());
            }
            let mut flow = Flow::Idle;
            if std::mem::take(&mut self.state.resized)
                && let Some((width, height)) = self.state.size
            {
                app.resize(width as f32, height as f32);
                flow = Flow::Redraw;
            }
            let now = Instant::now();
            let rate = self.state.keys.repeat.0.max(1) as u64;
            if let Some((_, press, at)) = &mut self.state.keys.held
                && *at <= now
            {
                *at = now + Duration::from_millis(1000 / rate);
                self.state.inputs.push(Input::Key(press.clone()));
            }
            for input in std::mem::take(&mut self.state.inputs) {
                flow = flow.max(app.input(input));
            }
            if std::mem::take(&mut woken) || app.deadline().is_some_and(|at| at <= now) {
                flow = flow.max(app.wake());
            }
            if flow == Flow::Close {
                return Ok(());
            }
            stale |= flow == Flow::Redraw;
            self.hold_shortcuts(app.wants_all_keys());
            if stale && !self.state.waiting && self.draw(app)? {
                stale = false;
            }
            self.connection.flush().map_err(broken)?;

            // Sleep until the compositor, the app or a timer has something.
            let Some(reading) = self.queue.prepare_read() else { continue };
            let wanted = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            let mut watched = vec![wanted(reading.connection_fd().as_raw_fd())];
            watched.extend(app.wake_fds().into_iter().map(wanted));
            let next = [app.deadline(), self.state.keys.held.as_ref().map(|(.., at)| *at)].into_iter().flatten().min();
            let timeout = next.map_or(-1, |at| at.saturating_duration_since(Instant::now()).as_millis().min(60_000) as i32 + 1);
            if unsafe { libc::poll(watched.as_mut_ptr(), watched.len() as libc::nfds_t, timeout) } < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::Interrupted {
                    return Err(broken(error));
                }
                continue;
            }
            woken = watched[1..].iter().any(|fd| fd.revents != 0);
            if watched[0].revents != 0 {
                match reading.read() {
                    Ok(_) => {}
                    Err(wayland_client::backend::WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(broken(error)),
                }
            }
        }
    }
}

impl Backend for Wayland {
    fn run(mut self: Box<Self>, app: &mut dyn App) -> Result<(), String> {
        let outcome = self.run_until_closed(app);
        // The panel leaves the screen now, not when the process ends.
        self.hold_shortcuts(false);
        self.state.buffers.clear();
        self.role.destroy();
        self.surface.destroy();
        let _ = self.connection.flush();
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Linux input codes.
    const ESC: u32 = 1;
    const TAB: u32 = 15;
    const ENTER: u32 = 28;
    const LEFT_CTRL: u32 = 29;
    const LEFT_SHIFT: u32 = 42;
    const Z: u32 = 44;
    const LEFT_ALT: u32 = 56;
    const F10: u32 = 68;
    const LEFT: u32 = 105;

    fn us_keyboard() -> xkb::State {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = xkb::Keymap::new_from_names(&context, "", "", "us", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS).expect("the us layout is installed");
        xkb::State::new(&keymap)
    }

    fn hold(state: &mut xkb::State, code: u32) {
        state.update_key(xkb::Keycode::new(code + 8), xkb::KeyDirection::Down);
    }

    #[test]
    fn keys_keep_their_plain_name_under_modifiers() {
        let mut state = us_keyboard();
        let none = Mods::default();
        assert_eq!(key_press(&state, Z), Some(KeyPress { key: Key::Other, mods: none, name: "z".to_string() }));
        assert_eq!(key_press(&state, ESC).unwrap().key, Key::Escape);
        assert_eq!(key_press(&state, ENTER).unwrap().key, Key::Enter);
        assert_eq!(key_press(&state, LEFT).unwrap().key, Key::Left);
        assert_eq!(key_press(&state, TAB).unwrap().key, Key::Tab);
        assert_eq!(key_press(&state, LEFT_ALT), None, "a modifier alone is not a key press");

        hold(&mut state, LEFT_ALT);
        let alt = Mods { alt: true, ..none };
        assert_eq!(key_press(&state, Z), Some(KeyPress { key: Key::Other, mods: alt, name: "z".to_string() }));
        assert_eq!(key_press(&state, F10), Some(KeyPress { key: Key::Other, mods: alt, name: "F10".to_string() }));

        hold(&mut state, LEFT_SHIFT);
        hold(&mut state, LEFT_CTRL);
        let all = Mods { ctrl: true, shift: true, ..alt };
        assert_eq!(key_press(&state, Z), Some(KeyPress { key: Key::Other, mods: all, name: "z".to_string() }), "not Z: shift is in the modifiers");
        assert_eq!(key_press(&state, TAB).unwrap().key, Key::BackTab);
        assert_eq!(key_press(&state, TAB).unwrap().name, "Tab");
    }

    #[test]
    fn the_wheel_counts_notches_and_adds_up_touchpad_distance() {
        let mut wheel = Wheel::default();
        // One notch towards the user, as a wheel reports it.
        (wheel.counted, wheel.distance) = (120.0, 15.0);
        assert_eq!(wheel.frame(), -1);
        // A high-resolution wheel sends a notch in parts.
        for expected in [0, 0, 0, 1] {
            wheel.counted = -30.0;
            assert_eq!(wheel.frame(), expected);
        }
        // A touchpad sends distance only.
        for expected in [0, 0, -1] {
            wheel.distance = 5.0;
            assert_eq!(wheel.frame(), expected);
        }
        assert_eq!(wheel.frame(), 0);
    }

    #[test]
    fn of_movements_that_wait_only_the_last_is_left() {
        let mut inputs = Vec::new();
        let to = |x: f32| Input::PointerMove { x, y: 5.0 };
        (1..=3).for_each(|x| move_to(&mut inputs, (x as f32, 5.0)));
        assert_eq!(inputs, [to(3.0)]);
        // A press stays between the movements before and after it.
        inputs.push(Input::Press { x: 3.0, y: 5.0 });
        (4..=6).for_each(|x| move_to(&mut inputs, (x as f32, 5.0)));
        assert_eq!(inputs, [to(3.0), Input::Press { x: 3.0, y: 5.0 }, to(6.0)]);
    }

    #[test]
    fn buffer_sizes_follow_the_scale() {
        assert_eq!(scaled(1920, 120), 1920);
        assert_eq!(scaled(1920, 240), 3840);
        assert_eq!(scaled(1280, 180), 1920);
        // Halves round up, as the fractional-scale protocol says.
        assert_eq!(scaled(1081, 150), 1351);
        assert_eq!(scaled(1, 60), 1);
    }
}
