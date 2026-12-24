//! Graphics buffers from libgbm: the memory a compositor copies one window
//! into. The library is loaded at run time, so a system without it still
//! starts and records the whole screen.

use std::ffi::c_void;
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::rc::Rc;

use libloading::Library;

type Handle = *mut c_void;

/// `GBM_BO_USE_RENDERING` from `gbm.h`.
const USE_RENDERING: u32 = 1 << 2;

struct Functions {
    create_device: unsafe extern "C" fn(i32) -> Handle,
    destroy_device: unsafe extern "C" fn(Handle),
    create: unsafe extern "C" fn(Handle, u32, u32, u32, u32) -> Handle,
    create_with_modifiers: unsafe extern "C" fn(Handle, u32, u32, u32, *const u64, u32) -> Handle,
    destroy: unsafe extern "C" fn(Handle),
    fd: unsafe extern "C" fn(Handle) -> i32,
    stride: unsafe extern "C" fn(Handle) -> u32,
    offset: unsafe extern "C" fn(Handle, i32) -> u32,
    modifier: unsafe extern "C" fn(Handle) -> u64,
    plane_count: unsafe extern "C" fn(Handle) -> i32,
    planes_of: unsafe extern "C" fn(Handle, u32, u64) -> i32,
    _library: Library,
}

/// The loaded library.
#[derive(Clone)]
pub struct Gbm(Rc<Functions>);

impl Gbm {
    pub fn load() -> Result<Self, String> {
        // SAFETY: libgbm has no load-time side effects, and each symbol is
        // given the signature declared in `gbm.h`.
        unsafe {
            let library = Library::new("libgbm.so.1").map_err(|e| format!("cannot load the buffer library libgbm: {e}"))?;
            macro_rules! symbol {
                ($name:literal) => {
                    *library.get($name).map_err(|e| format!("libgbm is missing a function: {e}"))?
                };
            }
            Ok(Self(Rc::new(Functions {
                create_device: symbol!(b"gbm_create_device\0"),
                destroy_device: symbol!(b"gbm_device_destroy\0"),
                create: symbol!(b"gbm_bo_create\0"),
                create_with_modifiers: symbol!(b"gbm_bo_create_with_modifiers\0"),
                destroy: symbol!(b"gbm_bo_destroy\0"),
                fd: symbol!(b"gbm_bo_get_fd\0"),
                stride: symbol!(b"gbm_bo_get_stride\0"),
                offset: symbol!(b"gbm_bo_get_offset\0"),
                modifier: symbol!(b"gbm_bo_get_modifier\0"),
                plane_count: symbol!(b"gbm_bo_get_plane_count\0"),
                planes_of: symbol!(b"gbm_device_get_format_modifier_plane_count\0"),
                _library: library,
            })))
        }
    }

    /// Opens the graphics device with the device number `number`, which is
    /// how a compositor names the device its buffers must come from.
    pub fn device(&self, number: u64) -> Result<Device, String> {
        let nodes = std::fs::read_dir("/dev/dri").map_err(|e| format!("cannot list /dev/dri: {e}"))?;
        let is_device = |meta: &std::fs::Metadata| meta.file_type().is_char_device() && meta.rdev() == number;
        let path = nodes.flatten().map(|entry| entry.path()).find(|path| std::fs::metadata(path).is_ok_and(|meta| is_device(&meta)));
        let path = path.ok_or("the compositor's graphics device is not in /dev/dri")?;
        let node = std::fs::OpenOptions::new().read(true).write(true).open(&path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        // SAFETY: `node` is an open DRM device, and it outlives the GBM device.
        let device = unsafe { (self.0.create_device)(node.as_raw_fd()) };
        if device.is_null() {
            return Err(format!("libgbm cannot use {}", path.display()));
        }
        Ok(Device { opened: Rc::new(Opened { device, functions: self.0.clone(), _node: node }), number })
    }
}

/// An open GBM device. Every buffer holds on to the device it was made on,
/// because libgbm needs the device for as long as one of its buffers lives.
struct Opened {
    device: Handle,
    functions: Rc<Functions>,
    _node: File,
}

impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: the device is live, is destroyed once, and no buffer of it
        // is left: each one holds a reference to this value.
        unsafe { (self.functions.destroy_device)(self.device) }
    }
}

/// One graphics device that buffers are made on.
pub struct Device {
    opened: Rc<Opened>,
    number: u64,
}

impl Device {
    /// The device number this device was opened by.
    pub fn number(&self) -> u64 {
        self.number
    }

    /// Makes a buffer of one of `modifiers`, or one whose layout the driver
    /// picks when the list is empty.
    pub fn buffer(&self, width: u32, height: u32, fourcc: u32, modifiers: &[u64]) -> Result<Buffer, String> {
        let (functions, device) = (&self.opened.functions, self.opened.device);
        // AMD's driver likes layouts best that compress the picture and keep
        // more than one plane. A negative count means that it does not know.
        // SAFETY: the device is live.
        let single: Vec<u64> = modifiers.iter().copied().filter(|modifier| unsafe { (functions.planes_of)(device, fourcc, *modifier) } <= 1).collect();
        if single.is_empty() && !modifiers.is_empty() {
            return Err("the graphics driver has no buffer that can be shared".to_string());
        }
        let modifiers = single;
        // SAFETY: the device is live, `modifiers` holds as many entries as is
        // passed, and every call below gets the buffer it just made.
        unsafe {
            let buffer = if modifiers.is_empty() {
                (functions.create)(device, width, height, fourcc, USE_RENDERING)
            } else {
                (functions.create_with_modifiers)(device, width, height, fourcc, modifiers.as_ptr(), modifiers.len() as u32)
            };
            if buffer.is_null() {
                return Err(format!("the graphics driver gave no {width}x{height} buffer"));
            }
            let (fd, planes) = ((functions.fd)(buffer), (functions.plane_count)(buffer));
            let made = Buffer {
                buffer,
                device: self.opened.clone(),
                fd: (fd >= 0).then(|| OwnedFd::from_raw_fd(fd)),
                width,
                height,
                fourcc,
                modifier: (functions.modifier)(buffer),
                stride: (functions.stride)(buffer),
                offset: (functions.offset)(buffer, 0),
            };
            if made.fd.is_none() || planes != 1 {
                return Err("the graphics driver gave a buffer that cannot be shared".to_string());
            }
            Ok(made)
        }
    }
}

/// One buffer with a single plane, and its DMA-BUF descriptor.
pub struct Buffer {
    buffer: Handle,
    device: Rc<Opened>,
    fd: Option<OwnedFd>,
    pub width: u32,
    pub height: u32,
    pub fourcc: u32,
    pub modifier: u64,
    pub stride: u32,
    pub offset: u32,
}

impl Buffer {
    pub fn fd(&self) -> &OwnedFd {
        self.fd.as_ref().expect("a buffer is only handed out with its descriptor")
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: the buffer is live and is destroyed once, before its device.
        unsafe { (self.device.functions.destroy)(self.buffer) }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::MetadataExt;

    use super::*;

    /// Tries every graphics device of this computer, if it has one.
    #[test]
    fn a_buffer_has_one_plane_whatever_is_offered() {
        const XR24: u32 = u32::from_le_bytes(*b"XR24");
        // Plain rows, and the layout of Intel that keeps a second plane.
        const PLAIN: u64 = 0;
        const COMPRESSED: u64 = 1 << 56 | 4;
        let Ok(gbm) = Gbm::load() else { return };
        for node in std::fs::read_dir("/dev/dri").into_iter().flatten().flatten().filter(|node| node.file_name().to_string_lossy().starts_with("renderD")) {
            let Ok(device) = gbm.device(node.metadata().unwrap().rdev()) else { continue };
            let made = device.buffer(640, 360, XR24, &[COMPRESSED, PLAIN]);
            eprintln!("{:?}: {:?}", node.path(), made.as_ref().map(|buffer| buffer.modifier));
            if device.buffer(640, 360, XR24, &[PLAIN]).is_ok() {
                assert_eq!(made.map(|buffer| buffer.modifier), Ok(PLAIN), "{:?}", node.path());
            }
        }
    }
}
