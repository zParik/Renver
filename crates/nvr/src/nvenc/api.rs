//! The interface of the encoder library that comes with NVIDIA's driver. It is
//! loaded at run time, so the program still starts on machines without one.

use std::ffi::{CStr, c_void};

use libloading::Library;

/// What NVIDIA's header describes.
#[allow(non_upper_case_globals, non_camel_case_types, non_snake_case, dead_code, unused_imports)]
#[allow(clippy::all)]
pub mod sys {
    include!(concat!(env!("OUT_DIR"), "/nvenc.rs"));
    include!(concat!(env!("OUT_DIR"), "/nvenc_constants.rs"));
}

/// Whether a driver works with this program, which knows version 12.1. The
/// number has the major version from bit 4 on and the minor one below.
fn supported(driver: u32) -> Result<(), String> {
    let known = sys::NVENCAPI_MAJOR_VERSION << 4 | sys::NVENCAPI_MINOR_VERSION;
    if driver >= known { Ok(()) } else { Err("the NVIDIA driver is too old, version 530 or newer is needed".to_string()) }
}

/// Puts the failure `status` into words. `text` is what the library says.
fn explain(what: &str, status: sys::NVENCSTATUS, text: &str) -> String {
    match status {
        // GeForce cards give the second answer at the most recordings that they
        // take at a time.
        sys::NV_ENC_ERR_OUT_OF_MEMORY | sys::NV_ENC_ERR_INCOMPATIBLE_CLIENT_KEY => format!("{what}: the graphics card has no room for another recording"),
        sys::NV_ENC_ERR_NO_ENCODE_DEVICE | sys::NV_ENC_ERR_UNSUPPORTED_DEVICE => format!("{what}: this graphics card has no encoder"),
        _ if text.is_empty() => format!("{what} (NVENC error {status})"),
        _ => format!("{what}: {text} (NVENC error {status})"),
    }
}

/// The library, and the functions it has.
pub struct Api {
    pub functions: sys::NV_ENCODE_API_FUNCTION_LIST,
    _library: Library,
}

impl Api {
    pub fn load() -> Result<Self, String> {
        // SAFETY: the library has no load-time side effects, and both symbols
        // are given the signature that the header documents.
        unsafe {
            let library = Library::new("libnvidia-encode.so.1").map_err(|e| format!("cannot load NVIDIA's encoder library: {e}"))?;
            let missing = |e| format!("NVIDIA's encoder library is missing a function: {e}");
            let newest = *library.get::<unsafe extern "C" fn(*mut u32) -> sys::NVENCSTATUS>(b"NvEncodeAPIGetMaxSupportedVersion\0").map_err(missing)?;
            let create = *library.get::<unsafe extern "C" fn(*mut sys::NV_ENCODE_API_FUNCTION_LIST) -> sys::NVENCSTATUS>(b"NvEncodeAPICreateInstance\0").map_err(missing)?;
            let done = |status, what| if status == sys::NV_ENC_SUCCESS { Ok(()) } else { Err(explain(what, status, "")) };
            let mut driver = 0;
            done(newest(&mut driver), "cannot ask the NVIDIA driver for its version")?;
            supported(driver)?;
            let mut functions = sys::NV_ENCODE_API_FUNCTION_LIST { version: sys::NV_ENCODE_API_FUNCTION_LIST_VER, ..Default::default() };
            done(create(&mut functions), "cannot use NVIDIA's encoder library")?;
            Ok(Self { functions, _library: library })
        }
    }

    /// Turns the answer of a call about `session` into an error message that
    /// starts with `what`.
    pub fn check(&self, session: *mut c_void, status: sys::NVENCSTATUS, what: &str) -> Result<(), String> {
        if status == sys::NV_ENC_SUCCESS {
            return Ok(());
        }
        let text = match self.functions.nvEncGetLastErrorString {
            // SAFETY: the session is open, and the library ends its text.
            Some(last) if !session.is_null() => unsafe {
                let text = last(session);
                if text.is_null() { String::new() } else { CStr::from_ptr(text).to_string_lossy().trim().to_string() }
            },
            _ => String::new(),
        };
        Err(explain(what, status, &text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_those_of_the_header() {
        assert_eq!(sys::NVENCAPI_VERSION, 0x0100_000c);
        assert_eq!(sys::NV_ENC_CONFIG_VER, 0xf108_000c);
        assert_eq!(sys::NV_ENC_PIC_PARAMS_VER, 0xf106_000c);
        assert_eq!(sys::NV_ENC_CREATE_BITSTREAM_BUFFER_VER, 0x7101_000c);
    }

    #[test]
    fn identifiers_are_those_of_the_header() {
        let h264 = sys::NV_ENC_CODEC_H264_GUID;
        assert_eq!((h264.Data1, h264.Data2, h264.Data3, h264.Data4), (0x6bc8_2762, 0x4e63, 0x4ca4, [0xaa, 0x85, 0x1e, 0x50, 0xf3, 0x21, 0xf6, 0xbf]));
    }

    #[test]
    fn a_driver_before_530_is_refused_by_name() {
        assert!(supported(12 << 4 | 1).is_ok());
        assert!(supported(13 << 4 | 1).is_ok());
        assert_eq!(supported(12 << 4).unwrap_err(), "the NVIDIA driver is too old, version 530 or newer is needed");
    }

    #[test]
    fn a_failure_is_told_in_words_where_there_are_some() {
        let told = |status, text| explain("cannot start the encoder", status, text);
        assert_eq!(told(sys::NV_ENC_ERR_OUT_OF_MEMORY, ""), "cannot start the encoder: the graphics card has no room for another recording");
        // What GeForce cards say at the most recordings they take at a time.
        assert_eq!(told(sys::NV_ENC_ERR_INCOMPATIBLE_CLIENT_KEY, "key"), "cannot start the encoder: the graphics card has no room for another recording");
        assert_eq!(told(sys::NV_ENC_ERR_UNSUPPORTED_DEVICE, ""), "cannot start the encoder: this graphics card has no encoder");
        assert_eq!(told(sys::NV_ENC_ERR_INVALID_PARAM, "bad width"), "cannot start the encoder: bad width (NVENC error 8)");
        assert_eq!(told(sys::NV_ENC_ERR_INVALID_PARAM, ""), "cannot start the encoder (NVENC error 8)");
    }
}
