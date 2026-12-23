//! AAC encoding of one audio track into the replay buffer. The encoder and the
//! packing of samples into its frames are Linux's `audio.rs`.

use std::ptr;
use std::sync::Arc;

use crate::ffi::{self, check};
use crate::recorder::{AUDIO_SAMPLE_RATE, CodecParams, Shared};
use crate::ring::Packet;

const RATE: i64 = AUDIO_SAMPLE_RATE as i64;
const CHANNELS: usize = 2;
const BIT_RATE: i64 = 160_000;

struct Encoder {
    context: *mut ffi::AVCodecContext,
    frame: *mut ffi::AVFrame,
    packet: *mut ffi::AVPacket,
    /// Sample frames per encoded packet.
    frame_size: usize,
}

impl Encoder {
    fn new() -> Result<Self, String> {
        // SAFETY: FFmpeg objects are created, configured and checked in the
        // order its API requires. `encoder` frees whatever exists on error.
        unsafe {
            // By name, because only FFmpeg's own AAC encoder takes float input.
            let codec = ffi::avcodec_find_encoder_by_name(c"aac".as_ptr());
            if codec.is_null() {
                return Err("this FFmpeg build has no AAC encoder".to_string());
            }
            let mut encoder = Self { context: ffi::avcodec_alloc_context3(codec), frame: ptr::null_mut(), packet: ptr::null_mut(), frame_size: 0 };
            let context = encoder.context;
            if context.is_null() {
                return Err("out of memory".to_string());
            }
            (*context).sample_fmt = ffi::AV_SAMPLE_FMT_FLTP;
            (*context).sample_rate = RATE as i32;
            ffi::av_channel_layout_default(&mut (*context).ch_layout, CHANNELS as i32);
            (*context).bit_rate = BIT_RATE;
            (*context).time_base = ffi::AVRational { num: 1, den: RATE as i32 };
            // MP4 needs the stream headers up front, not inside the packets.
            (*context).flags |= ffi::AV_CODEC_FLAG_GLOBAL_HEADER as i32;
            check(ffi::avcodec_open2(context, codec, ptr::null_mut()), "cannot start the AAC encoder")?;
            encoder.frame_size = (*context).frame_size as usize;

            encoder.frame = ffi::av_frame_alloc();
            let frame = encoder.frame;
            if frame.is_null() {
                return Err("out of memory".to_string());
            }
            (*frame).format = ffi::AV_SAMPLE_FMT_FLTP as i32;
            (*frame).sample_rate = RATE as i32;
            (*frame).nb_samples = encoder.frame_size as i32;
            check(ffi::av_channel_layout_copy(&mut (*frame).ch_layout, &(*context).ch_layout), "cannot set up audio frame")?;
            check(ffi::av_frame_get_buffer(frame, 0), "cannot allocate audio frame")?;
            encoder.packet = ffi::av_packet_alloc();
            if encoder.packet.is_null() {
                return Err("out of memory".to_string());
            }
            Ok(encoder)
        }
    }

    /// Encodes exactly one frame of interleaved samples that starts at timeline
    /// position `pts`. Hands the position, duration and bytes of every
    /// finished packet to `sink`.
    fn encode(&mut self, interleaved: &[f32], pts: i64, mut sink: impl FnMut(i64, i64, &[u8])) -> Result<(), String> {
        assert_eq!(interleaved.len(), self.frame_size * CHANNELS);
        // SAFETY: the frame holds `frame_size` float samples per channel plane,
        // and is made private to this encoder before it is written.
        unsafe {
            check(ffi::av_frame_make_writable(self.frame), "cannot reuse audio frame")?;
            for channel in 0..CHANNELS {
                let plane = std::slice::from_raw_parts_mut((*self.frame).data[channel] as *mut f32, self.frame_size);
                for (out, samples) in plane.iter_mut().zip(interleaved.chunks_exact(CHANNELS)) {
                    *out = samples[channel];
                }
            }
            (*self.frame).pts = pts;
            check(ffi::avcodec_send_frame(self.context, self.frame), "audio encoder rejected a frame")?;
            loop {
                let code = ffi::avcodec_receive_packet(self.context, self.packet);
                if code == ffi::AVERROR_EAGAIN || code == ffi::AVERROR_EOF {
                    return Ok(());
                }
                check(code, "audio encoder failed")?;
                let packet = &*self.packet;
                sink(packet.pts, packet.duration, std::slice::from_raw_parts(packet.data, packet.size as usize));
                ffi::av_packet_unref(self.packet);
            }
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: each pointer is either null or owned by this struct.
        unsafe {
            ffi::av_packet_free(&mut self.packet);
            ffi::av_frame_free(&mut self.frame);
            ffi::avcodec_free_context(&mut self.context);
        }
    }
}

/// One audio track: a gapless timeline of samples that starts with the
/// recording.
pub struct Track {
    index: usize,
    encoder: Encoder,
    /// Interleaved samples that wait for a full encoder frame.
    pending: Vec<f32>,
    /// Timeline position of the end of `pending`, in sample frames since the
    /// recording started.
    position: i64,
    shared: Arc<Shared>,
}

impl Track {
    pub fn new(index: usize, shared: Arc<Shared>) -> Result<Self, String> {
        Ok(Self { index, encoder: Encoder::new()?, pending: Vec::new(), position: 0, shared })
    }

    /// The samples that follow the ones appended before, interleaved stereo.
    /// Whole frames only: half a one would swap the channels from then on.
    pub fn append(&mut self, samples: &[f32]) -> Result<(), String> {
        debug_assert!(samples.len().is_multiple_of(CHANNELS), "half a sample frame");
        self.pending.extend_from_slice(samples);
        self.position += (samples.len() / CHANNELS) as i64;
        let frame_len = self.encoder.frame_size * CHANNELS;
        let mut used = 0;
        while self.pending.len() - used >= frame_len {
            let pts = self.position - ((self.pending.len() - used) / CHANNELS) as i64;
            let (index, shared) = (self.index, &self.shared);
            self.encoder.encode(&self.pending[used..used + frame_len], pts, |pts, duration, data| {
                let packet = Packet { time_us: pts * 1_000_000 / RATE, pts, duration, key: true, data: Arc::from(data) };
                shared.ring.lock().unwrap().push_audio(index, packet);
            })?;
            used += frame_len;
        }
        self.pending.drain(..used);
        Ok(())
    }

    /// What a clip needs to know about the track's stream.
    pub fn params(&self) -> Result<CodecParams, String> {
        // SAFETY: the context is open for as long as the encoder exists.
        unsafe { CodecParams::from_context(self.encoder.context) }
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;
    use std::sync::atomic::{AtomicBool, AtomicIsize};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use super::*;
    use crate::ring::Ring;

    /// A buffer with one audio track. It keeps sound only from the first
    /// picture on, so this one is from before the encoder's first packet.
    fn shared() -> Arc<Shared> {
        let mut ring = Ring::new(300, 1);
        ring.push_video(Packet { time_us: -1_000_000, pts: 0, duration: 1, key: true, data: Arc::from([0u8; 1]) });
        Arc::new(Shared {
            ring: Mutex::new(ring),
            stop: AtomicBool::new(false),
            start: Instant::now(),
            target: Mutex::new(Vec::new()),
            window: AtomicIsize::new(0),
            has_picture: AtomicBool::new(false),
            fullscreen: AtomicBool::new(false),
            frozen: AtomicBool::new(false),
            restart_now: AtomicBool::new(false),
        })
    }

    /// The tone at sample frame `position`: a different one on each side.
    fn tone(position: i64, channel: usize) -> f32 {
        let hertz = [440.0, 1000.0][channel];
        (0.5 * (TAU * hertz * position as f64 / RATE as f64).sin()) as f32
    }

    /// Appends the tone in blocks of uneven size and returns its packets.
    fn encode_tone(track: &mut Track, frames: i64) -> Vec<Packet> {
        let mut position = 0;
        for size in [1, 479, 1024, 3000, 7, 960].into_iter().cycle() {
            let end = (position + size).min(frames);
            let block: Vec<f32> = (position..end).flat_map(|at| [tone(at, 0), tone(at, 1)]).collect();
            track.append(&block).unwrap();
            position = end;
            if position == frames {
                break;
            }
        }
        track.shared.ring.lock().unwrap().snapshot().audio.remove(0)
    }

    /// The left and right samples of every packet, each at its packet's pts.
    fn decode(params: &CodecParams, packets: &[Packet]) -> Vec<(i64, f32, f32)> {
        let mut sound = Vec::new();
        // SAFETY: a decoder is opened with the track's parameters, fed packets
        // with the padding FFmpeg asks for, and freed with everything it used.
        // The AAC decoder gives planar floats, checked before they are read.
        unsafe {
            let codec = ffi::avcodec_find_decoder((*params.as_ptr()).codec_id);
            let mut context = ffi::avcodec_alloc_context3(codec);
            check(ffi::avcodec_parameters_to_context(context, params.as_ptr()), "parameters").unwrap();
            check(ffi::avcodec_open2(context, codec, ptr::null_mut()), "decoder").unwrap();
            let mut frame = ffi::av_frame_alloc();
            let mut packet = ffi::av_packet_alloc();
            for stored in packets {
                check(ffi::av_new_packet(packet, stored.data.len() as i32), "packet").unwrap();
                std::slice::from_raw_parts_mut((*packet).data, stored.data.len()).copy_from_slice(&stored.data);
                check(ffi::avcodec_send_packet(context, packet), "send").unwrap();
                ffi::av_packet_unref(packet);
                check(ffi::avcodec_receive_frame(context, frame), "receive").unwrap();
                assert_eq!((*frame).format, ffi::AV_SAMPLE_FMT_FLTP as i32);
                assert_eq!((*frame).ch_layout.nb_channels, CHANNELS as i32);
                let samples = (*frame).nb_samples as usize;
                let left = std::slice::from_raw_parts((*frame).data[0] as *const f32, samples);
                let right = std::slice::from_raw_parts((*frame).data[1] as *const f32, samples);
                sound.extend((0..samples).map(|at| (stored.pts + at as i64, left[at], right[at])));
            }
            ffi::av_packet_free(&mut packet);
            ffi::av_frame_free(&mut frame);
            ffi::avcodec_free_context(&mut context);
        }
        sound
    }

    #[test]
    fn packets_follow_each_other_from_the_start_of_the_recording() {
        let mut track = Track::new(0, shared()).unwrap();
        let packets = encode_tone(&mut track, RATE);
        // 46 full frames; the encoder holds one back as its delay, which puts
        // the first packet one frame before the recording.
        assert_eq!(packets.len(), (RATE / 1024) as usize - 1);
        for (number, packet) in packets.iter().enumerate() {
            let pts = (number as i64 - 1) * 1024;
            assert_eq!((packet.pts, packet.duration, packet.key), (pts, 1024, true), "packet {number}");
            assert_eq!(packet.time_us, pts * 1_000_000 / RATE);
        }
    }

    #[test]
    fn the_decoded_sound_is_the_tone_at_its_time() {
        let mut track = Track::new(0, shared()).unwrap();
        let packets = encode_tone(&mut track, RATE);
        let sound = decode(&track.params().unwrap(), &packets);
        // The encoder needs some samples to settle at the very start.
        let settled: Vec<_> = sound.iter().filter(|&&(position, ..)| position >= 4096).collect();
        assert!(settled.len() > 40_000);
        for channel in 0..CHANNELS {
            let error: f64 = settled.iter().map(|&&(position, left, right)| f64::from([left, right][channel] - tone(position, channel)).powi(2)).sum();
            // The tone itself has an RMS of 0.35.
            let rms = (error / settled.len() as f64).sqrt();
            assert!(rms < 0.02, "channel {channel} is off by {rms}");
        }
    }
}
