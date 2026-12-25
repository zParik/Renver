//! Writes a snapshot of the replay buffer to an MP4 file.

use std::ffi::CString;
use std::path::Path;
use std::ptr;

use crate::ffi::{self, check};
use crate::ring::{Packet, Snapshot};

pub const AUDIO_SAMPLE_RATE: u32 = 48_000;

/// Owned codec parameters of one encoded stream.
pub struct CodecParams(*mut ffi::AVCodecParameters);

// SAFETY: the parameters are immutable after creation and only ever read.
unsafe impl Send for CodecParams {}
unsafe impl Sync for CodecParams {}

impl CodecParams {
    /// # Safety
    /// `context` must point to a codec context that is not freed meanwhile.
    pub unsafe fn from_context(context: *const ffi::AVCodecContext) -> Result<Self, String> {
        // SAFETY: the caller vouches for `context`, and the parameters are
        // checked before they are filled in.
        unsafe {
            let params = Self(ffi::avcodec_parameters_alloc());
            if params.0.is_null() {
                return Err("out of memory".to_string());
            }
            ffi::check(ffi::avcodec_parameters_from_context(params.0, context), "cannot read stream parameters")?;
            Ok(params)
        }
    }

    pub fn as_ptr(&self) -> *const ffi::AVCodecParameters {
        self.0
    }
}

impl Drop for CodecParams {
    fn drop(&mut self) {
        // SAFETY: allocated by `avcodec_parameters_alloc` and freed once.
        unsafe { ffi::avcodec_parameters_free(&mut self.0) }
    }
}

/// One audio track of the clip: its title and codec parameters.
pub struct AudioTrack<'a> {
    pub title: &'a str,
    pub params: &'a CodecParams,
}

struct Output(*mut ffi::AVFormatContext);

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: the context is owned by this struct and freed once.
        unsafe {
            if !self.0.is_null() {
                if !(*self.0).pb.is_null() {
                    ffi::avio_closep(&mut (*self.0).pb);
                }
                ffi::avformat_free_context(self.0);
            }
        }
    }
}

/// Writes `snapshot` to `path`. The file appears under its final name only
/// once it is complete.
pub fn write(snapshot: &Snapshot, video: &CodecParams, fps: u32, audio: &[AudioTrack], path: &Path) -> Result<(), String> {
    let first = snapshot.video.first().ok_or("nothing recorded yet")?;
    let partial = path.with_extension("mp4.part");
    let result = write_file(snapshot, first, video, fps, audio, &partial);
    match result {
        Ok(()) => std::fs::rename(&partial, path).map_err(|e| format!("cannot write {}: {e}", path.display())),
        Err(e) => {
            let _ = std::fs::remove_file(&partial);
            Err(e)
        }
    }
}

fn write_file(snapshot: &Snapshot, first: &Packet, video: &CodecParams, fps: u32, audio: &[AudioTrack], path: &Path) -> Result<(), String> {
    let mut writer = Writer::open(first, video, fps, audio, path, false)?;
    // Interleave by time, so players never have to seek between tracks.
    let mut next_audio = vec![0usize; audio.len()];
    for packet in &snapshot.video {
        for (track, next) in next_audio.iter_mut().enumerate() {
            while let Some(sound) = snapshot.audio[track].get(*next).filter(|sound| sound.time_us <= packet.time_us) {
                *next += 1;
                writer.sound(track, sound)?;
            }
        }
        writer.video(packet)?;
    }
    writer.finish()
}

/// An MP4 file that is being written.
pub struct Writer {
    output: Output,
    packet: *mut ffi::AVPacket,
    /// Owned by `output`: the video first, then the audio tracks.
    streams: Vec<*mut ffi::AVStream>,
    video_base: ffi::AVRational,
    /// Where the file starts on the scales of the video and of the sound.
    video_start: i64,
    audio_start: i64,
    /// Packets come as they are made, and not in the order of their times.
    live: bool,
}

// SAFETY: the pointers are owned by the writer, and nothing else uses them.
unsafe impl Send for Writer {}

const AUDIO_BASE: ffi::AVRational = ffi::AVRational { num: 1, den: AUDIO_SAMPLE_RATE as i32 };

impl Writer {
    /// Starts the file `path` with the frame `first`. A `live` one takes
    /// packets while they are made, and can be played without `finish`.
    pub fn open(first: &Packet, video: &CodecParams, fps: u32, audio: &[AudioTrack], path: &Path, live: bool) -> Result<Self, String> {
        let name = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| "invalid output path".to_string())?;
        let video_base = ffi::AVRational { num: 1, den: fps as i32 };
        // SAFETY: the muxer is driven in the order libavformat requires.
        unsafe {
            let mut output = Output(ptr::null_mut());
            check(ffi::avformat_alloc_output_context2(&mut output.0, ptr::null(), c"mp4".as_ptr(), name.as_ptr()), "cannot create MP4 writer")?;
            let context = output.0;

            let add_stream = |params: &CodecParams, base: ffi::AVRational| -> Result<*mut ffi::AVStream, String> {
                let stream = ffi::avformat_new_stream(context, ptr::null());
                if stream.is_null() {
                    return Err("out of memory".to_string());
                }
                check(ffi::avcodec_parameters_copy((*stream).codecpar, params.as_ptr()), "cannot describe stream")?;
                (*stream).time_base = base;
                Ok(stream)
            };
            let mut streams = vec![add_stream(video, video_base)?];
            for track in audio {
                let stream = add_stream(track.params, AUDIO_BASE)?;
                let title = CString::new(track.title).unwrap();
                // Players show one of these two as the name of the track.
                for key in [c"title", c"handler_name"] {
                    ffi::av_dict_set(&mut (*stream).metadata, key.as_ptr(), title.as_ptr(), 0);
                }
                streams.push(stream);
            }
            check(ffi::avio_open(&mut (*context).pb, name.as_ptr(), ffi::AVIO_FLAG_WRITE as i32), "cannot create clip file")?;
            let mut options = ptr::null_mut();
            if live {
                // Playable at any time, and an ordinary MP4 once complete.
                ffi::av_dict_set(&mut options, c"movflags".as_ptr(), c"hybrid_fragmented+frag_keyframe".as_ptr(), 0);
            }
            let header = ffi::avformat_write_header(context, &mut options);
            ffi::av_dict_free(&mut options);
            check(header, "cannot write clip header")?;
            let packet = ffi::av_packet_alloc();
            if packet.is_null() {
                return Err("out of memory".to_string());
            }
            // Audio timestamps are in samples.
            let audio_start = first.time_us * AUDIO_SAMPLE_RATE as i64 / 1_000_000;
            Ok(Self { output, packet, streams, video_base, video_start: first.pts, audio_start, live })
        }
    }

    pub fn video(&mut self, packet: &Packet) -> Result<(), String> {
        self.emit(packet, packet.pts - self.video_start, self.video_base, 0)?;
        if self.live && packet.key {
            // What came before this frame is in the file from here on, however
            // little it is. SAFETY: `open` opened the file.
            unsafe { ffi::avio_flush((*self.output.0).pb) };
        }
        Ok(())
    }

    /// Adds sound to the audio track `track`. What began before the first
    /// video frame is cut off.
    pub fn sound(&mut self, track: usize, packet: &Packet) -> Result<(), String> {
        if packet.pts < self.audio_start {
            return Ok(());
        }
        self.emit(packet, packet.pts - self.audio_start, AUDIO_BASE, track + 1)
    }

    fn emit(&mut self, packet: &Packet, pts: i64, base: ffi::AVRational, stream: usize) -> Result<(), String> {
        // SAFETY: the payload outlives the call that borrows it: without a
        // buffer of its own, libavformat copies what it keeps for later.
        unsafe {
            let (context, stream) = (self.output.0, self.streams[stream]);
            let out = &mut *self.packet;
            out.data = packet.data.as_ptr() as *mut u8;
            out.size = packet.data.len() as i32;
            out.pts = pts;
            out.dts = pts;
            out.duration = packet.duration;
            out.stream_index = (*stream).index;
            out.flags = if packet.key { ffi::AV_PKT_FLAG_KEY as i32 } else { 0 };
            ffi::av_packet_rescale_ts(self.packet, base, (*stream).time_base);
            let code = match self.live {
                true => ffi::av_interleaved_write_frame(context, self.packet),
                false => ffi::av_write_frame(context, self.packet),
            };
            check(code, "cannot write clip data").map(|_| ())
        }
    }

    /// Completes the file.
    pub fn finish(self) -> Result<(), String> {
        // SAFETY: the header was written when this was made.
        unsafe { check(ffi::av_write_trailer(self.output.0), "cannot finish clip file").map(|_| ()) }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // SAFETY: allocated in `open` and freed once.
        unsafe { ffi::av_packet_free(&mut self.packet) }
    }
}
