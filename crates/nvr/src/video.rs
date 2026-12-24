//! The video thread: grab the game's window or the screen, composite it,
//! encode it with NVENC and push the packets into the replay buffer.

use std::ffi::{c_void, CString};
use std::ptr;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

use nvr_kms_helper::{Plane, PlaneMeta};

use crate::config::Config;
use crate::cuda::Cuda;
use crate::ffi::{self, check};
use crate::gbm::Buffer;
use crate::gl::{Compositor, GL_TEXTURE_2D};
use crate::inputs;
use crate::kms::Capture;
use crate::mux::CodecParams;
use crate::recorder::Shared;
use crate::ring::Packet;
use crate::window::{self, Tracker, Watcher};

/// Seconds between keyframes. A clip can be up to this much longer than asked.
const KEYFRAME_INTERVAL_SECS: u32 = 2;

/// What the video thread reports once it is recording.
pub struct VideoInfo {
    pub params: CodecParams,
    pub fps: u32,
    pub description: String,
    /// The connector of the monitor whose size the frame has.
    pub output: String,
    pub height: u32,
}

/// Where the picture of the whole screen comes from.
enum Screen {
    Kms(Capture),
    TestPattern,
}

/// The window picture in `buffer` as a plane that fills as much of a frame
/// of `width` by `height` pixels as its shape allows.
fn plane(buffer: &Buffer, width: u32, height: u32) -> Result<Plane, String> {
    let (x, y, fitted_width, fitted_height) = window::fit((buffer.width, buffer.height), (width, height));
    let meta = PlaneMeta {
        objects: 1,
        width: buffer.width,
        height: buffer.height,
        fourcc: buffer.fourcc,
        modifier: buffer.modifier,
        pitches: [buffer.stride, 0, 0, 0],
        offsets: [buffer.offset, 0, 0, 0],
        crtc_x: x,
        crtc_y: y,
        crtc_w: fitted_width,
        crtc_h: fitted_height,
        src_x: 0,
        src_y: 0,
        src_w: buffer.width,
        src_h: buffer.height,
    };
    let fd = buffer.fd().try_clone().map_err(|e| format!("cannot share the window's buffer: {e}"))?;
    Ok(Plane { meta, fds: vec![fd] })
}

struct Encoder {
    context: *mut ffi::AVCodecContext,
    frames: *mut ffi::AVBufferRef,
    device: *mut ffi::AVBufferRef,
    packet: *mut ffi::AVPacket,
    cuda_context: *mut c_void,
}

impl Encoder {
    fn new(config: &Config, width: u32, height: u32, fps: u32) -> Result<Self, String> {
        let mut encoder = Self {
            context: ptr::null_mut(),
            frames: ptr::null_mut(),
            device: ptr::null_mut(),
            packet: ptr::null_mut(),
            cuda_context: ptr::null_mut(),
        };
        // SAFETY: FFmpeg objects are created, configured and checked in the
        // order its API requires. `encoder` frees whatever exists on error.
        unsafe {
            check(
                ffi::av_hwdevice_ctx_create(&mut encoder.device, ffi::AV_HWDEVICE_TYPE_CUDA, ptr::null(), ptr::null_mut(), 0),
                "cannot open the NVIDIA GPU for encoding",
            )?;
            let device = (*encoder.device).data as *mut ffi::AVHWDeviceContext;
            encoder.cuda_context = (*((*device).hwctx as *mut ffi::AVCUDADeviceContext)).cuda_ctx;

            encoder.frames = ffi::av_hwframe_ctx_alloc(encoder.device);
            if encoder.frames.is_null() {
                return Err("out of memory".to_string());
            }
            let frames = (*encoder.frames).data as *mut ffi::AVHWFramesContext;
            (*frames).format = ffi::AV_PIX_FMT_CUDA;
            // Same byte order as the GL_RGBA8 capture texture. NVENC converts
            // it to YUV on the GPU.
            (*frames).sw_format = ffi::AV_PIX_FMT_RGB0;
            (*frames).width = width as i32;
            (*frames).height = height as i32;
            check(ffi::av_hwframe_ctx_init(encoder.frames), "cannot allocate GPU frames")?;

            let name = CString::new(format!("{}_nvenc", config.codec)).unwrap();
            let codec = ffi::avcodec_find_encoder_by_name(name.as_ptr());
            if codec.is_null() {
                return Err(format!("this FFmpeg build has no {} encoder", name.to_string_lossy()));
            }
            encoder.context = ffi::avcodec_alloc_context3(codec);
            let context = encoder.context;
            let bit_rate = config.bitrate_mbps as i64 * 1_000_000;
            (*context).width = width as i32;
            (*context).height = height as i32;
            (*context).time_base = ffi::AVRational { num: 1, den: fps as i32 };
            (*context).framerate = ffi::AVRational { num: fps as i32, den: 1 };
            (*context).pix_fmt = ffi::AV_PIX_FMT_CUDA;
            (*context).hw_frames_ctx = ffi::av_buffer_ref(encoder.frames);
            (*context).gop_size = (fps * KEYFRAME_INTERVAL_SECS) as i32;
            (*context).max_b_frames = 0;
            (*context).bit_rate = bit_rate;
            (*context).rc_max_rate = bit_rate * 3 / 2;
            (*context).rc_buffer_size = (bit_rate * 2).min(i32::MAX as i64) as i32;
            // MP4 needs the stream headers up front, not inside the packets.
            (*context).flags |= ffi::AV_CODEC_FLAG_GLOBAL_HEADER as i32;
            for (key, value) in [(c"preset", c"p4"), (c"tune", c"hq"), (c"rc", c"vbr")] {
                check(ffi::av_opt_set((*context).priv_data, key.as_ptr(), value.as_ptr(), 0), "cannot configure encoder")?;
            }
            check(ffi::avcodec_open2(context, codec, ptr::null_mut()), "cannot start the NVENC encoder")?;

            encoder.packet = ffi::av_packet_alloc();
        }
        Ok(encoder)
    }

    fn params(&self) -> Result<CodecParams, String> {
        // SAFETY: `context` was opened in `new` and lives as long as `self`.
        unsafe { CodecParams::from_context(self.context) }
    }

    /// Encodes the registered texture as frame number `pts` and hands every
    /// finished packet to `sink`.
    fn encode(&mut self, cuda: &Cuda, resource: *mut c_void, pts: i64, mut sink: impl FnMut(i64, bool, &[u8])) -> Result<(), String> {
        // SAFETY: the frame comes from this encoder's own pool, so its buffer
        // has the size the copy assumes. Packets are only read while valid.
        unsafe {
            let mut frame = ffi::av_frame_alloc();
            let result: Result<(), String> = (|| {
                check(ffi::av_hwframe_get_buffer(self.frames, frame, 0), "cannot get a GPU frame")?;
                cuda.copy_texture(
                    self.cuda_context,
                    resource,
                    (*frame).data[0] as u64,
                    (*frame).linesize[0] as usize,
                    (*self.context).width as usize * 4,
                    (*self.context).height as usize,
                )?;
                (*frame).pts = pts;
                check(ffi::avcodec_send_frame(self.context, frame), "encoder rejected a frame")?;
                Ok(())
            })();
            ffi::av_frame_free(&mut frame);
            result?;

            ffi::drain(self.context, self.packet, "encoder failed", |packet, data| sink(packet.pts, packet.flags & ffi::AV_PKT_FLAG_KEY as i32 != 0, data))
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: each pointer is either null or owned by this struct.
        unsafe {
            ffi::av_packet_free(&mut self.packet);
            ffi::avcodec_free_context(&mut self.context);
            ffi::av_buffer_unref(&mut self.frames);
            ffi::av_buffer_unref(&mut self.device);
        }
    }
}

/// Parses the `NVR_TEST_PATTERN` developer setting: `<drm card>:<width>x<height>`.
fn test_pattern() -> Option<(String, u32, u32)> {
    let value = std::env::var("NVR_TEST_PATTERN").ok()?;
    let (card, size) = value.rsplit_once(':')?;
    let (width, height) = size.split_once('x')?;
    Some((card.to_string(), width.parse().ok()?, height.parse().ok()?))
}

/// Runs until `shared.stop` is set or capture fails. Takes `ready` to report
/// through it, as soon as recording works.
pub fn run(config: &Config, shared: &Arc<Shared>, ready: &mut Option<Sender<Result<VideoInfo, String>>>) -> Result<(), String> {
    // What recording one window needs, or why it cannot be done here.
    let (mut windows, mut desktop, mut broken) = match window::open() {
        Ok((capture, desktop)) => (Some(capture), Some(desktop), None),
        Err(reason) => (None, None, Some(Arc::<str>::from(reason))),
    };
    let (mut screen, card, width, height, refresh, name) = match test_pattern() {
        Some((card, width, height)) => (Screen::TestPattern, card, width, height, config.fps, "test pattern".to_string()),
        None => {
            // The frame takes the size of the monitor the game's window is
            // on now, and keeps it: a new size would start the encoder over
            // and empty the buffer.
            let aim = *shared.aim.lock().unwrap();
            let on = match &mut desktop {
                // `monitor` is about the whole screen.
                Some(desktop) if aim.one_window => {
                    desktop.windows().ok().and_then(|windows| desktop.monitor(window::target(&windows, aim.picked)?))
                }
                _ => None,
            };
            let capture = match on {
                Some(monitor) => Capture::start(Some(&monitor)).or_else(|_| Capture::start(config.monitor.as_deref()))?,
                None => Capture::start(config.monitor.as_deref())?,
            };
            let hello = capture.hello.clone();
            (Screen::Kms(capture), hello.card, hello.width, hello.height, hello.refresh, hello.connector)
        }
    };
    let mut watcher = desktop.map(|desktop| {
        let shared = shared.clone();
        Watcher::start(desktop, move || *shared.aim.lock().unwrap())
    });
    let fps = config.fps.min(refresh.max(1));

    // Field order matters: the texture registration must go before the
    // OpenGL context does.
    let mut compositor = Compositor::new(&card, width, height)?;
    let cuda = Cuda::load()?;
    let mut encoder = Encoder::new(config, width, height, fps)?;
    let resource = cuda.register_texture(encoder.cuda_context, compositor.texture(), GL_TEXTURE_2D)?;

    let info = VideoInfo {
        params: encoder.params()?,
        fps,
        output: name.clone(),
        height,
        description: format!("{name} {width}x{height} at {fps} fps, {}", config.codec),
    };
    if let Some(ready) = ready.take() {
        let _ = ready.send(Ok(info));
    }

    let frame_time = Duration::from_secs_f64(1.0 / fps as f64);
    let (mut tracker, wait) = (Tracker::default(), window::wait());
    // What the frame before this one held. `Shared::source` starts the same.
    let mut recorded = window::Source::Screen;
    let mut last_tick = -1i64;
    let mut inputs = nvr_core::inputs::Overlay::new(width, height);
    let mut result = Ok(());
    while !shared.stop.load(Ordering::Relaxed) {
        // Frame numbers follow the clock, so a late frame leaves a gap in the
        // timestamps and the video stays in sync with real time.
        let elapsed = shared.start.elapsed();
        let tick = (elapsed.as_secs_f64() * fps as f64) as i64;
        if tick <= last_tick {
            let next = frame_time * (last_tick + 1) as u32;
            std::thread::sleep(next.saturating_sub(elapsed));
            continue;
        }
        last_tick = tick;

        result = (|| {
            let window::Aim { one_window, picked } = *shared.aim.lock().unwrap();
            // A picked window that shows no picture stays black: the user
            // asked for that window, not for what else is on the screen.
            let wait = if picked.is_some() { Duration::MAX } else { wait };
            // The capture is asked on every frame, also for no window: that
            // is what reads the compositor's messages.
            let target = watcher.as_ref().filter(|_| one_window).and_then(Watcher::target);
            let picture = match windows.as_mut().map(|capture| capture.frame(target).and_then(|buffer| buffer.map(|buffer| plane(buffer, width, height)).transpose())) {
                Some(Ok(picture)) => picture,
                Some(Err(reason)) => {
                    (windows, watcher, broken) = (None, None, Some(reason.into()));
                    None
                }
                None => None,
            };
            let mut source = tracker.source(elapsed, one_window, broken.as_ref(), picture.is_some(), wait);
            if let (window::Source::Window, Some(plane)) = (&source, picture)
                && let Err(error) = compositor.draw(vec![plane])
            {
                (windows, watcher, broken) = (None, None, Some(format!("the graphics driver cannot read the window's buffer: {error}").into()));
                source = tracker.source(elapsed, one_window, broken.as_ref(), false, wait);
            }
            // Whether this frame has a new picture. The overlay is not laid
            // over a repeated one, which holds it already.
            let mut drawn = true;
            match (&source, &mut screen) {
                (window::Source::Window, _) => {}
                (window::Source::Waiting, _) => {
                    compositor.draw(Vec::new())?;
                    drawn = false;
                }
                (_, Screen::Kms(capture)) => {
                    let planes = capture.frame()?;
                    // Nothing on screen (monitor asleep): repeat the last picture.
                    drawn = !planes.is_empty();
                    if drawn {
                        compositor.draw(planes)?;
                    }
                }
                (_, Screen::TestPattern) => compositor.draw_test_pattern(tick as u64),
            }
            let overlay = shared.input_overlay.lock().unwrap().clone();
            let problem = inputs.follow(overlay.as_ref(), inputs::Reader::start);
            let mut shown = None;
            if let (Some(overlay), true) = (&overlay, drawn) {
                // The picture of a window is from a moment ago, and the overlay
                // shows what was held then.
                let taken = windows.as_ref().filter(|_| source == window::Source::Window).and_then(|capture| capture.taken());
                if overlay.own_track {
                    shown = inputs.shown(taken);
                } else {
                    inputs.draw(&mut compositor, overlay.position, overlay.colors, taken);
                }
            }
            // A frame without a new picture shows what the last one did.
            if drawn || overlay.is_none() {
                shared.ring.lock().unwrap().push_inputs(tick * 1_000_000 / fps as i64, shown);
            }
            let mut told = shared.input_problem.lock().unwrap();
            if *told != problem {
                if let Some(problem) = &problem {
                    eprintln!("nvr: no input overlay: {problem}");
                }
                *told = problem;
            }
            drop(told);
            if source != recorded {
                eprintln!("nvr: recording {}", source.words());
                *shared.source.lock().unwrap() = source.clone();
                recorded = source;
            }
            encoder.encode(&cuda, resource, tick, |pts, key, data| {
                let packet = Packet { time_us: pts * 1_000_000 / fps as i64, pts, duration: 1, key, data: Arc::from(data) };
                shared.ring.lock().unwrap().push_video(packet);
            })
        })();
        if result.is_err() {
            break;
        }
    }
    cuda.unregister_texture(encoder.cuda_context, resource);
    result
}
