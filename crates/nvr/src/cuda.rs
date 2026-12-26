//! The few CUDA driver calls needed to give an OpenGL texture to the encoder,
//! or to copy it into an encoder frame. The library is loaded at run time so the program still starts on
//! machines without an NVIDIA driver.

use std::ffi::{OsStr, c_void};

use libloading::Library;

type Handle = *mut c_void;

const REGISTER_READ_ONLY: u32 = 1;
/// What NVENC asks of an array that it reads pictures from.
const REGISTER_SURFACE: u32 = 4;
const MEMORY_TYPE_DEVICE: u32 = 2;
const MEMORY_TYPE_ARRAY: u32 = 3;

/// Mirrors `CUDA_MEMCPY2D` from `cuda.h`.
#[repr(C)]
struct Memcpy2D {
    src_x_in_bytes: usize,
    src_y: usize,
    src_memory_type: u32,
    src_host: *const c_void,
    src_device: u64,
    src_array: Handle,
    src_pitch: usize,
    dst_x_in_bytes: usize,
    dst_y: usize,
    dst_memory_type: u32,
    dst_host: *mut c_void,
    dst_device: u64,
    dst_array: Handle,
    dst_pitch: usize,
    width_in_bytes: usize,
    height: usize,
}

/// The setting of CUDA that keeps a program from raising the performance state
/// of the card. NVIDIA's driver knows it from version 580 on.
const NO_BOOST: &str = "CUDA_DISABLE_PERF_BOOST";

/// What `NO_BOOST` is to be set to, given what it holds `now`. A value that
/// the user chose stays.
fn no_boost(now: Option<&OsStr>) -> Option<&'static str> {
    now.is_none().then_some("1")
}

/// Leaves the performance state of the card to the driver while Renver
/// records. By itself CUDA holds the card in its highest state for as long as
/// a program uses it. A game at the power limit of the card then loses what
/// the faster memory takes: the driver had slowed the memory down to have more
/// power for drawing.
///
/// Only the daemon needs this. Of the programs it starts, the one that uses
/// CUDA is the `ffmpeg` that makes small copies with the card, and that one
/// starts without the setting: it works as fast as it can while no game runs.
///
/// # Safety
/// No other thread runs yet. Changing the environment beside a thread that
/// reads it is not safe.
pub unsafe fn keep_performance_state() {
    if let Some(value) = no_boost(std::env::var_os(NO_BOOST).as_deref()) {
        // SAFETY: the caller vouches that this is the only thread.
        unsafe { std::env::set_var(NO_BOOST, value) };
        crate::compress::keep_from_tools(NO_BOOST);
    }
}

pub struct Cuda {
    _library: Library,
    push: unsafe extern "C" fn(Handle) -> i32,
    pop: unsafe extern "C" fn(*mut Handle) -> i32,
    register_image: unsafe extern "C" fn(*mut Handle, u32, u32, u32) -> i32,
    unregister: unsafe extern "C" fn(Handle) -> i32,
    map: unsafe extern "C" fn(u32, *mut Handle, Handle) -> i32,
    unmap: unsafe extern "C" fn(u32, *mut Handle, Handle) -> i32,
    mapped_array: unsafe extern "C" fn(*mut Handle, Handle, u32, u32) -> i32,
    memcpy_2d: unsafe extern "C" fn(*const Memcpy2D) -> i32,
}

fn check(code: i32, what: &str) -> Result<(), String> {
    if code == 0 {
        Ok(())
    } else {
        Err(format!("{what} failed (CUDA error {code})"))
    }
}

impl Cuda {
    pub fn load() -> Result<Self, String> {
        // SAFETY: libcuda has no load-time side effects, and each symbol is
        // given the signature documented in `cuda.h` / `cudaGL.h`.
        unsafe {
            let library = Library::new("libcuda.so.1").map_err(|e| format!("cannot load the NVIDIA CUDA library: {e}"))?;
            macro_rules! symbol {
                ($name:literal) => {
                    *library.get($name).map_err(|e| format!("CUDA library is missing a function: {e}"))?
                };
            }
            Ok(Self {
                push: symbol!(b"cuCtxPushCurrent_v2\0"),
                pop: symbol!(b"cuCtxPopCurrent_v2\0"),
                register_image: symbol!(b"cuGraphicsGLRegisterImage\0"),
                unregister: symbol!(b"cuGraphicsUnregisterResource\0"),
                map: symbol!(b"cuGraphicsMapResources\0"),
                unmap: symbol!(b"cuGraphicsUnmapResources\0"),
                mapped_array: symbol!(b"cuGraphicsSubResourceGetMappedArray\0"),
                memcpy_2d: symbol!(b"cuMemcpy2D_v2\0"),
                _library: library,
            })
        }
    }

    /// Registers an OpenGL 2D texture for reading. The OpenGL context that owns
    /// the texture must be current on the calling thread.
    pub fn register_texture(&self, context: Handle, texture: u32, gl_target: u32) -> Result<Handle, String> {
        let mut resource = std::ptr::null_mut();
        // SAFETY: `context` is a live CUDA context and `resource` is a valid out pointer.
        unsafe {
            check((self.push)(context), "cuCtxPushCurrent")?;
            let code = (self.register_image)(&mut resource, texture, gl_target, REGISTER_READ_ONLY);
            (self.pop)(&mut std::ptr::null_mut());
            check(code, "cuGraphicsGLRegisterImage")?;
        }
        Ok(resource)
    }

    pub fn unregister_texture(&self, context: Handle, resource: Handle) {
        // SAFETY: `resource` came from `register_texture` and is released once.
        unsafe {
            if (self.push)(context) == 0 {
                (self.unregister)(resource);
                (self.pop)(&mut std::ptr::null_mut());
            }
        }
    }

    /// Registers an OpenGL 2D texture and keeps it mapped, so that the encoder
    /// can read every picture from it without a copy. Returns the resource
    /// and the array that CUDA sees the texture as. The OpenGL context that
    /// owns the texture must be current on the calling thread, and everything
    /// drawn into the texture has to be finished before the array is read.
    pub fn hold_texture(&self, context: Handle, texture: u32, gl_target: u32) -> Result<(Handle, Handle), String> {
        let mut resource = std::ptr::null_mut();
        let mut array = std::ptr::null_mut();
        // SAFETY: `context` is a live CUDA context, and both are valid out
        // pointers. What was registered is released again on an error.
        unsafe {
            check((self.push)(context), "cuCtxPushCurrent")?;
            let result = (|| {
                check((self.register_image)(&mut resource, texture, gl_target, REGISTER_SURFACE), "cuGraphicsGLRegisterImage")?;
                let mut held = check((self.map)(1, &mut resource, std::ptr::null_mut()), "cuGraphicsMapResources");
                if held.is_ok() {
                    held = check((self.mapped_array)(&mut array, resource, 0, 0), "cuGraphicsSubResourceGetMappedArray");
                    if held.is_err() {
                        (self.unmap)(1, &mut resource, std::ptr::null_mut());
                    }
                }
                if held.is_err() {
                    (self.unregister)(resource);
                }
                held
            })();
            (self.pop)(&mut std::ptr::null_mut());
            result?;
        }
        Ok((resource, array))
    }

    /// Lets go of a texture from `hold_texture`.
    pub fn release_texture(&self, context: Handle, resource: Handle) {
        let mut resource = resource;
        // SAFETY: `resource` came from `hold_texture` and is released once.
        unsafe {
            if (self.push)(context) == 0 {
                (self.unmap)(1, &mut resource, std::ptr::null_mut());
                (self.unregister)(resource);
                (self.pop)(&mut std::ptr::null_mut());
            }
        }
    }

    /// Copies a registered texture into device memory at `dst`.
    pub fn copy_texture(&self, context: Handle, resource: Handle, dst: u64, dst_pitch: usize, width_in_bytes: usize, height: usize) -> Result<(), String> {
        let mut resource = resource;
        // SAFETY: `resource` is registered, and the caller guarantees `dst`
        // points at `dst_pitch * height` bytes of device memory.
        unsafe {
            check((self.push)(context), "cuCtxPushCurrent")?;
            let result = (|| {
                check((self.map)(1, &mut resource, std::ptr::null_mut()), "cuGraphicsMapResources")?;
                let mut array = std::ptr::null_mut();
                let mut result = check((self.mapped_array)(&mut array, resource, 0, 0), "cuGraphicsSubResourceGetMappedArray");
                if result.is_ok() {
                    let copy = Memcpy2D {
                        src_x_in_bytes: 0,
                        src_y: 0,
                        src_memory_type: MEMORY_TYPE_ARRAY,
                        src_host: std::ptr::null(),
                        src_device: 0,
                        src_array: array,
                        src_pitch: 0,
                        dst_x_in_bytes: 0,
                        dst_y: 0,
                        dst_memory_type: MEMORY_TYPE_DEVICE,
                        dst_host: std::ptr::null_mut(),
                        dst_device: dst,
                        dst_array: std::ptr::null_mut(),
                        dst_pitch,
                        width_in_bytes,
                        height,
                    };
                    result = check((self.memcpy_2d)(&copy), "cuMemcpy2D");
                }
                (self.unmap)(1, &mut resource, std::ptr::null_mut());
                result
            })();
            (self.pop)(&mut std::ptr::null_mut());
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_performance_state_is_left_alone_unless_the_user_says_otherwise() {
        assert_eq!(no_boost(None), Some("1"));
        assert_eq!(no_boost(Some(OsStr::new("0"))), None);
        assert_eq!(no_boost(Some(OsStr::new("1"))), None);
    }
}
