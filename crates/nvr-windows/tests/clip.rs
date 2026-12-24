//! The shared MP4 writer, run on Windows.

use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr;

use nvr_windows::ffi::{self, check};
use nvr_windows::mux;
use nvr_windows::mux::CodecParams;
use nvr_windows::ring::{Packet, Snapshot};

const FPS: u32 = 30;
const FRAMES: i64 = 60;

/// A folder of its own for one run, removed with it.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Encodes black frames with libx264, as the replay buffer would hold them.
fn black_video() -> (Vec<Packet>, CodecParams) {
    // SAFETY: the encoder is set up, fed and drained in the order libavcodec
    // requires. The frame's planes are filled only within their line size and
    // height, and packet data is copied before the packet is reused.
    unsafe {
        // libx264 reports its statistics into the test output otherwise.
        ffi::av_log_set_level(ffi::AV_LOG_ERROR as i32);
        let codec = ffi::avcodec_find_encoder_by_name(c"libx264".as_ptr());
        assert!(!codec.is_null(), "this FFmpeg has no libx264");
        let mut context = ffi::avcodec_alloc_context3(codec);
        (*context).width = 320;
        (*context).height = 240;
        (*context).pix_fmt = ffi::AV_PIX_FMT_YUV420P;
        (*context).time_base = ffi::AVRational { num: 1, den: FPS as i32 };
        // Without B-frames the decoding order is the presentation order.
        (*context).max_b_frames = 0;
        // MP4 wants the stream headers in the parameters, not in the packets.
        (*context).flags |= ffi::AV_CODEC_FLAG_GLOBAL_HEADER as i32;
        check(ffi::avcodec_open2(context, codec, ptr::null_mut()), "cannot open libx264").unwrap();

        let mut frame = ffi::av_frame_alloc();
        (*frame).format = ffi::AV_PIX_FMT_YUV420P as i32;
        (*frame).width = 320;
        (*frame).height = 240;
        check(ffi::av_frame_get_buffer(frame, 0), "cannot allocate a frame").unwrap();
        for (plane, height, value) in [(0, 240, 16u8), (1, 120, 128), (2, 120, 128)] {
            ptr::write_bytes((*frame).data[plane], value, (*frame).linesize[plane] as usize * height);
        }

        let mut packet = ffi::av_packet_alloc();
        let mut video = Vec::new();
        for pts in (0..FRAMES).map(Some).chain([None]) {
            let input = match pts {
                Some(pts) => {
                    (*frame).pts = pts;
                    frame
                }
                None => ptr::null_mut(),
            };
            check(ffi::avcodec_send_frame(context, input), "cannot encode").unwrap();
            loop {
                let code = ffi::avcodec_receive_packet(context, packet);
                if code == ffi::AVERROR_EAGAIN || code == ffi::AVERROR_EOF {
                    break;
                }
                check(code, "cannot encode").unwrap();
                video.push(Packet {
                    time_us: (*packet).pts * 1_000_000 / FPS as i64,
                    pts: (*packet).pts,
                    duration: 1,
                    key: (*packet).flags & ffi::AV_PKT_FLAG_KEY as i32 != 0,
                    data: std::slice::from_raw_parts((*packet).data, (*packet).size as usize).into(),
                });
                ffi::av_packet_unref(packet);
            }
        }
        let params = CodecParams::from_context(context).unwrap();
        ffi::av_packet_free(&mut packet);
        ffi::av_frame_free(&mut frame);
        ffi::avcodec_free_context(&mut context);
        (video, params)
    }
}

/// Number of streams in the file, and of frames in its first one.
fn read_back(path: &Path) -> (u32, i64) {
    let name = CString::new(path.to_str().unwrap()).unwrap();
    // SAFETY: the input is opened before it is read, and closed once.
    unsafe {
        let mut input = ptr::null_mut();
        let format: *const ffi::AVInputFormat = ptr::null();
        check(ffi::avformat_open_input(&mut input, CStr::as_ptr(&name), format, ptr::null_mut()), "cannot open the clip").unwrap();
        let found = ((*input).nb_streams, (**(*input).streams).nb_frames);
        ffi::avformat_close_input(&mut input);
        found
    }
}

#[test]
fn a_clip_in_a_folder_with_any_letters_is_written() {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = Folder(std::env::temp_dir().join(format!("renver-clip-{}-{nanos}", std::process::id())));
    let dir = root.0.join("Zoë").join("ポケモン Pokémon");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.mp4");

    let (video, params) = black_video();
    mux::write(&Snapshot { video, audio: Vec::new(), inputs: Vec::new() }, &params, FPS, &[], None, &path).unwrap();

    assert!(std::fs::metadata(&path).unwrap().len() > 1024);
    let files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(files, ["a.mp4"]);
    assert_eq!(read_back(&path), (1, FRAMES));
}
