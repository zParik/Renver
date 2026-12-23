//! Raw FFmpeg bindings, plus the few macros bindgen cannot translate.

#![allow(non_upper_case_globals, non_camel_case_types, non_snake_case, dead_code)]
#![allow(clippy::all)]

include!(concat!(env!("OUT_DIR"), "/ffmpeg.rs"));

pub const AVERROR_EOF: i32 = -0x2046_4f45;
pub const AVERROR_EAGAIN: i32 = -libc::EAGAIN;

/// First member of FFmpeg's `AVCUDADeviceContext`. Declared here so the build
/// does not need the CUDA headers.
#[repr(C)]
pub struct AVCUDADeviceContext {
    pub cuda_ctx: *mut std::ffi::c_void,
}

/// Hands every packet that the encoder `context` has finished to `sink`.
/// `what` starts the error message.
///
/// # Safety
/// `context` is an opened encoder and `packet` an allocated packet.
pub unsafe fn drain(context: *mut AVCodecContext, packet: *mut AVPacket, what: &str, mut sink: impl FnMut(&AVPacket, &[u8])) -> Result<(), String> {
    loop {
        // SAFETY: the caller vouches for both pointers. The data is only read
        // while the packet holds it.
        unsafe {
            let code = avcodec_receive_packet(context, packet);
            if code == AVERROR_EAGAIN || code == AVERROR_EOF {
                return Ok(());
            }
            check(code, what)?;
            sink(&*packet, std::slice::from_raw_parts((*packet).data, (*packet).size as usize));
            av_packet_unref(packet);
        }
    }
}

/// Turns a negative FFmpeg return code into an error message.
pub fn check(code: i32, what: &str) -> Result<i32, String> {
    if code >= 0 {
        return Ok(code);
    }
    let mut buf = [0 as std::ffi::c_char; 128];
    // SAFETY: the buffer is valid for its whole length and FFmpeg terminates it.
    let text = unsafe {
        av_strerror(code, buf.as_mut_ptr(), buf.len());
        std::ffi::CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
    };
    Err(format!("{what}: {text}"))
}
