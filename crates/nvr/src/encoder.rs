//! Turns the composited picture into video on the graphics card: with NVENC
//! on NVIDIA, and with VA-API on AMD and Intel. The picture never leaves the
//! card's memory. NVENC has an encoder of our own, all others are FFmpeg's.

use std::collections::VecDeque;
use std::ffi::{CStr, CString, OsStr, c_void};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::card::Card;
use crate::config::Config;
use crate::cuda::Cuda;
use crate::ffi::{self, check};
use crate::gl::{Compositor, Fence, GL_TEXTURE_2D, Memory};
use crate::mux::CodecParams;
use crate::nvenc::Nvenc;
use nvr_core::log;
use nvr_core::still::Keys;

/// Seconds between keyframes. A clip can be up to this much longer than asked.
const KEYFRAME_INTERVAL_SECS: u32 = 2;
/// Pictures that may wait for the graphics card to draw them. In a game that
/// keeps the card busy, each waits behind a few of the game's own.
const WAITING: usize = 6;
/// Pictures that VA-API gets memory for. The encoder works on two at a time.
const SURFACES: i32 = WAITING as i32 + 4;
/// A card that needs longer for one picture hangs.
const DRAWN_WITHIN: Duration = Duration::from_secs(5);

/// How the picture gets to the encoder.
enum Way {
    /// CUDA copies the OpenGL texture into a frame of NVENC.
    Cuda { cuda: Cuda, context: *mut c_void, texture: *mut c_void },
    /// OpenGL draws into the frame of VA-API itself.
    Vaapi,
}

/// Whether our own encoder failed in the middle of a recording. FFmpeg then
/// encodes from there on, if it can.
static OWN_FAILED: AtomicBool = AtomicBool::new(false);

/// Has to be dropped before the compositor whose picture it encodes.
pub enum Encoder {
    /// On NVIDIA, straight with the library of the driver.
    Own(Box<Nvenc>),
    /// On AMD and Intel, and on NVIDIA when the other one does not work.
    FFmpeg(Box<FFmpeg>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Own,
    FFmpeg,
}

/// The encoders to try on NVIDIA, the best first. `setting` is what the user
/// has in `NVR_ENCODER`, and `failed` whether our own broke before.
fn order(setting: Option<&OsStr>, failed: bool) -> &'static [Kind] {
    match failed {
        _ if setting.is_some_and(|setting| setting == "ffmpeg") => &[Kind::FFmpeg],
        // An FFmpeg that is newer than the driver cannot encode at all.
        true => &[Kind::FFmpeg, Kind::Own],
        false => &[Kind::Own, Kind::FFmpeg],
    }
}

impl Encoder {
    /// An encoder for the pictures of `compositor`, which runs on `card`.
    pub fn new(config: &Config, card: &Card, compositor: &mut Compositor, fps: u32) -> Result<Self, String> {
        if !card.uses_nvenc() {
            return FFmpeg::new(config, card, compositor, fps).map(|ffmpeg| Self::FFmpeg(Box::new(ffmpeg)));
        }
        let mut told = String::new();
        for kind in order(std::env::var_os("NVR_ENCODER").as_deref(), OWN_FAILED.load(Ordering::Relaxed)) {
            let (name, started) = match kind {
                Kind::Own => ("Renver's own encoder", Nvenc::start(config, compositor, fps).map(|nvenc| Self::Own(Box::new(nvenc)))),
                Kind::FFmpeg => ("FFmpeg", FFmpeg::new(config, card, compositor, fps).map(|ffmpeg| Self::FFmpeg(Box::new(ffmpeg)))),
            };
            match started {
                Ok(encoder) => {
                    log!("{name} records");
                    if *kind == Kind::Own {
                        OWN_FAILED.store(false, Ordering::Relaxed);
                    }
                    return Ok(encoder);
                }
                Err(reason) => {
                    log!("{name} cannot start: {reason}");
                    // Ours says it in clearer words.
                    if *kind == Kind::Own || told.is_empty() {
                        told = reason;
                    }
                }
            }
        }
        Err(told)
    }

    pub fn params(&self) -> Result<CodecParams, String> {
        match self {
            Self::Own(nvenc) => nvenc.params(),
            Self::FFmpeg(ffmpeg) => ffmpeg.params(),
        }
    }

    /// Encodes what `compositor` holds as frame number `pts` and hands every
    /// finished packet to `sink`. That can be packets of earlier frames.
    /// Without a compositor the frame is spared, and only earlier ones go on.
    pub fn encode(&mut self, compositor: Option<&mut Compositor>, pts: i64, mut sink: impl FnMut(i64, bool, &[u8])) -> Result<(), String> {
        match (self, compositor) {
            (Self::FFmpeg(ffmpeg), compositor) => ffmpeg.encode(compositor, pts, sink),
            (Self::Own(nvenc), Some(compositor)) => nvenc.encode(compositor, pts, &mut sink).inspect_err(|_| OWN_FAILED.store(true, Ordering::Relaxed)),
            // The picture of the frame before may still be held back.
            (Self::Own(nvenc), None) => nvenc.go_on(&mut sink).inspect_err(|_| OWN_FAILED.store(true, Ordering::Relaxed)),
        }
    }

    /// Whether the last picture goes to the encoder only with the next call
    /// of `encode`, so that it can still be left out until then.
    pub fn holds_back(&self) -> bool {
        matches!(self, Self::Own(nvenc) if nvenc.holds_back())
    }

    /// Whether the card has drawn the picture that is held back. Waits for
    /// that no longer than `within`. True also without such a picture.
    pub fn held_back_is_drawn(&self, within: Duration) -> bool {
        match self {
            Self::Own(nvenc) => nvenc.held_back_is_drawn(within),
            Self::FFmpeg(_) => true,
        }
    }

    /// Leaves the picture that is held back out of the video. It has to be
    /// the last one that `compositor` drew.
    pub fn forget_held_back(&mut self, compositor: &Compositor) {
        if let Self::Own(nvenc) = self {
            nvenc.forget_held_back(compositor);
        }
    }
}

pub struct FFmpeg {
    context: *mut ffi::AVCodecContext,
    frames: *mut ffi::AVBufferRef,
    device: *mut ffi::AVBufferRef,
    packet: *mut ffi::AVPacket,
    /// Pictures of VA-API that are being drawn, the oldest first.
    waiting: VecDeque<(*mut ffi::AVFrame, Fence)>,
    keys: Keys,
    way: Way,
}

impl FFmpeg {
    pub fn new(config: &Config, card: &Card, compositor: &Compositor, fps: u32) -> Result<Self, String> {
        if card.uses_nvenc() {
            return Self::nvenc(config, compositor, fps);
        }
        // The small encoder of Intel's graphics leaves nearly all of them to
        // the game. Not every one has it.
        let options: &[(&CStr, &CStr)] = &[(c"low_power", c"1")];
        match Self::vaapi(config, card, compositor, fps, if card.is_intel() { options } else { &[] }) {
            Err(_) if card.is_intel() => Self::vaapi(config, card, compositor, fps, &[]),
            result => result,
        }
    }

    fn nvenc(config: &Config, compositor: &Compositor, fps: u32) -> Result<Self, String> {
        let cuda = Cuda::load()?;
        let mut encoder = Self::empty();
        // SAFETY: FFmpeg objects are created, configured and checked in the
        // order its API requires. `encoder` frees whatever exists on error.
        unsafe {
            check(
                ffi::av_hwdevice_ctx_create(&mut encoder.device, ffi::AV_HWDEVICE_TYPE_CUDA, ptr::null(), ptr::null_mut(), 0),
                "cannot open the NVIDIA GPU for encoding",
            )?;
            let device = (*encoder.device).data as *mut ffi::AVHWDeviceContext;
            let context = (*((*device).hwctx as *mut ffi::AVCUDADeviceContext)).cuda_ctx;
            // Same byte order as the GL_RGBA8 capture texture. NVENC converts
            // it to YUV on the GPU.
            encoder.make_frames(ffi::AV_PIX_FMT_CUDA, ffi::AV_PIX_FMT_RGB0, compositor.size(), 0)?;
            encoder.open("nvenc", config, compositor.size(), fps, &[(c"preset", c"p4"), (c"tune", c"hq"), (c"rc", c"vbr"), (c"forced-idr", c"1")])?;
            let texture = cuda.register_texture(context, compositor.texture(), GL_TEXTURE_2D)?;
            encoder.way = Way::Cuda { cuda, context, texture };
        }
        Ok(encoder)
    }

    fn vaapi(config: &Config, card: &Card, compositor: &Compositor, fps: u32, options: &[(&CStr, &CStr)]) -> Result<Self, String> {
        let node = card.render_node().ok_or("the graphics card has no node for encoding in /dev/dri")?;
        let node = CString::new(node.into_os_string().into_encoded_bytes()).map_err(|_| "the graphics card's node has a strange name")?;
        let mut encoder = Self::empty();
        // SAFETY: as in `nvenc`.
        unsafe {
            check(
                ffi::av_hwdevice_ctx_create(&mut encoder.device, ffi::AV_HWDEVICE_TYPE_VAAPI, node.as_ptr(), ptr::null_mut(), 0),
                "cannot open the graphics card for encoding, its VA-API driver may be missing",
            )?;
            encoder.make_frames(ffi::AV_PIX_FMT_VAAPI, ffi::AV_PIX_FMT_NV12, compositor.size(), SURFACES)?;
            encoder.open("vaapi", config, compositor.size(), fps, &[&[(c"rc_mode", c"VBR")], options].concat()).map_err(|error| {
                format!("this graphics card cannot record {} video, try another codec ({error})", config.codec)
            })?;
        }
        Ok(encoder)
    }

    fn empty() -> Self {
        Self { context: ptr::null_mut(), frames: ptr::null_mut(), device: ptr::null_mut(), packet: ptr::null_mut(), waiting: VecDeque::new(), keys: Keys::default(), way: Way::Vaapi }
    }

    /// Gets memory for `count` pictures on the card, or as it goes for 0.
    ///
    /// # Safety
    /// `device` is open and there are no frames yet.
    unsafe fn make_frames(&mut self, format: ffi::AVPixelFormat, inside: ffi::AVPixelFormat, size: (u32, u32), count: i32) -> Result<(), String> {
        // SAFETY: the caller vouches for the device, and the result is checked
        // before it is used.
        unsafe {
            self.frames = ffi::av_hwframe_ctx_alloc(self.device);
            if self.frames.is_null() {
                return Err("out of memory".to_string());
            }
            let frames = (*self.frames).data as *mut ffi::AVHWFramesContext;
            (*frames).format = format;
            (*frames).sw_format = inside;
            (*frames).width = size.0 as i32;
            (*frames).height = size.1 as i32;
            (*frames).initial_pool_size = count;
            check(ffi::av_hwframe_ctx_init(self.frames), "cannot allocate GPU frames")?;
        }
        Ok(())
    }

    /// Opens the encoder of the configured codec that `family` has.
    ///
    /// # Safety
    /// `frames` are there and the encoder is not open yet.
    unsafe fn open(&mut self, family: &str, config: &Config, size: (u32, u32), fps: u32, options: &[(&CStr, &CStr)]) -> Result<(), String> {
        let name = CString::new(format!("{}_{family}", config.codec)).unwrap();
        // SAFETY: the caller vouches for the frames, and FFmpeg's objects are
        // configured and checked in the order its API requires.
        unsafe {
            let codec = ffi::avcodec_find_encoder_by_name(name.as_ptr());
            if codec.is_null() {
                return Err(format!("this FFmpeg build has no {} encoder", name.to_string_lossy()));
            }
            self.context = ffi::avcodec_alloc_context3(codec);
            let context = self.context;
            let bit_rate = config.bitrate_mbps as i64 * 1_000_000;
            (*context).width = size.0 as i32;
            (*context).height = size.1 as i32;
            (*context).time_base = ffi::AVRational { num: 1, den: fps as i32 };
            (*context).framerate = ffi::AVRational { num: fps as i32, den: 1 };
            (*context).pix_fmt = (*((*self.frames).data as *mut ffi::AVHWFramesContext)).format;
            (*context).hw_frames_ctx = ffi::av_buffer_ref(self.frames);
            (*context).gop_size = (fps * KEYFRAME_INTERVAL_SECS) as i32;
            (*context).max_b_frames = 0;
            self.keys = Keys::new((*context).gop_size.into());
            (*context).bit_rate = bit_rate;
            (*context).rc_max_rate = bit_rate * 3 / 2;
            (*context).rc_buffer_size = (bit_rate * 2).min(i32::MAX as i64) as i32;
            // MP4 needs the stream headers up front, not inside the packets.
            (*context).flags |= ffi::AV_CODEC_FLAG_GLOBAL_HEADER as i32;
            if (*context).pix_fmt == ffi::AV_PIX_FMT_VAAPI {
                // What `Compositor::convert` writes.
                (*context).color_range = ffi::AVCOL_RANGE_MPEG;
                (*context).colorspace = ffi::AVCOL_SPC_BT709;
                (*context).color_primaries = ffi::AVCOL_PRI_BT709;
                (*context).color_trc = ffi::AVCOL_TRC_BT709;
            }
            for (key, value) in options {
                check(ffi::av_opt_set((*context).priv_data, key.as_ptr(), value.as_ptr(), 0), "cannot configure encoder")?;
            }
            check(ffi::avcodec_open2(context, codec, ptr::null_mut()), &format!("cannot start the encoder {}", name.to_string_lossy()))?;
            self.packet = ffi::av_packet_alloc();
        }
        Ok(())
    }

    pub fn params(&self) -> Result<CodecParams, String> {
        // SAFETY: `context` was opened in `new` and lives as long as `self`.
        unsafe { CodecParams::from_context(self.context) }
    }

    pub fn encode(&mut self, compositor: Option<&mut Compositor>, pts: i64, mut sink: impl FnMut(i64, bool, &[u8])) -> Result<(), String> {
        // SAFETY: the frame comes from this encoder's own pool, so its buffer
        // has the size the copy assumes. Packets are only read while valid, and
        // a frame is freed once, by `send` or here.
        unsafe {
            let Some(compositor) = compositor else { return self.send_drawn(&mut sink) };
            let mut frame = ffi::av_frame_alloc();
            let drawn = (|| {
                check(ffi::av_hwframe_get_buffer(self.frames, frame, 0), "cannot get a GPU frame")?;
                (*frame).pts = pts;
                if self.keys.is_due(pts) {
                    (*frame).pict_type = ffi::AV_PICTURE_TYPE_I;
                }
                match &self.way {
                    Way::Cuda { cuda, context, texture } => cuda.copy_texture(
                        *context,
                        *texture,
                        (*frame).data[0] as u64,
                        (*frame).linesize[0] as usize,
                        (*self.context).width as usize * 4,
                        (*self.context).height as usize,
                    ).map(|()| None),
                    // VA-API keeps the number of the surface in place of a
                    // pointer.
                    Way::Vaapi => compositor.convert((*frame).data[3] as usize, |import| with_memory(frame, import)).map(Some),
                }
            })();
            match drawn {
                Ok(None) => return self.send(frame, &mut sink),
                Ok(Some(fence)) => self.waiting.push_back((frame, fence)),
                Err(error) => {
                    ffi::av_frame_free(&mut frame);
                    return Err(error);
                }
            }
            self.send_drawn(&mut sink)
        }
    }

    /// Encodes the pictures that the graphics card has finished.
    ///
    /// # Safety
    /// As for `send`, whose frames come from `waiting`.
    unsafe fn send_drawn(&mut self, sink: &mut impl FnMut(i64, bool, &[u8])) -> Result<(), String> {
        // SAFETY: a frame in `waiting` is in no other place.
        unsafe {
            // The encoder may only start on a frame once all of it is drawn.
            while let Some((_, fence)) = self.waiting.front() {
                let full = self.waiting.len() > WAITING;
                if !fence.passed(if full { DRAWN_WITHIN } else { Duration::ZERO }) {
                    if full {
                        return Err("the graphics card does not finish a picture".to_string());
                    }
                    break;
                }
                if let Some((frame, _)) = self.waiting.pop_front() {
                    self.send(frame, sink)?;
                }
            }
            Ok(())
        }
    }

    /// Encodes `frame`, frees it, and hands every finished packet to `sink`.
    ///
    /// # Safety
    /// `frame` is one of this encoder's frames, and nothing uses it afterwards.
    unsafe fn send(&mut self, mut frame: *mut ffi::AVFrame, sink: &mut impl FnMut(i64, bool, &[u8])) -> Result<(), String> {
        // SAFETY: the encoder is open and takes a reference of its own.
        unsafe {
            let sent = check(ffi::avcodec_send_frame(self.context, frame), "encoder rejected a frame");
            ffi::av_frame_free(&mut frame);
            sent?;
            ffi::drain(self.context, self.packet, "encoder failed", |packet, data| {
                let key = packet.flags & ffi::AV_PKT_FLAG_KEY as i32 != 0;
                if key {
                    self.keys.came(packet.pts);
                }
                sink(packet.pts, key, data)
            })
        }
    }
}

/// Tells `import` where the brightness and the colors of the VA-API picture
/// `frame` are. The descriptors in it are open only during the call.
///
/// # Safety
/// `frame` holds a surface of VA-API.
unsafe fn with_memory<T>(frame: *const ffi::AVFrame, import: impl FnOnce([Memory; 2]) -> Result<T, String>) -> Result<T, String> {
    // SAFETY: the caller vouches for the frame. The description belongs to
    // `mapped` and is only read while that lives.
    unsafe {
        let mut mapped = ffi::av_frame_alloc();
        let result = (|| {
            (*mapped).format = ffi::AV_PIX_FMT_DRM_PRIME as i32;
            let access = ffi::AV_HWFRAME_MAP_READ | ffi::AV_HWFRAME_MAP_WRITE | ffi::AV_HWFRAME_MAP_DIRECT;
            check(ffi::av_hwframe_map(mapped, frame, access as i32), "the graphics driver does not share its pictures")?;
            let picture = &*((*mapped).data[0] as *const ffi::AVDRMFrameDescriptor);
            let layers = &picture.layers[..picture.nb_layers as usize];
            let mut planes = layers.iter().flat_map(|layer| &layer.planes[..layer.nb_planes as usize]).map(|plane| {
                let object = &picture.objects[plane.object_index as usize];
                Memory { fd: object.fd, offset: plane.offset, pitch: plane.pitch, modifier: object.format_modifier }
            });
            match (planes.next(), planes.next(), planes.next()) {
                (Some(brightness), Some(colors), None) => import([brightness, colors]),
                _ => Err("the graphics driver keeps its pictures in an unknown way".to_string()),
            }
        })();
        ffi::av_frame_free(&mut mapped);
        result
    }
}

impl Drop for FFmpeg {
    fn drop(&mut self) {
        // SAFETY: each pointer is either null or owned by this struct.
        unsafe {
            for (mut frame, _) in self.waiting.drain(..) {
                ffi::av_frame_free(&mut frame);
            }
            ffi::av_packet_free(&mut self.packet);
            // The encoder goes first: it may still hold the texture.
            ffi::avcodec_free_context(&mut self.context);
            match &self.way {
                Way::Cuda { cuda, context, texture } => cuda.unregister_texture(*context, *texture),
                Way::Vaapi => {}
            }
            ffi::av_buffer_unref(&mut self.frames);
            ffi::av_buffer_unref(&mut self.device);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_other_encoder_is_there_when_the_first_cannot_start() {
        assert_eq!(order(None, false), [Kind::Own, Kind::FFmpeg]);
        assert_eq!(order(Some(OsStr::new("")), false), [Kind::Own, Kind::FFmpeg]);
        assert_eq!(order(None, true), [Kind::FFmpeg, Kind::Own]);
        // Who asks for FFmpeg gets nothing else.
        assert_eq!(order(Some(OsStr::new("ffmpeg")), false), [Kind::FFmpeg]);
        assert_eq!(order(Some(OsStr::new("ffmpeg")), true), [Kind::FFmpeg]);
    }

    /// Runs on the card in `NVR_TEST_CARD`, such as `/dev/dri/card1`.
    #[test]
    #[ignore = "needs a graphics card"]
    fn our_own_encoder_comes_first_and_ffmpeg_after_a_failure() {
        let Ok(path) = std::env::var("NVR_TEST_CARD") else { return };
        let card = Card::new(&path);
        if !card.uses_nvenc() {
            return;
        }
        let mut compositor = Compositor::new(&path, (1280, 720), (1280, 720)).unwrap();
        compositor.draw_test_pattern(0);
        let new = |compositor: &mut Compositor| Encoder::new(&Config::default(), &card, compositor, 60).unwrap();
        let mut packets = 0;
        let mut encode = |encoder: &mut Encoder, compositor: &mut Compositor| {
            for pts in 0..10 {
                encoder.encode(Some(&mut *compositor), pts, |_, _, _| packets += 1).unwrap();
            }
            encoder.encode(None, 0, |_, _, _| packets += 1).unwrap();
            std::mem::take(&mut packets)
        };
        let mut own = new(&mut compositor);
        assert!(matches!(own, Encoder::Own(_)));
        let from_own = encode(&mut own, &mut compositor);
        drop(own);
        // An FFmpeg that is newer than the driver cannot encode. Then our own
        // encoder gets another chance, or nothing would record any more.
        let ffmpeg_works = FFmpeg::new(&Config::default(), &card, &compositor, 60).is_ok();
        OWN_FAILED.store(true, Ordering::Relaxed);
        let mut other = new(&mut compositor);
        assert_eq!(matches!(other, Encoder::FFmpeg(_)), ffmpeg_works);
        assert_eq!(OWN_FAILED.swap(false, Ordering::Relaxed), ffmpeg_works);
        assert_eq!(encode(&mut other, &mut compositor), from_own, "both are as far behind");
    }
}
