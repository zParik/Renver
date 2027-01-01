//! Encodes on NVIDIA with the driver's own encoder library, without FFmpeg.

mod api;
mod settings;

use std::collections::VecDeque;
use std::ffi::c_void;
use std::time::Duration;

use nvr_core::log;
use nvr_core::still::Keys;

use crate::config::Config;
use crate::cuda::Cuda;
use crate::gl::{Compositor, Fence, GL_TEXTURE_2D};
use crate::mux::CodecParams;
use api::{Api, sys};
use settings::{Codec, Wish};

/// Pictures that the encoder works on at a time. The oldest is waited for
/// once there are this many.
const AT_ONCE: usize = 3;
/// A card that needs longer for one picture hangs.
const DRAWN_WITHIN: Duration = Duration::from_secs(5);

/// A picture that the card may still be drawing. The encoder reads a picture
/// as soon as it is told of it, so it is told of this one with the next call.
struct HeldBack {
    /// Which of the compositor's textures it is in.
    turn: usize,
    pts: i64,
    /// Passed once the card has drawn it.
    drawn: Fence,
}

/// Has to be dropped before the compositor whose picture it encodes, and used
/// on the thread that draws.
pub struct Nvenc {
    /// The last picture, if the encoder reads the textures themselves.
    held_back: Option<HeldBack>,
    session: Session,
    cuda: Cuda,
    /// The context of CUDA that everything here is in.
    context: *mut c_void,
    /// The textures of the compositor, as CUDA knows them: all that it draws
    /// into if the encoder reads them itself, else the one that is copied.
    textures: Vec<*mut c_void>,
    /// Whether the encoder reads the textures themselves, and not a copy.
    reads_texture: bool,
    /// What a player needs before the first packet.
    headers: Vec<u8>,
    codec: String,
    size: (u32, u32),
    bit_rate: i64,
}

/// The encoder of the library. Its functions need the context to be current.
struct Session {
    api: Api,
    encoder: *mut c_void,
    codec: Codec,
    /// Where the encoder writes to. They take turns.
    buffers: Vec<*mut c_void>,
    /// Where the encoder reads from: the textures, or copies. Both take
    /// turns, so that nothing is drawn over a picture under way.
    inputs: Vec<Input>,
    /// The input and the buffer of each picture that the encoder has, the
    /// oldest first.
    under_way: VecDeque<(usize, usize)>,
    /// Pictures that it got so far.
    count: usize,
    keys: Keys,
    /// Whether the next picture has to be a key frame, as the first of a video.
    starts_over: bool,
    /// Where CUDA puts its work by itself, which null stands for. The encoder
    /// has the address.
    stream: Box<sys::NV_ENC_CUSTREAM_PTR>,
}

/// Memory of the card that the encoder reads.
#[derive(Default)]
struct Input {
    /// The address and the bytes from one row to the next, for a copy.
    address: u64,
    pitch: usize,
    registered: *mut c_void,
    mapped: sys::NV_ENC_MAP_INPUT_RESOURCE,
    /// Pictures under way that need it to stay mapped.
    uses: usize,
}

/// Calls a function of the library about the encoder of a session, and turns
/// a failure into a message that starts with the last argument.
macro_rules! call {
    ($session:expr, $function:ident($($argument:expr),*), $what:expr) => {
        match $session.api.functions.$function {
            Some(function) => $session.api.check($session.encoder, function($session.encoder, $($argument),*), $what),
            None => Err(concat!("NVIDIA's encoder library has no ", stringify!($function)).to_string()),
        }
    };
}

/// Whether `codec` is among those that the card `has`.
fn offered(has: &[sys::GUID], codec: Codec, name: &str) -> Result<(), String> {
    if has.contains(&codec.guid()) { Ok(()) } else { Err(format!("this graphics card cannot record {name} video, try another codec")) }
}

impl Nvenc {
    /// Without a copy where the driver can do that.
    pub fn start(config: &Config, compositor: &mut Compositor, fps: u32) -> Result<Self, String> {
        Self::tried(config, compositor, fps, true).or_else(|reason| {
            Self::tried(config, compositor, fps, false).inspect(|_| log!("the encoder gets a copy of each picture: {reason}"))
        })
    }

    /// An encoder that has made a picture. That one is in no video, which
    /// starts with a key frame after it. A second encoder just for this would
    /// take a second more to start while a game keeps the card busy.
    fn tried(config: &Config, compositor: &mut Compositor, fps: u32, reads_texture: bool) -> Result<Self, String> {
        let mut nvenc = Self::open(config, compositor, fps, reads_texture)?;
        let mut bytes = 0;
        let mut sink = |_: i64, _: bool, data: &[u8]| bytes += data.len();
        nvenc.encode(compositor, -1, &mut sink)?;
        nvenc.finish(&mut sink)?;
        if bytes == 0 {
            return Err("the encoder made no picture".to_string());
        }
        nvenc.session.starts_over = true;
        Ok(nvenc)
    }

    /// With `reads_texture`, the encoder takes its pictures from the texture
    /// itself, else from copies that CUDA makes of it.
    fn open(config: &Config, compositor: &mut Compositor, fps: u32, reads_texture: bool) -> Result<Self, String> {
        // One more than the encoder works on: the picture that is held back.
        compositor.take_turns(if reads_texture { AT_ONCE + 1 } else { 1 })?;
        let codec = Codec::of(&config.codec).ok_or_else(|| format!("cannot record {} video", config.codec))?;
        let wish = Wish { codec, size: compositor.size(), fps, bit_rate: i64::from(config.bitrate_mbps) * 1_000_000 };
        let api = Api::load()?;
        let cuda = Cuda::load()?;
        let context = cuda.open_context()?;
        let keys = Keys::new(wish.key_frames().into());
        let session = Session { api, encoder: std::ptr::null_mut(), codec, buffers: Vec::new(), inputs: Vec::new(), under_way: VecDeque::new(), count: 0, keys, starts_over: false, stream: Box::new(std::ptr::null_mut()) };
        // From here on, dropping it frees what there is.
        let mut nvenc = Self {
            held_back: None,
            session,
            cuda,
            context,
            textures: Vec::new(),
            reads_texture,
            headers: Vec::new(),
            codec: config.codec.clone(),
            size: wish.size,
            bit_rate: wish.bit_rate,
        };
        nvenc.headers = nvenc.cuda.within(context, || nvenc.session.open(context, &wish, &config.codec))?;
        nvenc.add_inputs(compositor)?;
        Ok(nvenc)
    }

    /// Lets the encoder know the memory that it is to read from.
    fn add_inputs(&mut self, compositor: &Compositor) -> Result<(), String> {
        let (width, height) = self.size;
        let row = width as usize * 4;
        if self.reads_texture {
            for texture in compositor.textures() {
                let (texture, array) = self.cuda.hold_texture(self.context, texture, GL_TEXTURE_2D)?;
                self.textures.push(texture);
                self.session.inputs.push(Input::default());
                self.cuda.within(self.context, || self.session.register(sys::NV_ENC_INPUT_RESOURCE_TYPE_CUDAARRAY, array, self.size, row))?;
            }
            return Ok(());
        }
        self.textures.push(self.cuda.register_texture(self.context, compositor.texture(), GL_TEXTURE_2D)?);
        for _ in 0..AT_ONCE {
            let (address, pitch) = self.cuda.memory(self.context, row, height as usize)?;
            self.session.inputs.push(Input { address, pitch, ..Input::default() });
            self.cuda.within(self.context, || {
                self.session.register(sys::NV_ENC_INPUT_RESOURCE_TYPE_CUDADEVICEPTR, address as *mut c_void, self.size, pitch)
            })?;
        }
        Ok(())
    }

    pub fn params(&self) -> Result<CodecParams, String> {
        CodecParams::of(&self.codec, self.size, self.bit_rate, &self.headers)
    }

    /// Encodes what `compositor` holds as frame number `pts` and hands every
    /// finished packet to `sink`. That can be packets of earlier frames.
    ///
    /// An encoder that reads the textures themselves gets the picture only
    /// with the next call, or with `go_on`. By then the card has drawn it.
    /// Waiting for the card here instead costs a game frame rate: its work is
    /// held up each time, for the picture and again for the encoder.
    pub fn encode(&mut self, compositor: &Compositor, pts: i64, sink: &mut impl FnMut(i64, bool, &[u8])) -> Result<(), String> {
        if !self.reads_texture {
            // CUDA waits for the picture by itself, and the encoder for CUDA.
            let turn = self.session.count % self.session.inputs.len();
            let input = &self.session.inputs[turn];
            self.cuda.copy_texture(self.context, self.textures[0], input.address, input.pitch, self.size.0 as usize * 4, self.size.1 as usize)?;
            return self.cuda.within(self.context, || self.session.encode(turn, self.size, pts, sink));
        }
        let turn = compositor.give();
        let drawn = compositor.mark().ok_or("the graphics card does not finish a picture")?;
        self.go_on(sink)?;
        self.held_back = Some(HeldBack { turn, pts, drawn });
        Ok(())
    }

    /// Whether the last picture is held back until the next call.
    pub fn holds_back(&self) -> bool {
        self.reads_texture
    }

    /// Hands the picture that is held back to the encoder. Waits for the card
    /// only if that has not drawn it yet, which it has one frame later unless
    /// a game keeps it very busy.
    pub fn go_on(&mut self, sink: &mut impl FnMut(i64, bool, &[u8])) -> Result<(), String> {
        let Some(picture) = self.held_back.take() else { return Ok(()) };
        if !picture.drawn.awaited(DRAWN_WITHIN) {
            return Err("the graphics card does not finish a picture".to_string());
        }
        self.cuda.within(self.context, || self.session.encode(picture.turn, self.size, picture.pts, sink))
    }

    /// Whether the card has drawn the picture that is held back. Waits for
    /// that no longer than `within`. True also without such a picture.
    pub fn held_back_is_drawn(&self, within: Duration) -> bool {
        self.held_back.as_ref().is_none_or(|picture| picture.drawn.awaited(within))
    }

    /// Leaves the picture that is held back out of the video. It is the last
    /// one that `compositor` drew, and the next one goes over it: with a
    /// texture left out of its turn, a later picture would be drawn over one
    /// that the encoder still works on.
    pub fn forget_held_back(&mut self, compositor: &Compositor) {
        if self.held_back.take().is_some() {
            compositor.take_back();
        }
    }

    /// Hands what the encoder still has to `sink`.
    pub fn finish(&mut self, sink: &mut impl FnMut(i64, bool, &[u8])) -> Result<(), String> {
        self.go_on(sink)?;
        self.cuda.within(self.context, || {
            while !self.session.under_way.is_empty() {
                self.session.take_oldest(sink)?;
            }
            Ok(())
        })
    }
}

impl Session {
    /// Starts the encoder on the card of `context`, and returns the headers
    /// of the video.
    fn open(&mut self, context: *mut c_void, wish: &Wish, name: &str) -> Result<Vec<u8>, String> {
        let mut asked = sys::NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS {
            version: sys::NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER,
            deviceType: sys::NV_ENC_DEVICE_TYPE_CUDA,
            device: context,
            apiVersion: sys::NVENCAPI_VERSION,
            ..Default::default()
        };
        let guid = wish.codec.guid();
        // SAFETY: every structure has the version that the header gives it
        // and lives until the call is over. The library writes no more than
        // the size that it is told of.
        unsafe {
            let open = self.api.functions.nvEncOpenEncodeSessionEx.ok_or("NVIDIA's encoder library cannot open an encoder")?;
            let mut encoder = std::ptr::null_mut();
            let opened = open(&mut asked, &mut encoder);
            // It has to be closed even if it did not open.
            self.encoder = encoder;
            self.api.check(encoder, opened, "cannot open the encoder")?;

            let (mut room, mut count) = (0, 0);
            call!(self, nvEncGetEncodeGUIDCount(&mut room), "cannot ask for the codecs of the encoder")?;
            let mut has = vec![sys::GUID::default(); room as usize];
            call!(self, nvEncGetEncodeGUIDs(has.as_mut_ptr(), room, &mut count), "cannot ask for the codecs of the encoder")?;
            has.truncate(count as usize);
            offered(&has, wish.codec, name)?;

            let mut preset = sys::NV_ENC_PRESET_CONFIG { version: sys::NV_ENC_PRESET_CONFIG_VER, ..Default::default() };
            preset.presetCfg.version = sys::NV_ENC_CONFIG_VER;
            call!(self, nvEncGetEncodePresetConfigEx(guid, sys::NV_ENC_PRESET_P4_GUID, sys::NV_ENC_TUNING_INFO_HIGH_QUALITY, &mut preset), "cannot ask for the settings of the encoder")?;
            let config = &mut preset.presetCfg;
            settings::apply(config, wish);
            let mut start = settings::start(config, wish);
            call!(self, nvEncInitializeEncoder(&mut start), "cannot start the encoder")?;
            // The copies are in there too, so the encoder waits for them.
            let at: *mut sys::NV_ENC_CUSTREAM_PTR = &mut *self.stream;
            call!(self, nvEncSetIOCudaStreams(at.cast(), at.cast()), "cannot set up the encoder")?;

            for _ in 0..AT_ONCE {
                let mut buffer = sys::NV_ENC_CREATE_BITSTREAM_BUFFER { version: sys::NV_ENC_CREATE_BITSTREAM_BUFFER_VER, ..Default::default() };
                call!(self, nvEncCreateBitstreamBuffer(&mut buffer), "cannot get memory for the video")?;
                self.buffers.push(buffer.bitstreamBuffer);
            }

            let mut headers = vec![0; sys::NV_MAX_SEQ_HDR_LEN as usize];
            let mut length = 0;
            let mut asked = sys::NV_ENC_SEQUENCE_PARAM_PAYLOAD {
                version: sys::NV_ENC_SEQUENCE_PARAM_PAYLOAD_VER,
                inBufferSize: sys::NV_MAX_SEQ_HDR_LEN,
                spsppsBuffer: headers.as_mut_ptr().cast(),
                outSPSPPSPayloadSize: &mut length,
                ..Default::default()
            };
            call!(self, nvEncGetSequenceParams(&mut asked), "cannot get the headers of the video")?;
            headers.truncate(length as usize);
            Ok(headers)
        }
    }

    /// Lets the encoder know the memory of the last input.
    fn register(&mut self, kind: sys::NV_ENC_INPUT_RESOURCE_TYPE, memory: *mut c_void, size: (u32, u32), pitch: usize) -> Result<(), String> {
        let mut asked = sys::NV_ENC_REGISTER_RESOURCE {
            version: sys::NV_ENC_REGISTER_RESOURCE_VER,
            resourceType: kind,
            width: size.0,
            height: size.1,
            pitch: pitch as u32,
            resourceToRegister: memory,
            // The byte order of the texture. The encoder turns it into
            // brightness and colors by itself.
            bufferFormat: sys::NV_ENC_BUFFER_FORMAT_ABGR,
            bufferUsage: sys::NV_ENC_INPUT_IMAGE,
            ..Default::default()
        };
        // SAFETY: the memory stays until the encoder is closed.
        unsafe { call!(self, nvEncRegisterResource(&mut asked), "the encoder cannot read the picture")? };
        if let Some(input) = self.inputs.last_mut() {
            input.registered = asked.registeredResource;
        }
        Ok(())
    }

    /// Has the picture in input number `turn` encoded as frame number `pts`,
    /// and hands the oldest packet to `sink` once the encoder works on
    /// `AT_ONCE` pictures.
    fn encode(&mut self, turn: usize, size: (u32, u32), pts: i64, sink: &mut impl FnMut(i64, bool, &[u8])) -> Result<(), String> {
        self.send(turn, size, pts)?;
        while self.under_way.len() >= AT_ONCE {
            self.take_oldest(sink)?;
        }
        Ok(())
    }

    /// Has the picture in input number `turn` encoded as frame number `pts`.
    /// A buffer has to be free.
    fn send(&mut self, turn: usize, size: (u32, u32), pts: i64) -> Result<(), String> {
        let buffer = self.count % self.buffers.len();
        let input = &mut self.inputs[turn];
        if input.uses == 0 {
            input.mapped = sys::NV_ENC_MAP_INPUT_RESOURCE { version: sys::NV_ENC_MAP_INPUT_RESOURCE_VER, registeredResource: input.registered, ..Default::default() };
            // SAFETY: the input is registered, and not mapped.
            unsafe { call!(self, nvEncMapInputResource(&mut input.mapped), "the encoder cannot reach the picture")? };
        }
        // From here on the input is unmapped with the last picture that uses
        // it, also if the encoder refuses this one.
        input.uses += 1;
        let key = self.keys.is_due(pts) | std::mem::take(&mut self.starts_over);
        let mut picture = sys::NV_ENC_PIC_PARAMS {
            version: sys::NV_ENC_PIC_PARAMS_VER,
            inputWidth: size.0,
            inputHeight: size.1,
            inputPitch: if input.pitch == 0 { size.0 * 4 } else { input.pitch as u32 },
            encodePicFlags: if key { sys::NV_ENC_PIC_FLAG_FORCEIDR } else { 0 },
            frameIdx: self.count as u32,
            inputTimeStamp: pts as u64,
            inputBuffer: input.mapped.mappedResource,
            outputBitstream: self.buffers[buffer],
            bufferFmt: input.mapped.mappedBufferFmt,
            pictureStruct: sys::NV_ENC_PIC_STRUCT_FRAME,
            ..Default::default()
        };
        // One slice for each frame, which every picture has to say again.
        match self.codec {
            Codec::H264 => picture.codecPicParams.h264PicParams = sys::NV_ENC_PIC_PARAMS_H264 { sliceMode: 3, sliceModeData: 1, ..Default::default() },
            Codec::Hevc => picture.codecPicParams.hevcPicParams = sys::NV_ENC_PIC_PARAMS_HEVC { sliceMode: 3, sliceModeData: 1, ..Default::default() },
            Codec::Av1 => {}
        }
        // SAFETY: the input is mapped and the buffer is free, and both stay
        // until the picture is taken.
        let sent = unsafe { call!(self, nvEncEncodePicture(&mut picture), "the encoder refused a picture") };
        if let Err(error) = sent {
            let _ = self.unmap(turn);
            return Err(error);
        }
        self.under_way.push_back((turn, buffer));
        self.count += 1;
        Ok(())
    }

    /// Waits for the oldest picture and hands its packet to `sink`.
    fn take_oldest(&mut self, sink: &mut impl FnMut(i64, bool, &[u8])) -> Result<(), String> {
        let Some(&(turn, buffer)) = self.under_way.front() else { return Ok(()) };
        let mut video = sys::NV_ENC_LOCK_BITSTREAM { version: sys::NV_ENC_LOCK_BITSTREAM_VER, outputBitstream: self.buffers[buffer], ..Default::default() };
        // SAFETY: the encoder writes to the buffer, and the packet is read
        // only until the buffer is unlocked.
        unsafe {
            call!(self, nvEncLockBitstream(&mut video), "the encoder failed")?;
            let key = video.pictureType == sys::NV_ENC_PIC_TYPE_IDR;
            let pts = video.outputTimeStamp as i64;
            if key {
                self.keys.came(pts);
            }
            sink(pts, key, std::slice::from_raw_parts(video.bitstreamBufferPtr.cast(), video.bitstreamSizeInBytes as usize));
            call!(self, nvEncUnlockBitstream(self.buffers[buffer]), "the encoder failed")?;
        }
        self.under_way.pop_front();
        self.unmap(turn)
    }

    /// Takes note that one picture less uses input number `turn`.
    fn unmap(&mut self, turn: usize) -> Result<(), String> {
        let input = &mut self.inputs[turn];
        input.uses -= 1;
        if input.uses > 0 {
            return Ok(());
        }
        // SAFETY: the input is mapped, and no picture needs it any more.
        unsafe { call!(self, nvEncUnmapInputResource(input.mapped.mappedResource), "the encoder does not let go of a picture") }
    }

    /// Tells the encoder that no more pictures follow.
    fn end(&mut self) -> Result<(), String> {
        let mut end = sys::NV_ENC_PIC_PARAMS { version: sys::NV_ENC_PIC_PARAMS_VER, encodePicFlags: sys::NV_ENC_PIC_FLAG_EOS, ..Default::default() };
        // SAFETY: the encoder is open.
        unsafe { call!(self, nvEncEncodePicture(&mut end), "the encoder failed at the end") }
    }

    /// Frees all that `open` and `register` got, as far as they came.
    fn close(&mut self) {
        if self.encoder.is_null() {
            return;
        }
        // Nothing can be done about a failure here, and closing the encoder
        // frees what is left.
        if self.count > 0 {
            let _ = self.end();
        }
        // SAFETY: each is freed once, and none is used afterwards.
        unsafe {
            for input in &self.inputs {
                if input.uses > 0 {
                    let _ = call!(self, nvEncUnmapInputResource(input.mapped.mappedResource), "");
                }
                if !input.registered.is_null() {
                    let _ = call!(self, nvEncUnregisterResource(input.registered), "");
                }
            }
            for buffer in &self.buffers {
                let _ = call!(self, nvEncDestroyBitstreamBuffer(*buffer), "");
            }
            let _ = call!(self, nvEncDestroyEncoder(), "");
        }
        self.encoder = std::ptr::null_mut();
    }
}

impl Drop for Nvenc {
    fn drop(&mut self) {
        // The encoder goes first: it may still hold the texture.
        let _ = self.cuda.within(self.context, || {
            self.session.close();
            Ok(())
        });
        for input in self.session.inputs.iter().filter(|input| input.address != 0) {
            self.cuda.free(self.context, input.address);
        }
        for texture in &self.textures {
            if self.reads_texture {
                self.cuda.release_texture(self.context, *texture);
            } else {
                self.cuda.unregister_texture(self.context, *texture);
            }
        }
        self.cuda.close_context(self.context);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoder::{Encoder, FFmpeg};
    use crate::mux::Writer;
    use crate::ring::Packet;
    use nvr_core::inputs::Compositor as _;

    #[test]
    fn a_codec_that_the_card_lacks_is_named() {
        let has = [sys::NV_ENC_CODEC_H264_GUID, sys::NV_ENC_CODEC_HEVC_GUID];
        assert_eq!(offered(&has, Codec::Hevc, "hevc"), Ok(()));
        assert_eq!(offered(&has, Codec::Av1, "av1").unwrap_err(), "this graphics card cannot record av1 video, try another codec");
    }

    /// Runs on the card in `NVR_TEST_CARD`, such as `/dev/dri/card1`.
    #[test]
    #[ignore = "needs a graphics card"]
    fn every_picture_comes_back_as_video() {
        let Ok(card) = std::env::var("NVR_TEST_CARD") else { return };
        let mut compositor = Compositor::new(&card, (1280, 720), (1280, 720)).unwrap();
        for codec in ["h264", "hevc", "av1"] {
            for reads_texture in [true, false] {
                let config = Config { codec: codec.to_string(), ..Config::default() };
                let mut nvenc = Nvenc::open(&config, &mut compositor, 60, reads_texture).unwrap();
                // SAFETY: the parameters live until the end of the statement.
                assert!(unsafe { (*nvenc.params().unwrap().as_ptr()).extradata_size } > 0);
                // As if the picture stood still for half a second.
                let given: Vec<i64> = (0..150).filter(|pts| !(60..90).contains(pts)).collect();
                let mut got = Vec::new();
                let mut sink = |pts: i64, key: bool, data: &[u8]| got.push((pts, key, data.len()));
                for pts in &given {
                    compositor.draw_test_pattern(*pts as u64);
                    nvenc.encode(&compositor, *pts, &mut sink).unwrap();
                }
                nvenc.finish(&mut sink).unwrap();
                assert!(nvenc.session.under_way.is_empty());
                assert_eq!(got.iter().map(|(pts, ..)| *pts).collect::<Vec<_>>(), given, "{codec}");
                assert!(got.iter().all(|(.., bytes)| *bytes > 0));
                let keys: Vec<i64> = got.iter().filter(|(_, key, _)| *key).map(|(pts, ..)| *pts).collect();
                assert_eq!(keys, [0, 120], "{codec}");
            }
        }
    }

    /// The picture that shows whether the encoder works is not in the video.
    #[test]
    #[ignore = "needs a graphics card"]
    fn the_encoder_starts_without_a_copy_and_with_a_key_frame() {
        let Ok(card) = std::env::var("NVR_TEST_CARD") else { return };
        let mut compositor = Compositor::new(&card, (1366, 768), (1366, 768)).unwrap();
        for codec in ["h264", "hevc", "av1"] {
            let mut nvenc = Nvenc::start(&Config { codec: codec.to_string(), ..Config::default() }, &mut compositor, 60).unwrap();
            assert!(nvenc.reads_texture && nvenc.session.inputs.len() == AT_ONCE + 1);
            let mut got = Vec::new();
            for pts in 0..150 {
                compositor.draw_test_pattern(pts as u64);
                nvenc.encode(&compositor, pts, &mut |pts, key, _: &[u8]| got.push((pts, key))).unwrap();
            }
            nvenc.finish(&mut |pts, key, _: &[u8]| got.push((pts, key))).unwrap();
            assert_eq!(got, (0..150).map(|pts| (pts, pts % 120 == 0)).collect::<Vec<_>>(), "{codec}");
        }
    }

    /// A picture from the screen is checked one frame later, and left out
    /// if it may show more than the game.
    #[test]
    #[ignore = "needs a graphics card"]
    fn a_picture_that_is_held_back_can_be_left_out() {
        let Ok(card) = std::env::var("NVR_TEST_CARD") else { return };
        let mut compositor = Compositor::new(&card, (1280, 720), (1280, 720)).unwrap();
        let mut nvenc = Nvenc::start(&Config::default(), &mut compositor, 60).unwrap();
        assert!(nvenc.holds_back() && nvenc.held_back_is_drawn(Duration::ZERO));
        let mut got = Vec::new();
        let mut sink = |pts: i64, _: bool, _: &[u8]| got.push(pts);
        for pts in 0..40 {
            compositor.draw_test_pattern(pts as u64);
            nvenc.encode(&compositor, pts, &mut sink).unwrap();
            assert!(nvenc.held_back_is_drawn(Duration::from_secs(5)));
            match pts {
                10 | 11 | 25 => nvenc.forget_held_back(&compositor),
                // A frame without a picture: the one before it goes on.
                30 => nvenc.go_on(&mut sink).unwrap(),
                _ => {}
            }
        }
        nvenc.finish(&mut sink).unwrap();
        assert_eq!(got, (0..40).filter(|pts| ![10, 11, 25].contains(pts)).collect::<Vec<_>>());
    }

    /// Films the same moving picture with the texture, with copies of it and
    /// with FFmpeg, and writes the films to the folder in `NVR_TEST_OUT`.
    #[test]
    #[ignore = "needs a graphics card"]
    fn writes_the_same_film_with_both() {
        let (Ok(path), Ok(out)) = (std::env::var("NVR_TEST_CARD"), std::env::var("NVR_TEST_OUT")) else { return };
        let card = crate::card::Card::new(&path);
        // Detail that changes all the time, so that the bit rate matters.
        let (wide, high) = (1200usize, 380usize);
        let mut seed = 1u32;
        let details: Vec<Vec<u32>> = (0..7).map(|_| {
            let blocks: Vec<u32> = (0..wide / 4 * high / 4).map(|_| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); seed >> 8 | 0xff00_0000 }).collect();
            (0..wide * high).map(|at| blocks[at / wide / 4 * (wide / 4) + at % wide / 4]).collect()
        }).collect();
        for (width, height) in [(2560, 1440), (1366, 768)] {
            let mut compositor = Compositor::new(&path, (width, height), (width, height)).unwrap();
            for codec in ["h264", "hevc", "av1"] {
                let config = Config { codec: codec.to_string(), ..Config::default() };
                for way in ["texture", "copy", "ffmpeg"] {
                    let mut encoder = match way {
                        "ffmpeg" => Encoder::FFmpeg(Box::new(FFmpeg::new(&config, &card, &compositor, 60).unwrap())),
                        _ => Encoder::Own(Box::new(Nvenc::open(&config, &mut compositor, 60, way == "texture").unwrap())),
                    };
                    let mut packets = Vec::new();
                    for pts in 0..600 {
                        compositor.draw_test_pattern(pts as u64);
                        compositor.draw_over(Some((&details[pts as usize / 3 % 7], [0, 0, wide, high])), (wide as i32, high as i32), (pts as i32 % 100, height as i32 / 2));
                        encoder.encode(Some(&mut compositor), pts, |pts, key, data| packets.push(Packet { time_us: pts * 1_000_000 / 60, pts, duration: 1, key, data: data.into() })).unwrap();
                    }
                    let file = std::path::Path::new(&out).join(format!("{codec}-{height}-{way}.mp4"));
                    let mut writer = Writer::open(&packets[0], &encoder.params().unwrap(), 60, &[], &file, false).unwrap();
                    packets.iter().for_each(|packet| writer.video(packet).unwrap());
                    writer.finish().unwrap();
                }
            }
        }
    }

    /// The encoder reads a picture some time after it is told of it. It must
    /// not find the next one there.
    #[test]
    #[ignore = "needs a graphics card"]
    fn no_picture_shows_a_later_one() {
        let (Ok(path), Ok(out)) = (std::env::var("NVR_TEST_CARD"), std::env::var("NVR_TEST_OUT")) else { return };
        // At the pace of a recording, for a test beside a busy card.
        let paced = std::env::var_os("NVR_TEST_PACED").is_some();
        let card = crate::card::Card::new(&path);
        let (width, height) = (1366, 768);
        let mut compositor = Compositor::new(&path, (width, height), (width, height)).unwrap();
        let mut wrong = Vec::new();
        for way in ["texture", "copy", "ffmpeg"] {
            let mut encoder = match way {
                "ffmpeg" => Encoder::FFmpeg(Box::new(FFmpeg::new(&Config::default(), &card, &compositor, 60).unwrap())),
                _ => Encoder::Own(Box::new(Nvenc::open(&Config::default(), &mut compositor, 60, way == "texture").unwrap())),
            };
            let mut packets = Vec::new();
            let start = std::time::Instant::now();
            for pts in 0..600 {
                if paced {
                    std::thread::sleep((start + Duration::from_micros(pts as u64 * 16_667)).saturating_duration_since(std::time::Instant::now()));
                }
                compositor.draw_test_pattern(pts as u64);
                encoder.encode(Some(&mut compositor), pts, |pts, key, data| packets.push(Packet { time_us: pts * 1_000_000 / 60, pts, duration: 1, key, data: data.into() })).unwrap();
            }
            let file = std::path::Path::new(&out).join(format!("order-{way}.mp4"));
            let mut writer = Writer::open(&packets[0], &encoder.params().unwrap(), 60, &[], &file, false).unwrap();
            packets.iter().for_each(|packet| writer.video(packet).unwrap());
            writer.finish().unwrap();
            // One row of every picture. The bar in it is bright.
            let decoded = std::process::Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(&file).args(["-vf", &format!("crop={width}:2:0:20,format=gray"), "-f", "rawvideo", "-"]).output().unwrap().stdout;
            let rows: Vec<&[u8]> = decoded.chunks(width as usize * 2).collect();
            assert_eq!(rows.len(), packets.len());
            let bar = |pts: usize| pts * 8 % (width - width / 8) as usize;
            let late: Vec<usize> = (0..rows.len()).filter(|pts| rows[*pts].iter().position(|pixel| *pixel > 110).is_none_or(|at| at.abs_diff(bar(*pts)) > 2)).collect();
            eprintln!("{way}: {} of {} pictures show another one", late.len(), rows.len());
            if !late.is_empty() {
                wrong.push(way);
            }
        }
        assert!(wrong.is_empty(), "wrong pictures by {wrong:?}");
    }

    /// Memory of this process in KiB.
    fn memory() -> i64 {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        status.lines().find_map(|line| line.strip_prefix("VmRSS:")?.trim().strip_suffix(" kB")?.parse().ok()).unwrap()
    }

    /// Memory of all cards that programs use, in MiB.
    fn card_memory() -> i64 {
        let told = std::process::Command::new("nvidia-smi").args(["--query-gpu=memory.used", "--format=csv,noheader,nounits"]).output().unwrap();
        String::from_utf8(told.stdout).unwrap().trim().parse().unwrap()
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn a_hundred_sessions_leave_nothing_behind() {
        let Ok(card) = std::env::var("NVR_TEST_CARD") else { return };
        let mut compositor = Compositor::new(&card, (1366, 768), (1366, 768)).unwrap();
        let mut early = (0, 0);
        for session in 0..100 {
            let mut nvenc = Nvenc::open(&Config::default(), &mut compositor, 60, session % 2 == 0).unwrap();
            for pts in 0..5 {
                compositor.draw_test_pattern(pts as u64);
                nvenc.encode(&compositor, pts, &mut |_, _, _| ()).unwrap();
            }
            // Some end in the middle of their work.
            if session % 3 == 0 {
                nvenc.finish(&mut |_, _, _| ()).unwrap();
            }
            drop(nvenc);
            if session == 10 {
                early = (memory(), card_memory());
            }
        }
        let late = (memory(), card_memory());
        eprintln!("this process: {} to {} KiB, the card: {} to {} MiB", early.0, late.0, early.1, late.1);
        assert!(late.0 - early.0 < 5 * 1024);
    }
}
