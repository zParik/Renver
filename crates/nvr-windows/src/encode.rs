//! Encodes the frames of the scaler: with NVENC on NVIDIA, with AMF on AMD,
//! with the encoder that Windows offers for Intel, and with x264 where there
//! is no graphics card.

use std::collections::{HashMap, VecDeque};
use std::collections::hash_map::Entry;
use std::ffi::{CStr, CString, c_void};
use std::ptr;

use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, ID3D11Texture2D};
use windows::core::Interface;

use crate::config::Config;
use crate::ffi::{self, check};
use crate::gpu::{Gpu, Kind};
use crate::mux::CodecParams;
use crate::scale::Nv12;

/// As on Linux: a clip starts at a key frame, so this is how much longer than
/// asked for it can get.
const KEYFRAME_INTERVAL_SECS: u32 = 2;

/// `AVD3D11VADeviceContext` of FFmpeg 9.1, declared here so that the bindings,
/// which Linux shares, do not need the Direct3D headers.
#[repr(C)]
struct D3d11DeviceContext {
    device: *mut c_void,
    device_context: *mut c_void,
    video_device: *mut c_void,
    video_context: *mut c_void,
    lock: Option<unsafe extern "C" fn(*mut c_void)>,
    unlock: Option<unsafe extern "C" fn(*mut c_void)>,
    lock_ctx: *mut c_void,
    bind_flags: u32,
    misc_flags: u32,
}

/// `AVD3D11VAFramesContext` of FFmpeg 9.1.
#[repr(C)]
struct D3d11FramesContext {
    texture: *mut c_void,
    bind_flags: u32,
    misc_flags: u32,
    texture_infos: *mut c_void,
}

const NO_MEMORY: &str = "out of memory";

/// An owned reference to an FFmpeg buffer.
struct Buffer(*mut ffi::AVBufferRef);

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: null or a reference of its own, given back once.
        unsafe { ffi::av_buffer_unref(&mut self.0) }
    }
}

struct Frame(*mut ffi::AVFrame);

impl Frame {
    fn new() -> Result<Self, String> {
        // SAFETY: takes no arguments and answers null when it fails.
        let frame = unsafe { ffi::av_frame_alloc() };
        if frame.is_null() { Err(NO_MEMORY.to_string()) } else { Ok(Self(frame)) }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: allocated by `av_frame_alloc` and freed once.
        unsafe { ffi::av_frame_free(&mut self.0) }
    }
}

struct Packet(*mut ffi::AVPacket);

impl Drop for Packet {
    fn drop(&mut self) {
        // SAFETY: null or allocated by `av_packet_alloc`, and freed once.
        unsafe { ffi::av_packet_free(&mut self.0) }
    }
}

/// An owned filter for packets.
struct Filter(*mut ffi::AVBSFContext);

impl Drop for Filter {
    fn drop(&mut self) {
        // SAFETY: null or allocated by `av_bsf_alloc`, and freed once.
        unsafe { ffi::av_bsf_free(&mut self.0) }
    }
}

/// An owned codec context.
struct Context(*mut ffi::AVCodecContext);

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: null or allocated by `avcodec_alloc_context3`, and freed once.
        unsafe { ffi::avcodec_free_context(&mut self.0) }
    }
}

impl Context {
    /// The encoder for `codec` on a card of `kind`, with its own options set
    /// but not started.
    fn new(kind: Kind, codec: &str) -> Result<Self, String> {
        let (name, options) = encoder(kind, codec);
        let c_name = CString::new(name.as_str()).map_err(|_| format!("{name:?} is no encoder"))?;
        // SAFETY: the name is a valid string.
        let codec = unsafe { ffi::avcodec_find_encoder_by_name(c_name.as_ptr()) };
        if codec.is_null() {
            return Err(format!("this FFmpeg build has no {name} encoder"));
        }
        // SAFETY: the codec exists, and lives as long as the program.
        let context = Self(unsafe { ffi::avcodec_alloc_context3(codec) });
        if context.0.is_null() {
            return Err(NO_MEMORY.to_string());
        }
        for (key, value) in options {
            // SAFETY: a context made for a codec has the codec's options in
            // `priv_data`; the strings are valid.
            let code = unsafe { ffi::av_opt_set((*context.0).priv_data, key.as_ptr(), value.as_ptr(), 0) };
            check(code, &format!("cannot set {} of the {name} encoder", key.to_string_lossy()))?;
        }
        Ok(context)
    }
}

/// The name of an encoder in FFmpeg and the options that are its own.
fn encoder(kind: Kind, codec: &str) -> (String, Vec<(&'static CStr, &'static CStr)>) {
    match kind {
        Kind::Nvidia => (format!("{codec}_nvenc"), vec![(c"preset", c"p4"), (c"tune", c"hq"), (c"rc", c"vbr")]),
        Kind::Amd => {
            let mut options = vec![(c"usage", c"transcoding"), (c"quality", c"balanced"), (c"rc", c"vbr_peak")];
            // These encoders do not look at `max_b_frames` of the context;
            // without this option the driver decides. `hevc_amf` has neither
            // B-frames nor the option.
            if codec != "hevc" {
                options.push((c"bf", c"0"));
            }
            (format!("{codec}_amf"), options)
        }
        // The rest is set through the context. Without `hw_encoding` it is an
        // encoder of Windows that runs on the processor.
        Kind::Intel => (format!("{codec}_mf"), vec![(c"hw_encoding", c"1"), (c"rate_control", c"pc_vbr")]),
        Kind::Software => ("libx264".to_string(), vec![(c"preset", c"ultrafast"), (c"tune", c"zerolatency")]),
    }
}

/// What the textures of the pool are for, besides being encoded.
fn bind_flags(kind: Kind) -> u32 {
    let flags = match kind {
        // FFmpeg wants AMF's textures readable by shaders, but asks for it
        // only when the encoder is opened. By then the pool has its flags.
        Kind::Amd => D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
        Kind::Nvidia | Kind::Intel | Kind::Software => D3D11_BIND_RENDER_TARGET,
    };
    flags.0 as u32
}

/// The error of a hardware encoder that does not start. Usually FFmpeg refuses
/// a driver older than the one it was built for, or the card lacks the codec.
fn not_started(name: &str, error: String) -> String {
    format!("cannot start the {name} encoder: {error}. Update the graphics driver, or set another codec in the config file")
}

/// A pool of NV12 textures on Renver's device, for the hardware encoders.
fn pool(gpu: &Gpu, size: (u32, u32)) -> Result<Buffer, String> {
    // SAFETY: a new device context of this type holds an
    // `AVD3D11VADeviceContext`, all zero. FFmpeg releases `device` when the
    // context goes, also when the init below fails, so it gets a reference of
    // its own. The other three interfaces stay null: the init then asks the
    // device for them, and FFmpeg releases those references itself too.
    let device = unsafe {
        let device = Buffer(ffi::av_hwdevice_ctx_alloc(ffi::AV_HWDEVICE_TYPE_D3D11VA));
        if device.0.is_null() {
            return Err(NO_MEMORY.to_string());
        }
        let context = (*device.0).data.cast::<ffi::AVHWDeviceContext>();
        (*(*context).hwctx.cast::<D3d11DeviceContext>()).device = gpu.device.clone().into_raw();
        check(ffi::av_hwdevice_ctx_init(device.0), "cannot use the graphics card for video encoding")?;
        device
    };
    // SAFETY: the device context is ready. The frames context takes a
    // reference of its own to it, and holds an `AVD3D11VAFramesContext`.
    unsafe {
        let frames = Buffer(ffi::av_hwframe_ctx_alloc(device.0));
        if frames.0.is_null() {
            return Err(NO_MEMORY.to_string());
        }
        let context = (*frames.0).data.cast::<ffi::AVHWFramesContext>();
        (*context).format = ffi::AV_PIX_FMT_D3D11;
        (*context).sw_format = ffi::AV_PIX_FMT_NV12;
        (*context).width = size.0 as i32;
        (*context).height = size.1 as i32;
        // A texture for each frame, made when it is needed. The slices of one
        // array would need views that say which slice they show.
        (*context).initial_pool_size = 0;
        (*(*context).hwctx.cast::<D3d11FramesContext>()).bind_flags = bind_flags(gpu.kind);
        check(ffi::av_hwframe_ctx_init(frames.0), "cannot make video frames on the graphics card")?;
        Ok(frames)
    }
}

/// Where the frames are drawn.
enum Target {
    /// Textures that are read back for the software encoder.
    Memory(Nv12),
    /// Textures that the hardware encoder reads. The views of each are kept
    /// by its address. They hold on to the texture, so no other texture can
    /// have that address while it is in the map.
    Pool {
        frames: Buffer,
        views: HashMap<*mut c_void, Nv12>,
        /// Frames whose packets are still to come, with their numbers. FFmpeg
        /// lets go of a frame when it has given it to the encoder of Windows,
        /// which may read the texture later. Until then the pool must not hand
        /// it out again.
        busy: VecDeque<(i64, Frame)>,
    },
}

/// Encodes video frame by frame.
///
/// Drawing and encoding use the immediate context of the device in turns, so
/// both happen on the thread that calls `encode`. Threads of the graphics
/// driver may use it as well, which is why the scaler locks it. The type is
/// not `Send`: it is made on the thread that uses it.
pub struct Encoder {
    context: Context,
    packet: Packet,
    target: Target,
    gpu: Gpu,
    size: (u32, u32),
    /// What FFmpeg calls the encoder, for messages.
    name: String,
}

impl Encoder {
    /// `size` is even in both directions, as `clip_size` makes it.
    pub fn new(gpu: &Gpu, config: &Config, size: (u32, u32), fps: u32) -> Result<Self, String> {
        let encoder = Self::open(gpu, config, size, fps, true)?;
        // SAFETY: the context is open for as long as the encoder exists.
        if unsafe { (*encoder.context.0).extradata_size } == 0 {
            // Some of Intel's drivers put the headers only into the packets.
            let headers = Self::open(gpu, config, size, fps, false)?.headers()?;
            // SAFETY: the memory is FFmpeg's, as the context frees it, and has
            // room for the headers and the zeros that have to follow them.
            unsafe {
                let copy = ffi::av_mallocz(headers.len() + ffi::AV_INPUT_BUFFER_PADDING_SIZE as usize).cast::<u8>();
                if copy.is_null() {
                    return Err(NO_MEMORY.to_string());
                }
                ptr::copy_nonoverlapping(headers.as_ptr(), copy, headers.len());
                (*encoder.context.0).extradata = copy;
                (*encoder.context.0).extradata_size = headers.len() as i32;
            }
        }
        Ok(encoder)
    }

    /// `apart` asks for the stream headers outside the packets, as MP4 needs
    /// them.
    fn open(gpu: &Gpu, config: &Config, size: (u32, u32), fps: u32, apart: bool) -> Result<Self, String> {
        let context = Context::new(gpu.kind, &config.codec)?;
        let (name, _) = encoder(gpu.kind, &config.codec);
        let target = match gpu.kind {
            Kind::Nvidia | Kind::Amd | Kind::Intel => {
                let frames = pool(gpu, size).map_err(|error| not_started(&name, error))?;
                Target::Pool { frames, views: HashMap::new(), busy: VecDeque::new() }
            }
            Kind::Software => Target::Memory(Nv12::planes(gpu, size)?),
        };
        // SAFETY: takes no arguments.
        let packet = Packet(unsafe { ffi::av_packet_alloc() });
        if packet.0.is_null() {
            return Err(NO_MEMORY.to_string());
        }
        let bit_rate = i64::from(config.bitrate_mbps) * 1_000_000;
        // SAFETY: the context is alive, not yet open and used only here. It
        // owns the reference to the frames that it is given.
        let code = unsafe {
            let context = &mut *context.0;
            context.width = size.0 as i32;
            context.height = size.1 as i32;
            context.time_base = ffi::AVRational { num: 1, den: fps as i32 };
            context.framerate = ffi::AVRational { num: fps as i32, den: 1 };
            match &target {
                Target::Memory(_) => context.pix_fmt = ffi::AV_PIX_FMT_NV12,
                Target::Pool { frames, .. } => {
                    context.pix_fmt = ffi::AV_PIX_FMT_D3D11;
                    context.hw_frames_ctx = ffi::av_buffer_ref(frames.0);
                    if context.hw_frames_ctx.is_null() {
                        return Err(NO_MEMORY.to_string());
                    }
                }
            }
            // What the shader of the scaler makes. It takes the chroma from
            // the middle of each two by two pixels.
            context.color_range = ffi::AVCOL_RANGE_MPEG;
            context.color_primaries = ffi::AVCOL_PRI_BT709;
            context.color_trc = ffi::AVCOL_TRC_BT709;
            context.colorspace = ffi::AVCOL_SPC_BT709;
            context.chroma_sample_location = ffi::AVCHROMA_LOC_CENTER;
            context.gop_size = (fps * KEYFRAME_INTERVAL_SECS) as i32;
            context.max_b_frames = 0;
            context.bit_rate = bit_rate;
            context.rc_max_rate = bit_rate * 3 / 2;
            context.rc_buffer_size = (bit_rate * 2).min(i64::from(i32::MAX)) as i32;
            if apart {
                context.flags |= ffi::AV_CODEC_FLAG_GLOBAL_HEADER as i32;
            }
            // Left alone, the encoder of Windows takes the oldest profile.
            if gpu.kind == Kind::Intel && config.codec == "h264" {
                context.profile = ffi::AV_PROFILE_H264_HIGH as i32;
            }
            ffi::avcodec_open2(context, ptr::null(), ptr::null_mut())
        };
        match gpu.kind {
            Kind::Nvidia | Kind::Amd | Kind::Intel => check(code, "it does not open").map_err(|error| not_started(&name, error))?,
            Kind::Software => check(code, &format!("cannot start the {name} encoder"))?,
        };
        Ok(Self { context, packet, target, gpu: gpu.clone(), size, name })
    }

    pub fn params(&self) -> Result<CodecParams, String> {
        // SAFETY: the context is open for as long as the encoder exists.
        unsafe { CodecParams::from_context(self.context.0) }
    }

    /// The stream headers, from the first packet of a video that nobody sees.
    fn headers(mut self) -> Result<Vec<u8>, String> {
        // SAFETY: the context is open for as long as the encoder exists.
        let codec = unsafe { (*self.context.0).codec_id };
        let mut first = Vec::new();
        // An encoder can hold frames back, but not a second of them.
        for pts in 0..60 {
            self.encode(pts, |_| Ok(()), |_, _, data| if first.is_empty() { first = data.to_vec() })?;
            if !first.is_empty() {
                break;
            }
        }
        let headers = headers_of(codec, &first)?;
        if headers.is_empty() { Err(format!("the {} encoder gives no headers for the video", self.name)) } else { Ok(headers) }
    }

    /// Has `draw` fill frame number `pts`, encodes it, and hands every finished
    /// packet to `sink`: its frame number, whether it is a key frame, and its
    /// bytes. There may be none yet, since an encoder can hold frames back.
    pub fn encode(
        &mut self,
        pts: i64,
        draw: impl FnOnce(&Nv12) -> Result<(), String>,
        mut sink: impl FnMut(i64, bool, &[u8]),
    ) -> Result<(), String> {
        let frame = Frame::new()?;
        match &mut self.target {
            Target::Memory(planes) => {
                draw(planes)?;
                let (luma, chroma) = planes.read(&self.gpu)?;
                fill(&frame, self.size, [&luma, &chroma])?;
            }
            Target::Pool { frames, views, .. } => {
                // SAFETY: the pool is ready and the frame empty. A frame of
                // this format has its texture in `data[0]`, and in `data[1]`
                // the index into the texture, not a pointer.
                let (texture, index) = unsafe {
                    check(ffi::av_hwframe_get_buffer(frames.0, frame.0, 0), &format!("the {} encoder got no video frame on the graphics card", self.name))?;
                    ((*frame.0).data[0].cast::<c_void>(), (*frame.0).data[1] as usize)
                };
                // The views show the first picture of a texture.
                if index != 0 {
                    return Err(format!("the video frame is number {index} of a texture, not the first"));
                }
                let target = match views.entry(texture) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => {
                        // SAFETY: the frame keeps its texture alive. The
                        // reference stays FFmpeg's; the clone is another.
                        let texture = unsafe { ID3D11Texture2D::from_raw_borrowed(&texture) }.ok_or("the video frame has no texture")?;
                        entry.insert(Nv12::from_texture(&self.gpu, texture.clone())?)
                    }
                };
                draw(target)?;
            }
        }
        // SAFETY: the frame matches the context, which takes references of its
        // own to what it keeps. A packet is only read before its unref.
        unsafe {
            (*frame.0).pts = pts;
            check(ffi::avcodec_send_frame(self.context.0, frame.0), &format!("the {} encoder rejected a frame", self.name))?;
            if let (Kind::Intel, Target::Pool { busy, .. }) = (self.gpu.kind, &mut self.target) {
                busy.push_back((pts, frame));
            }
            loop {
                let code = ffi::avcodec_receive_packet(self.context.0, self.packet.0);
                if code == ffi::AVERROR_EAGAIN || code == ffi::AVERROR_EOF {
                    return Ok(());
                }
                check(code, &format!("the {} encoder failed", self.name))?;
                let packet = &*self.packet.0;
                let data = std::slice::from_raw_parts(packet.data, packet.size as usize);
                sink(packet.pts, packet.flags & ffi::AV_PKT_FLAG_KEY as i32 != 0, data);
                if let Target::Pool { busy, .. } = &mut self.target {
                    // Without B-frames the packets come in order.
                    busy.retain(|(waiting, _)| *waiting > packet.pts);
                }
                ffi::av_packet_unref(self.packet.0);
            }
        }
    }
}

/// The stream headers at the start of `packet`, or nothing if it has none.
fn headers_of(codec: ffi::AVCodecID, packet: &[u8]) -> Result<Vec<u8>, String> {
    const FAILED: &str = "cannot read the headers of the video";
    // SAFETY: the name is a valid string. The filter is set up in the order
    // FFmpeg asks for, and the packet has room for what is copied into it. The
    // side data belongs to the packet and is copied before the packet goes.
    unsafe {
        let mut filter = Filter(ptr::null_mut());
        let kind = ffi::av_bsf_get_by_name(c"extract_extradata".as_ptr());
        if kind.is_null() {
            return Err(format!("{FAILED}: this FFmpeg build has no filter for it"));
        }
        check(ffi::av_bsf_alloc(kind, &mut filter.0), FAILED)?;
        (*(*filter.0).par_in).codec_type = ffi::AVMEDIA_TYPE_VIDEO;
        (*(*filter.0).par_in).codec_id = codec;
        check(ffi::av_bsf_init(filter.0), FAILED)?;
        let held = Packet(ffi::av_packet_alloc());
        if held.0.is_null() {
            return Err(NO_MEMORY.to_string());
        }
        check(ffi::av_new_packet(held.0, packet.len() as i32), FAILED)?;
        ptr::copy_nonoverlapping(packet.as_ptr(), (*held.0).data, packet.len());
        check(ffi::av_bsf_send_packet(filter.0, held.0), FAILED)?;
        check(ffi::av_bsf_receive_packet(filter.0, held.0), FAILED)?;
        let mut size = 0;
        let found = ffi::av_packet_get_side_data(held.0, ffi::AV_PKT_DATA_NEW_EXTRADATA, &mut size);
        Ok(if found.is_null() { Vec::new() } else { std::slice::from_raw_parts(found, size).to_vec() })
    }
}

/// Copies the two planes of a picture, rows without padding, into a new frame
/// in memory.
fn fill(frame: &Frame, size: (u32, u32), planes: [&[u8]; 2]) -> Result<(), String> {
    // SAFETY: the frame is empty, and its size and format are set before its
    // memory is asked for.
    let frame = unsafe {
        let frame = &mut *frame.0;
        frame.format = ffi::AV_PIX_FMT_NV12;
        frame.width = size.0 as i32;
        frame.height = size.1 as i32;
        check(ffi::av_frame_get_buffer(frame, 0), "cannot get a video frame")?;
        frame
    };
    let width = size.0 as usize;
    for (plane, bytes) in planes.into_iter().enumerate() {
        for (row, line) in bytes.chunks_exact(width).enumerate() {
            // SAFETY: the planes have the frame's size, so the frame has a row
            // for each of theirs, `linesize` apart and at least as long.
            unsafe {
                let start = frame.data[plane].add(row * frame.linesize[plane] as usize);
                ptr::copy_nonoverlapping(line.as_ptr(), start, width);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use windows::Win32::Graphics::Direct3D11::{
        D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Device,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

    use super::*;
    use crate::config::CODECS;
    use crate::scale::Scaler;

    const FPS: u32 = 60;

    /// Without a graphics card this is all that can be checked of the hardware
    /// encoders: that they exist, take Direct3D textures and know the options.
    #[test]
    fn every_encoder_exists_and_takes_its_options() {
        for kind in [Kind::Nvidia, Kind::Amd, Kind::Intel, Kind::Software] {
            for codec in CODECS {
                let context = Context::new(kind, codec).unwrap_or_else(|error| panic!("{kind:?} {codec}: {error}"));
                let (mut formats, mut count) = (ptr::null(), 0);
                // SAFETY: the context is alive and has its codec; the out
                // pointers are valid. The list belongs to the codec.
                let formats = unsafe {
                    let config = ffi::AV_CODEC_CONFIG_PIX_FORMAT;
                    check(ffi::avcodec_get_supported_config(context.0, ptr::null(), config, 0, &mut formats, &mut count), "").unwrap();
                    std::slice::from_raw_parts(formats.cast::<ffi::AVPixelFormat>(), count as usize)
                };
                let wanted = if kind == Kind::Software { ffi::AV_PIX_FMT_NV12 } else { ffi::AV_PIX_FMT_D3D11 };
                assert!(formats.contains(&wanted), "{kind:?} {codec}");
            }
        }
    }

    #[test]
    fn an_encoder_that_does_not_exist_is_named() {
        let error = Context::new(Kind::Nvidia, "vp9").err().unwrap();
        assert!(error.contains("vp9_nvenc"), "{error}");
    }

    #[test]
    fn amd_gets_textures_its_encoder_can_read() {
        let (target, shader) = (D3D11_BIND_RENDER_TARGET.0 as u32, D3D11_BIND_SHADER_RESOURCE.0 as u32);
        assert_eq!(bind_flags(Kind::Amd), target | shader);
        assert_eq!(bind_flags(Kind::Nvidia), target);
    }

    /// The software device has none of the encoders. Windows already refuses to
    /// make video frames on it, and Wine only fails to open the encoder.
    #[test]
    #[ignore = "needs Direct3D"]
    fn a_hardware_encoder_that_does_not_start_says_what_to_do() {
        let mut gpu = Gpu::create(Some(Kind::Software)).unwrap();
        for (kind, name) in [(Kind::Nvidia, "h264_nvenc"), (Kind::Amd, "h264_amf"), (Kind::Intel, "h264_mf")] {
            gpu.kind = kind;
            let error = Encoder::new(&gpu, &Config::default(), (1280, 720), FPS).err().unwrap();
            for part in [name, "Update the graphics driver", "another codec"] {
                assert!(error.contains(part), "{error}");
            }
        }
    }

    fn software(size: (u32, u32)) -> (Gpu, Scaler, Encoder) {
        let gpu = Gpu::create(Some(Kind::Software)).unwrap();
        let scaler = Scaler::new(&gpu, size).unwrap();
        let encoder = Encoder::new(&gpu, &Config::default(), size, FPS).unwrap();
        (gpu, scaler, encoder)
    }

    #[test]
    #[ignore = "needs Direct3D"]
    fn two_seconds_become_a_packet_a_frame() {
        let (_gpu, mut scaler, mut encoder) = software((128, 64));
        let mut packets = Vec::new();
        let mut encode = |pts| {
            let sink = |pts, key, data: &[u8]| packets.push((pts, key, data.is_empty()));
            encoder.encode(pts, |target| scaler.draw(None, (0, 0), target), sink).unwrap();
        };
        (0..120).for_each(&mut encode);
        // The next one, which starts the second group.
        encode(120);
        let expected: Vec<_> = (0..=120).map(|pts| (pts, pts == 0 || pts == 120, false)).collect();
        assert_eq!(packets[..120], expected[..120]);
        assert_eq!(packets[120..], expected[120..]);

        let params = encoder.params().unwrap();
        // SAFETY: the parameters live as long as `params`.
        let params = unsafe { &*params.as_ptr() };
        assert_eq!((params.width, params.height), (128, 64));
        assert_eq!(params.color_range, ffi::AVCOL_RANGE_MPEG);
        assert_eq!(params.color_primaries, ffi::AVCOL_PRI_BT709);
        assert_eq!(params.color_trc, ffi::AVCOL_TRC_BT709);
        assert_eq!(params.color_space, ffi::AVCOL_SPC_BT709);
        assert_eq!(params.chroma_location, ffi::AVCHROMA_LOC_CENTER);
        assert!(params.extradata_size > 0);
    }

    #[test]
    #[ignore = "needs Direct3D"]
    fn headers_inside_the_packets_are_found() {
        let gpu = Gpu::create(Some(Kind::Software)).unwrap();
        let open = |apart| Encoder::open(&gpu, &Config::default(), (128, 64), FPS, apart).unwrap();
        let (apart, inside) = (open(true), open(false));
        // SAFETY: both contexts are open for as long as the encoders exist.
        let apart = unsafe {
            assert_eq!((*inside.context.0).extradata_size, 0);
            std::slice::from_raw_parts((*apart.context.0).extradata, (*apart.context.0).extradata_size as usize)
        };
        let headers = inside.headers().unwrap();
        // The parts between the start codes, which may have zeros around them.
        let parts = |bytes: &[u8]| -> Vec<Vec<u8>> {
            let ends = |i: &usize| bytes[*i..].starts_with(&[0, 0, 1]);
            let starts: Vec<usize> = (0..bytes.len()).filter(ends).collect();
            let part = |(n, start): (usize, &usize)| {
                let part = &bytes[start + 3..starts.get(n + 1).copied().unwrap_or(bytes.len())];
                part[..part.iter().rposition(|&byte| byte != 0).map_or(0, |last| last + 1)].to_vec()
            };
            starts.iter().enumerate().map(part).collect()
        };
        // The sequence and the picture parameters.
        let found = parts(&headers);
        assert_eq!(found.iter().map(|part| part[0] & 0x1f).collect::<Vec<_>>(), [7, 8]);
        assert_eq!(found, parts(apart)[..2]);
    }

    #[test]
    #[ignore = "needs Direct3D"]
    fn a_failed_drawing_is_an_error_and_not_the_end() {
        let (_gpu, mut scaler, mut encoder) = software((128, 64));
        let failed = encoder.encode(0, |_| Err("no picture".to_string()), |_, _, _| panic!("nothing was encoded"));
        assert_eq!(failed.unwrap_err(), "no picture");
        let mut packets = 0;
        encoder.encode(1, |target| scaler.draw(None, (0, 0), target), |_, _, _| packets += 1).unwrap();
        assert_eq!(packets, 1);
    }

    /// A texture as the capture hands one out.
    fn picture(gpu: &Gpu, size: (u32, u32), pixels: &[u8]) -> ID3D11Texture2D {
        assert_eq!(pixels.len(), (size.0 * size.1 * 4) as usize);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: pixels.as_ptr().cast(), SysMemPitch: size.0 * 4, SysMemSlicePitch: 0 };
        let mut texture = None;
        // SAFETY: the data covers the whole texture as described.
        unsafe { gpu.device.CreateTexture2D(&desc, Some(&data), Some(&mut texture)) }.unwrap();
        texture.unwrap()
    }

    /// Every frame has a grey of its own, so one that was drawn over before it
    /// was encoded has the grey of another.
    #[test]
    #[ignore = "needs a graphics card"]
    fn a_graphics_card_encodes_every_frame_as_it_was_drawn() {
        const SIZE: (u32, u32) = (1920, 1080);
        const FRAMES: i64 = 150;
        let grey = |pts: i64| (pts * 37 % 200 + 28) as u8;
        let gpu = Gpu::open().unwrap();
        println!("{:?} {}, driver {}, integrated: {}", gpu.kind, gpu.name, gpu.driver, gpu.integrated);
        let mut scaler = Scaler::new(&gpu, SIZE).unwrap();
        for codec in ["h264", "hevc"] {
            let config = Config { codec: codec.to_string(), ..Config::default() };
            let mut encoder = Encoder::new(&gpu, &config, SIZE, FPS).unwrap();
            let (mut packets, mut slowest, mut all) = (Vec::new(), Duration::ZERO, Duration::ZERO);
            for pts in 0..FRAMES {
                let source = picture(&gpu, (64, 36), &[grey(pts), grey(pts), grey(pts), 255].repeat(64 * 36));
                let start = Instant::now();
                encoder
                    .encode(pts, |target| scaler.draw(Some(&source), (64, 36), target), |pts, key, data| packets.push((pts, key, data.to_vec())))
                    .unwrap();
                // The first one waits for the encoder to start.
                if pts > 0 {
                    slowest = slowest.max(start.elapsed());
                    all += start.elapsed();
                }
                std::thread::sleep(Duration::from_micros(16_000).saturating_sub(start.elapsed()));
            }
            let held = FRAMES as usize - packets.len();
            println!("{codec}: {:?} a frame, {slowest:?} at most, {held} held back, {} bytes", all / (FRAMES as u32 - 1), packets.iter().map(|packet| packet.2.len()).sum::<usize>());
            assert!(held < 10);
            assert!(packets.iter().map(|packet| packet.0).eq(0..packets.len() as i64), "the numbers are not in order");
            let keys: Vec<i64> = packets.iter().filter(|packet| packet.1).map(|packet| packet.0).collect();
            assert_eq!(keys, [0, 120]);

            let stream: Vec<Vec<u8>> = packets.into_iter().map(|packet| packet.2).collect();
            let shades = shades(&encoder.params().unwrap(), &stream, SIZE);
            assert_eq!(shades.len(), stream.len());
            for (pts, shade) in shades.into_iter().enumerate() {
                let wanted = 16 + i32::from(grey(pts as i64)) * 219 / 255;
                for found in shade {
                    assert!((found - wanted).abs() <= 4, "{codec} frame {pts}: {found} instead of {wanted}");
                }
            }
        }
    }

    /// The brightness near the top, in the middle and near the bottom of every
    /// frame of a video.
    fn shades(params: &CodecParams, stream: &[Vec<u8>], size: (u32, u32)) -> Vec<[i32; 3]> {
        let mut shades = Vec::new();
        // SAFETY: as in `decode`. A decoded frame has a row for each of the
        // lines that are looked at.
        unsafe {
            let codec = ffi::avcodec_find_decoder((*params.as_ptr()).codec_id);
            let context = Context(ffi::avcodec_alloc_context3(codec));
            check(ffi::avcodec_parameters_to_context(context.0, params.as_ptr()), "parameters").unwrap();
            check(ffi::avcodec_open2(context.0, codec, ptr::null_mut()), "open").unwrap();
            for data in stream.iter().map(Some).chain([None]) {
                let packet = Packet(ffi::av_packet_alloc());
                if let Some(data) = data {
                    check(ffi::av_new_packet(packet.0, data.len() as i32), "packet").unwrap();
                    ptr::copy_nonoverlapping(data.as_ptr(), (*packet.0).data, data.len());
                }
                check(ffi::avcodec_send_packet(context.0, packet.0), "send").unwrap();
                loop {
                    let frame = Frame::new().unwrap();
                    if ffi::avcodec_receive_frame(context.0, frame.0) < 0 {
                        break;
                    }
                    let frame = &*frame.0;
                    assert_eq!((frame.width as u32, frame.height as u32), size);
                    let at = |y: u32| i32::from(*frame.data[0].add(y as usize * frame.linesize[0] as usize + size.0 as usize / 2));
                    shades.push([at(4), at(size.1 / 2), at(size.1 - 4)]);
                }
            }
        }
        shades
    }

    /// A width that FFmpeg pads: a mistake with its line sizes shears the
    /// picture.
    #[test]
    #[ignore = "needs Direct3D"]
    fn the_encoded_picture_is_the_drawn_one() {
        const SIZE: (u32, u32) = (130, 66);
        let (gpu, mut scaler, mut encoder) = software(SIZE);
        let left = |x: u32| x < SIZE.0 / 2;
        let pixels: Vec<u8> = (0..SIZE.0 * SIZE.1)
            .flat_map(|i| if left(i % SIZE.0) { [255; 4] } else { [0, 0, 255, 255] })
            .collect();
        let source = picture(&gpu, SIZE, &pixels);

        let mut stream = Vec::new();
        encoder
            .encode(0, |target| scaler.draw(Some(&source), SIZE, target), |_, _, data| stream.extend_from_slice(data))
            .unwrap();

        let frame = decode(&encoder.params().unwrap(), &stream);
        // SAFETY: the frame is a decoded picture of `SIZE` in three planes.
        let pixel = |plane: usize, x: u32, y: u32| unsafe {
            let frame = &*frame.0;
            i32::from(*frame.data[plane].add(y as usize * frame.linesize[plane] as usize + x as usize))
        };
        for y in 0..SIZE.1 {
            // Not at the edge between the colours, which the encoder blurs.
            for x in (0..SIZE.0).filter(|x| x.abs_diff(SIZE.0 / 2) > 8) {
                let yuv = [pixel(0, x, y), pixel(1, x / 2, y / 2), pixel(2, x / 2, y / 2)];
                let wanted = if left(x) { [235, 128, 128] } else { [63, 102, 240] };
                assert!(yuv.iter().zip(wanted).all(|(a, b)| (a - b).abs() <= 4), "{yuv:?} at {x}, {y}, not {wanted:?}");
            }
        }
    }

    fn decode(params: &CodecParams, stream: &[u8]) -> Frame {
        let frame = Frame::new().unwrap();
        // SAFETY: a decoder is made, set up and opened in the order FFmpeg
        // asks for. The packet has room for the stream and the padding.
        unsafe {
            let codec = ffi::avcodec_find_decoder((*params.as_ptr()).codec_id);
            let context = Context(ffi::avcodec_alloc_context3(codec));
            check(ffi::avcodec_parameters_to_context(context.0, params.as_ptr()), "parameters").unwrap();
            check(ffi::avcodec_open2(context.0, codec, ptr::null_mut()), "open").unwrap();
            let packet = Packet(ffi::av_packet_alloc());
            check(ffi::av_new_packet(packet.0, stream.len() as i32), "packet").unwrap();
            ptr::copy_nonoverlapping(stream.as_ptr(), (*packet.0).data, stream.len());
            check(ffi::avcodec_send_packet(context.0, packet.0), "send").unwrap();
            check(ffi::avcodec_send_packet(context.0, ptr::null()), "drain").unwrap();
            check(ffi::avcodec_receive_frame(context.0, frame.0), "receive").unwrap();
        }
        frame
    }

    fn references(device: &ID3D11Device) -> u32 {
        let table = &Interface::vtable(device).base__;
        // SAFETY: the device is alive, and the reference taken is given back.
        unsafe {
            (table.AddRef)(device.as_raw());
            (table.Release)(device.as_raw())
        }
    }

    /// FFmpeg releases the device it is given, also when it cannot use it, as
    /// with the software device on Windows.
    #[test]
    #[ignore = "needs Direct3D"]
    fn ffmpeg_leaves_the_device_its_references() {
        let gpu = Gpu::create(Some(Kind::Software)).unwrap();
        let before = references(&gpu.device);
        for _ in 0..3 {
            drop(pool(&gpu, (128, 64)));
        }
        assert_eq!(references(&gpu.device), before);
    }
}
