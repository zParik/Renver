//! Writes a snapshot of the replay buffer to an MP4 file.

use std::ffi::{CStr, CString};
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

/// Name of the video track that holds the input overlay.
const INPUTS_TITLE: &CStr = c"Inputs";

/// Writes `snapshot` to `path`, with `inputs` as a second video track that has
/// the same timestamps. The file appears under its final name only
/// once it is complete.
pub fn write(snapshot: &Snapshot, video: &CodecParams, fps: u32, audio: &[AudioTrack], inputs: Option<&(CodecParams, Vec<Packet>)>, path: &Path) -> Result<(), String> {
    let first = snapshot.video.first().ok_or("nothing recorded yet")?;
    let partial = path.with_extension("mp4.part");
    let result = write_file(snapshot, first, video, fps, audio, inputs, &partial);
    match result {
        Ok(()) => std::fs::rename(&partial, path).map_err(|e| format!("cannot write {}: {e}", path.display())),
        Err(e) => {
            let _ = std::fs::remove_file(&partial);
            Err(e)
        }
    }
}

fn write_file(snapshot: &Snapshot, first: &Packet, video: &CodecParams, fps: u32, audio: &[AudioTrack], inputs: Option<&(CodecParams, Vec<Packet>)>, path: &Path) -> Result<(), String> {
    let name = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| "invalid output path".to_string())?;
    let video_base = ffi::AVRational { num: 1, den: fps as i32 };
    let audio_base = ffi::AVRational { num: 1, den: AUDIO_SAMPLE_RATE as i32 };
    // Audio timestamps are in samples. This is where the clip starts on that scale.
    let audio_start = first.time_us * AUDIO_SAMPLE_RATE as i64 / 1_000_000;

    // SAFETY: the muxer is driven in the order libavformat requires, and
    // every packet payload outlives the write call that borrows it.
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
        let video_stream = add_stream(video, video_base)?;
        let mut audio_streams = Vec::new();
        for track in audio {
            let stream = add_stream(track.params, audio_base)?;
            let title = CString::new(track.title).unwrap();
            // Players show one of these two as the name of the track.
            for key in [c"title", c"handler_name"] {
                ffi::av_dict_set(&mut (*stream).metadata, key.as_ptr(), title.as_ptr(), 0);
            }
            audio_streams.push(stream);
        }
        // Last, and not the default one: players show the game.
        let inputs = match inputs {
            Some((params, packets)) => {
                let stream = add_stream(params, video_base)?;
                (*video_stream).disposition |= ffi::AV_DISPOSITION_DEFAULT as i32;
                for key in [c"title", c"handler_name"] {
                    ffi::av_dict_set(&mut (*stream).metadata, key.as_ptr(), INPUTS_TITLE.as_ptr(), 0);
                }
                Some((stream, packets))
            }
            None => None,
        };

        check(ffi::avio_open(&mut (*context).pb, name.as_ptr(), ffi::AVIO_FLAG_WRITE as i32), "cannot create clip file")?;
        check(ffi::avformat_write_header(context, ptr::null_mut()), "cannot write clip header")?;

        let mut av_packet = ffi::av_packet_alloc();
        let emit = |packet: &Packet, pts: i64, base: ffi::AVRational, stream: *mut ffi::AVStream| -> Result<(), String> {
            let out = &mut *av_packet;
            out.data = packet.data.as_ptr() as *mut u8;
            out.size = packet.data.len() as i32;
            out.pts = pts;
            out.dts = pts;
            out.duration = packet.duration;
            out.stream_index = (*stream).index;
            out.flags = if packet.key { ffi::AV_PKT_FLAG_KEY as i32 } else { 0 };
            ffi::av_packet_rescale_ts(av_packet, base, (*stream).time_base);
            check(ffi::av_write_frame(context, av_packet), "cannot write clip data").map(|_| ())
        };

        // Interleave by time, so players never have to seek between tracks.
        let mut next_audio = vec![0usize; audio_streams.len()];
        let mut result = Ok(());
        'video: for (index, packet) in snapshot.video.iter().enumerate() {
            for (track, stream) in audio_streams.iter().enumerate() {
                let packets = &snapshot.audio[track];
                while let Some(sound) = packets.get(next_audio[track]).filter(|sound| sound.time_us <= packet.time_us) {
                    next_audio[track] += 1;
                    // Sound that began before the first video frame is cut off.
                    if sound.pts >= audio_start {
                        result = emit(sound, sound.pts - audio_start, audio_base, *stream);
                        if result.is_err() {
                            break 'video;
                        }
                    }
                }
            }
            result = emit(packet, packet.pts - first.pts, video_base, video_stream);
            if let Some((stream, frame)) = inputs.and_then(|(stream, packets)| Some((stream, packets.get(index)?))) {
                result = result.and_then(|()| emit(frame, frame.pts - first.pts, video_base, stream));
            }
            if result.is_err() {
                break;
            }
        }
        ffi::av_packet_free(&mut av_packet);
        result?;
        check(ffi::av_write_trailer(context), "cannot finish clip file")?;
    }
    Ok(())
}
