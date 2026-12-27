//! The input overlay as a video file of its own, for people who edit their
//! clips. Many editors do not find a second video track inside a clip. While something is recorded, only what the overlay shows is noted.
//! The video is drawn and encoded once, when a clip is saved.

use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;

use super::Shown;
use super::layout::Layout;
use super::picture::{self, Still};
use crate::config::Colors;
use crate::ffi::{self, check, drain};
use crate::mux::{self, CodecParams};
use crate::ring::{Packet, Snapshot};

/// The colour behind the keys, which an editor can make see-through. None of
/// the keys is drawn in it unless the player picks it.
const BEHIND: [u32; 3] = [0x00, 0xff, 0x00];
/// What the inside of a key that is not held is filled with.
const INSIDE: u32 = 0x05;
/// How often there is a frame that an editor can jump to, in seconds.
const KEY_EVERY_SECS: i32 = 2;

/// Encoders that can make the track, the one that takes the least from a
/// running game first. Not every build of FFmpeg has each, and not every
/// computer runs it.
const ENCODERS: [(&std::ffi::CStr, &[(&std::ffi::CStr, &std::ffi::CStr)]); 3] = [
    (c"h264_nvenc", &[(c"preset", c"p1"), (c"rc", c"constqp"), (c"qp", c"20")]),
    (c"libx264", &[(c"preset", c"ultrafast"), (c"crf", c"18")]),
    (c"mpeg4", &[(c"qscale", c"")]),
];

/// The file that holds the keys of `clip`. It stands next to it in a folder.
fn beside(clip: &Path) -> PathBuf {
    let mut name = clip.file_stem().unwrap_or_default().to_os_string();
    name.push("_keys.mp4");
    clip.with_file_name(name)
}

/// Writes the video of the keys beside `clip`, which holds `snapshot`. It has
/// the same length, so that both start together in an editor. Does nothing if
/// the overlay was never on in the clip.
pub fn save(snapshot: &Snapshot, fps: u32, frame_height: u32, layout: &Arc<Layout>, colors: Colors, clip: &Path) -> Result<(), String> {
    let Some(track) = encode(snapshot, fps, frame_height, layout, colors) else { return Ok(()) };
    let (params, video) = track?;
    mux::write(&Snapshot { video, audio: Vec::new(), inputs: Vec::new() }, &params, fps, &[], &beside(clip))
}

/// The track for `snapshot`, a clip of `fps` frames a second that are
/// `frame_height` pixels high: one frame for each of the clip, with the keys of
/// `layout`. `None` if the overlay was never on in it.
fn encode(snapshot: &Snapshot, fps: u32, frame_height: u32, layout: &Arc<Layout>, colors: Colors) -> Option<Result<(CodecParams, Vec<Packet>), String>> {
    let (first, last) = (snapshot.video.first()?.time_us, snapshot.video.last()?.time_us);
    let seen = |index: usize| {
        let until = snapshot.inputs.get(index + 1).map_or(i64::MAX, |(time, _)| *time);
        snapshot.inputs[index].1.is_some() && snapshot.inputs[index].0 <= last && until > first
    };
    if !(0..snapshot.inputs.len()).any(seen) {
        return None;
    }
    let mut problem = "no encoder for it in this FFmpeg".to_string();
    for (name, options) in ENCODERS {
        match encode_with(name, options, snapshot, fps, frame_height, layout, colors) {
            Ok(track) => return Some(Ok(track)),
            Err(error) => problem = error,
        }
    }
    Some(Err(problem))
}

/// An encoder and what goes through it, freed when dropped.
struct Encoder {
    context: *mut ffi::AVCodecContext,
    frame: *mut ffi::AVFrame,
    packet: *mut ffi::AVPacket,
    /// The pixels that the frame holds, unless it is still `blank`.
    shown: Vec<u32>,
    blank: bool,
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: each was allocated by its counterpart or is null, and is
        // freed once.
        unsafe {
            ffi::av_packet_free(&mut self.packet);
            ffi::av_frame_free(&mut self.frame);
            ffi::avcodec_free_context(&mut self.context);
        }
    }
}

impl Encoder {
    fn open(name: &std::ffi::CStr, options: &[(&std::ffi::CStr, &std::ffi::CStr)], size: (usize, usize), fps: u32) -> Result<Self, String> {
        // The encoders take even sizes only.
        let (width, height) = (size.0.next_multiple_of(2), size.1.next_multiple_of(2));
        // SAFETY: every pointer is checked before it is used, and the context
        // is set up before it is opened.
        unsafe {
            let codec = ffi::avcodec_find_encoder_by_name(name.as_ptr());
            if codec.is_null() {
                return Err(format!("this FFmpeg has no {}", name.to_string_lossy()));
            }
            let encoder = Self { context: ffi::avcodec_alloc_context3(codec), frame: ffi::av_frame_alloc(), packet: ffi::av_packet_alloc(), shown: vec![0; size.0 * size.1], blank: true };
            if encoder.context.is_null() || encoder.frame.is_null() || encoder.packet.is_null() {
                return Err("out of memory".to_string());
            }
            let context = &mut *encoder.context;
            (context.width, context.height) = (width as i32, height as i32);
            context.time_base = ffi::AVRational { num: 1, den: fps as i32 };
            context.framerate = ffi::AVRational { num: fps as i32, den: 1 };
            context.pix_fmt = ffi::AV_PIX_FMT_YUV420P;
            context.gop_size = KEY_EVERY_SECS * fps as i32;
            context.max_b_frames = 0;
            // One slow thread, so that a game keeps the others.
            context.thread_count = 1;
            context.flags |= ffi::AV_CODEC_FLAG_GLOBAL_HEADER as i32;
            context.color_range = ffi::AVCOL_RANGE_MPEG;
            context.colorspace = ffi::AVCOL_SPC_BT709;
            context.color_primaries = ffi::AVCOL_PRI_BT709;
            context.color_trc = ffi::AVCOL_TRC_BT709;
            for (key, value) in options {
                if *key == c"qscale" {
                    context.flags |= ffi::AV_CODEC_FLAG_QSCALE as i32;
                    context.global_quality = 118 * 3; // FF_QP2LAMBDA
                    continue;
                }
                check(ffi::av_opt_set(context.priv_data, key.as_ptr(), value.as_ptr(), 0), "cannot set up the encoder of the input track")?;
            }
            check(ffi::avcodec_open2(context, codec, ptr::null_mut()), "cannot open the encoder of the input track")?;

            let frame = &mut *encoder.frame;
            (frame.width, frame.height, frame.format) = (width as i32, height as i32, ffi::AV_PIX_FMT_YUV420P as i32);
            check(ffi::av_frame_get_buffer(frame, 0), "cannot get memory for the input track")?;
            Ok(encoder)
        }
    }

    /// Makes `pixels`, rows of `stride`, the picture of the next frames. Only
    /// what differs from the picture before is worked out again: most of the
    /// time that is the line of the mouse.
    fn fill(&mut self, pixels: &[u32], stride: usize) -> Result<(), String> {
        // SAFETY: the frame has its three planes in the size it says, and
        // nobody else reads them once they are writable.
        unsafe {
            check(ffi::av_frame_make_writable(self.frame), "cannot get memory for the input track")?;
            let frame = &*self.frame;
            let width = frame.width as usize;
            let rows = pixels.chunks(2 * stride).zip(self.shown.chunks(2 * stride));
            for (pair, (new, old)) in rows.enumerate() {
                if new == old && !self.blank {
                    continue;
                }
                // The columns that changed in either of the two rows. Colours
                // are kept for squares of two by two pixels.
                let differ = |x: usize| self.blank || new[x] != old[x] || (stride + x < new.len() && new[stride + x] != old[stride + x]);
                let from = (0..stride).find(|x| differ(*x)).unwrap_or(0) / 2;
                let to = (0..stride).rev().find(|x| differ(*x)).map_or(0, |x| x / 2 + 1);
                let row = |plane: usize, y: usize, length: usize| std::slice::from_raw_parts_mut(frame.data[plane].add(y * frame.linesize[plane] as usize), length);
                let (upper, lower) = (row(0, 2 * pair, width), row(0, 2 * pair + 1, width));
                let (blues, reds) = (row(1, pair, width / 2), row(2, pair, width / 2));
                for column in from..to {
                    let (mut blue_sum, mut red_sum) = (0, 0);
                    for (line, start) in [(&mut *upper, 0), (&mut *lower, stride)] {
                        for x in [2 * column, 2 * column + 1] {
                            let pixel = if x < stride { new.get(start + x).copied().unwrap_or_default() } else { 0 };
                            let [red, green, blue] = over(pixel).map(|value| value as i32);
                            line[x] = (16 + ((11966 * red + 40254 * green + 4064 * blue + 32768) >> 16)) as u8;
                            blue_sum += -6596 * red - 22189 * green + 28785 * blue;
                            red_sum += 28785 * red - 26145 * green - 2640 * blue;
                        }
                    }
                    blues[column] = (128 + ((blue_sum / 4 + 32768) >> 16)) as u8;
                    reds[column] = (128 + ((red_sum / 4 + 32768) >> 16)) as u8;
                }
            }
        }
        self.shown.copy_from_slice(pixels);
        self.blank = false;
        Ok(())
    }

    /// Encodes the picture as frame `pts`, or ends the stream with `None`.
    fn send(&mut self, pts: Option<i64>, packets: &mut Vec<Packet>) -> Result<(), String> {
        // SAFETY: the encoder is open, and null is how a stream is ended.
        unsafe {
            let frame = match pts {
                Some(pts) => {
                    (*self.frame).pts = pts;
                    self.frame
                }
                None => ptr::null_mut(),
            };
            check(ffi::avcodec_send_frame(self.context, frame), "cannot encode the input track")?;
            let base = (*self.context).time_base;
            drain(self.context, self.packet, "cannot encode the input track", |packet, data| {
                let key = packet.flags & ffi::AV_PKT_FLAG_KEY as i32 != 0;
                let time_us = packet.pts * 1_000_000 * i64::from(base.num) / i64::from(base.den);
                packets.push(Packet { time_us, pts: packet.pts, duration: 1, key, data: data.into() });
            })
        }
    }
}

/// A pixel of the overlay, as red, green and blue, over the colour behind it.
/// The game would show through a key that is not held. Here it is solid, or
/// an editor would take that colour out of the keys as well.
fn over(pixel: u32) -> [u32; 3] {
    let alpha = pixel >> 24;
    let inside = alpha.min(picture::COVER);
    let rest = 255 - alpha;
    let mut mixed = BEHIND;
    for (value, shift) in mixed.iter_mut().zip([16, 8, 0]) {
        let under = (INSIDE * inside + *value * (picture::COVER - inside)) / picture::COVER;
        *value = ((pixel >> shift & 0xff) + under * rest / 255).min(255);
    }
    mixed
}

fn encode_with(name: &std::ffi::CStr, options: &[(&std::ffi::CStr, &std::ffi::CStr)], snapshot: &Snapshot, fps: u32, frame_height: u32, layout: &Arc<Layout>, colors: Colors) -> Result<(CodecParams, Vec<Packet>), String> {
    let mut still = Still::new(layout.clone(), frame_height, colors);
    let (width, height) = still.size();
    let mut encoder = Encoder::open(name, options, (width, height), fps)?;
    // SAFETY: the context is open and stays so.
    let params = unsafe { CodecParams::from_context(encoder.context) }?;
    let (mut pixels, mut packets) = (Vec::new(), Vec::with_capacity(snapshot.video.len()));
    let (mut next, mut shown, mut drawn): (usize, Option<Shown>, Option<Option<Shown>>) = (0, None, None);
    for frame in &snapshot.video {
        while let Some((_, now)) = snapshot.inputs.get(next).filter(|(time, _)| *time <= frame.time_us) {
            (shown, next) = (*now, next + 1);
        }
        if drawn != Some(shown) {
            match shown {
                // Noted while another layout was in use, perhaps.
                Some(shown) => still.picture(&mut pixels, layout.seen(shown), colors),
                None => {
                    pixels.clear();
                    pixels.resize(width * height, 0);
                }
            }
            encoder.fill(&pixels, width)?;
            drawn = Some(shown);
        }
        encoder.send(Some(frame.pts), &mut packets)?;
    }
    encoder.send(None, &mut packets)?;
    if packets.len() != snapshot.video.len() {
        return Err(format!("the input track has {} frames, not {}", packets.len(), snapshot.video.len()));
    }
    Ok((params, packets))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn built_in() -> Arc<Layout> {
        Arc::new(Layout::built_in())
    }

    /// A clip whose video is not looked at, in which W is held in the middle.
    fn snapshot(frames: i64, fps: i64) -> Snapshot {
        let time = |frame: i64| frame * 1_000_000 / fps;
        // The clip starts later than the recording did.
        let video = (100..100 + frames).map(|pts| Packet { time_us: time(pts), pts, duration: 1, key: pts == 100, data: Arc::from([0u8; 1]) }).collect();
        let shown = |inputs| Some(Shown { inputs, motion: [0, 0] });
        let w = nvr_input_helper::bit(17).unwrap();
        let inputs = vec![(0, shown(0)), (time(100 + frames / 3), shown(w)), (time(100 + frames * 2 / 3), shown(0))];
        Snapshot { video, audio: Vec::new(), inputs }
    }

    #[test]
    fn every_encoder_gives_a_frame_for_each_of_the_clip() {
        let mut worked = 0;
        for (name, options) in ENCODERS {
            let clip = snapshot(90, 60);
            match encode_with(name, options, &clip, 60, 1080, &built_in(), Colors::STANDARD) {
                Ok((_, packets)) => {
                    worked += 1;
                    assert!(packets[0].key && packets.iter().zip(&clip.video).all(|(one, other)| one.pts == other.pts), "{name:?}");
                }
                Err(error) => eprintln!("{name:?}: {error}"),
            }
        }
        assert!(worked > 0);
    }

    #[test]
    fn a_clip_without_the_overlay_gets_no_track() {
        let mut clip = snapshot(30, 60);
        clip.inputs = Vec::new();
        assert!(encode(&clip, 60, 1080, &built_in(), Colors::STANDARD).is_none());
        clip.inputs = vec![(0, Some(Shown { inputs: 0, motion: [0, 0] })), (1, None)];
        assert!(encode(&clip, 60, 1080, &built_in(), Colors::STANDARD).is_none(), "it was turned off before the clip begins");
    }

    #[test]
    fn keys_are_solid_and_what_is_around_them_is_the_colour_behind() {
        assert_eq!(over(0), BEHIND);
        assert_eq!(over(0xffff2e88), [0xff, 0x2e, 0x88]);
        let inside = over(picture::COVER << 24);
        assert!(inside.iter().all(|value| *value <= INSIDE), "{inside:?}");
    }

    #[test]
    fn a_picture_is_the_same_whatever_was_shown_before() {
        // An odd size, as in a video of 1440 pixels height.
        let size = (587, 293);
        let picture = |seed: usize| (0..size.0 * size.1).map(|at| if at * 7 % 1000 < seed { 0xffff2e88 } else { 0x9e030303 }).collect::<Vec<u32>>();
        let planes = |encoder: &Encoder| {
            // SAFETY: the frame has its planes in the size it says.
            unsafe {
                let frame = &*encoder.frame;
                let plane = |index: usize, w: i32, h: i32| (0..h).flat_map(|y| std::slice::from_raw_parts(frame.data[index].add((y * frame.linesize[index]) as usize), w as usize).to_vec()).collect::<Vec<u8>>();
                [plane(0, frame.width, frame.height), plane(1, frame.width / 2, frame.height / 2), plane(2, frame.width / 2, frame.height / 2)]
            }
        };
        // Not on the card: only the pixels count here, and the driver of
        // NVIDIA can crash when an encoder closes without a picture.
        let open = || ENCODERS[1..].iter().find_map(|(name, options)| Encoder::open(name, options, size, 60).ok()).unwrap();
        let (mut one, mut other) = (open(), open());
        for seed in [0, 3, 700, 2] {
            one.fill(&picture(seed), size.0).unwrap();
        }
        other.fill(&picture(2), size.0).unwrap();
        assert!(planes(&one) == planes(&other));
    }

    #[cfg(not(windows))]
    #[test]
    fn the_keys_get_a_file_beside_the_clip() {
        let mut snapshot = snapshot(90, 30);
        let folder = std::env::temp_dir().join(format!("nvr-keys-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let clip = folder.join("Replay_1.5.mp4");
        save(&snapshot, 30, 1080, &built_in(), Colors::STANDARD, &clip).unwrap();
        let output = std::process::Command::new("ffprobe")
            .args(["-v", "error", "-count_packets", "-show_entries", "stream=codec_type,height,nb_read_packets,start_time:stream_disposition=default", "-of", "compact"])
            .arg(folder.join("Replay_1.5_keys.mp4"))
            .output();
        let files = std::fs::read_dir(&folder).unwrap().count();
        // A clip without the overlay gets no such file.
        snapshot.inputs.clear();
        save(&snapshot, 30, 1080, &built_in(), Colors::STANDARD, &folder.join("other.mp4")).unwrap();
        let later = std::fs::read_dir(&folder).unwrap().count();
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!((files, later), (1, 1));
        let text = String::from_utf8(output.unwrap().stdout).unwrap();
        let streams: Vec<&str> = text.lines().filter(|line| line.starts_with("stream|")).collect();
        assert_eq!(streams.len(), 1, "{text}");
        for part in ["codec_type=video", "height=220|", "start_time=0.000000|", "nb_read_packets=90", "default=1"] {
            assert!(streams[0].contains(part), "{part} is not in {text}");
        }
    }

    /// Says how long a clip of five minutes takes, with `cargo test -- --ignored`.
    #[test]
    #[ignore = "measures"]
    fn five_minutes_are_measured() {
        for (height, moving) in [(1080, true), (1440, true), (2160, true)] {
            let mut clip = snapshot(18_000, 60);
            if moving {
                clip.inputs = clip.video.iter().map(|frame| (frame.time_us, Some(Shown { inputs: (frame.pts / 9 % 1024) as u128, motion: [(frame.pts % 64) as i8, 9] }))).collect();
            }
            for (name, options) in ENCODERS {
                let start = std::time::Instant::now();
                let size = encode_with(name, options, &clip, 60, height, &built_in(), Colors::STANDARD).map(|(_, packets)| packets.iter().map(|packet| packet.data.len()).sum::<usize>());
                eprintln!("{name:?} at {height}, moving {moving}: {:?}, {size:?} bytes", start.elapsed());
            }
        }
    }
}
