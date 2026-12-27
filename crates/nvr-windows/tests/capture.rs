//! Records a real window and looks at the clip.

mod common;

use std::ffi::CString;
use std::io::Write;
use std::path::Path;
use std::ptr;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use common::{Folder, PATIENCE, TestWindow, alone};
use nvr_windows::config::{Config, Theme};
use nvr_windows::ffi::{self, check};
use nvr_windows::{displays, log};
use nvr_windows::processes;
use nvr_windows::recorder::Recorder;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, SendInput};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

/// The colours of `examples/test-window.rs`, in its order.
const COLOURS: [[f64; 3]; 6] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 1.0, 0.0], [1.0, 0.0, 1.0], [0.0, 1.0, 1.0]];

/// How long the clip is meant to be.
const LENGTH: Duration = Duration::from_secs(5);

/// One frame of a clip: its middle in YUV, and the brightness of the middle of
/// its left edge.
struct Seen {
    centre: [u8; 3],
    edge: u8,
}

struct Clip {
    streams: u32,
    secs: f64,
    fps: f64,
    frames: Vec<Seen>,
}

/// Records the test window for five seconds and reads the clip. Also returns
/// how many windows were captured one after the other.
fn record(args: &[&str]) -> (Clip, usize) {
    record_while(args, Config::default(), |_| std::thread::sleep(LENGTH))
}

/// As `record`, for as long as `during` takes with the window's process.
fn record_while(args: &[&str], config: Config, during: impl FnOnce(u32)) -> (Clip, usize) {
    record_from(args, config, false, during)
}

/// The same with `whole` from the display and not from the window.
fn record_from(args: &[&str], config: Config, whole: bool, during: impl FnOnce(u32)) -> (Clip, usize) {
    let _alone = alone();
    // For the size of the test window in real pixels.
    // SAFETY: concerns this thread only, which ends with the test.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let folder = Folder::new("capture");
    log::init(&folder.0.join("renver.log"));
    let mut window = TestWindow::open(&common::test_window(), args);
    let config = Config { fps: 30, bitrate_mbps: 5, output_dir: folder.0.to_str().unwrap().to_string(), audio_tracks: Vec::new(), ..config };

    let game = [window.0.id()];
    let recorder = Recorder::start(&config, if whole { &[] } else { &game }, whole, Arc::new(|_| {})).unwrap();
    // Only now do the seconds of the window's changes count, so that they fall
    // into the clip however long the start took.
    window.0.stdin.as_mut().unwrap().write_all(b"\n").unwrap();
    during(window.0.id());
    let windows = std::fs::read_to_string(folder.0.join("renver.log")).unwrap().matches("recording window").count();
    let (sender, saved) = mpsc::channel();
    recorder.save("Test window", None, true, move |result| drop(sender.send(result)));
    let saved = saved.recv_timeout(PATIENCE);
    let alive = recorder.is_alive();
    recorder.stop();

    let path = saved.expect("the save never ended").unwrap();
    assert!(alive, "the recording ended by itself");
    let clips: Vec<_> = std::fs::read_dir(folder.0.join("Test window")).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(clips, [path.clone()]);
    (read(&path), windows)
}

/// Decodes the clip at `path`.
fn read(path: &Path) -> Clip {
    let name = CString::new(path.to_str().unwrap()).unwrap();
    let mut frames = Vec::new();
    // SAFETY: the clip is opened, read and decoded in the order FFmpeg
    // requires. Pixels are read within the decoded picture. A failed check
    // ends the test, and what is not freed then goes with the process.
    unsafe {
        let mut input = ptr::null_mut();
        check(ffi::avformat_open_input(&mut input, name.as_ptr(), ptr::null(), ptr::null_mut()), "cannot open the clip").unwrap();
        check(ffi::avformat_find_stream_info(input, ptr::null_mut()), "cannot read the clip").unwrap();
        let stream = *(*input).streams;
        let codec = ffi::avcodec_find_decoder((*(*stream).codecpar).codec_id);
        let mut context = ffi::avcodec_alloc_context3(codec);
        check(ffi::avcodec_parameters_to_context(context, (*stream).codecpar), "cannot set up the decoder").unwrap();
        check(ffi::avcodec_open2(context, codec, ptr::null_mut()), "cannot open the decoder").unwrap();
        let mut packet = ffi::av_packet_alloc();
        let mut frame = ffi::av_frame_alloc();
        loop {
            let more = ffi::av_read_frame(input, packet) >= 0;
            // Without another packet the decoder gives what it still holds.
            check(ffi::avcodec_send_packet(context, if more { packet } else { ptr::null() }), "cannot decode").unwrap();
            while ffi::avcodec_receive_frame(context, frame) >= 0 {
                let picture = &*frame;
                assert_eq!(picture.format, ffi::AV_PIX_FMT_YUV420P as i32);
                let pixel = |plane: usize, x: i32, y: i32| *picture.data[plane].offset(y as isize * picture.linesize[plane] as isize + x as isize);
                let (x, y) = (picture.width / 2, picture.height / 2);
                frames.push(Seen { centre: [pixel(0, x, y), pixel(1, x / 2, y / 2), pixel(2, x / 2, y / 2)], edge: pixel(0, 2, y) });
            }
            if !more {
                break;
            }
            ffi::av_packet_unref(packet);
        }
        let (base, rate) = ((*stream).time_base, (*stream).avg_frame_rate);
        let clip = Clip {
            streams: (*input).nb_streams,
            secs: (*stream).duration as f64 * f64::from(base.num) / f64::from(base.den),
            fps: f64::from(rate.num) / f64::from(rate.den),
            frames,
        };
        ffi::av_frame_free(&mut frame);
        ffi::av_packet_free(&mut packet);
        ffi::avcodec_free_context(&mut context);
        ffi::avformat_close_input(&mut input);
        clip
    }
}

/// Which of the test window's colours this is, in the limited range of BT.709.
fn colour(centre: [u8; 3]) -> Option<usize> {
    COLOURS.iter().position(|[red, green, blue]| {
        let luma = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
        let expected = [16.0 + 219.0 * luma, 128.0 + 224.0 * (blue - luma) / 1.8556, 128.0 + 224.0 * (red - luma) / 1.5748];
        centre.iter().zip(expected).all(|(&value, expected)| (f64::from(value) - expected).abs() < 12.0)
    })
}

/// Checks that the clip is one of five seconds in which the window's colours
/// follow each other without a stop.
fn check_clip(clip: &Clip) {
    assert_eq!(clip.streams, 1);
    assert!((4.5..=5.5).contains(&clip.secs), "the clip has {} s", clip.secs);

    // Black before the first picture. After that a new window may show for a
    // moment what it had before its first colour.
    let first = clip.frames.iter().position(|frame| colour(frame.centre).is_some()).expect("no colour of the window in the clip");
    let (before, after) = clip.frames.split_at(first);
    assert!(before.iter().all(|frame| frame.centre[0] < 24), "not black before the first picture");
    let strange: Vec<_> = after.iter().map(|frame| frame.centre).filter(|&centre| colour(centre).is_none()).collect();
    assert!(strange.len() <= 3, "colours the window does not have: {strange:?}");

    let mut runs: Vec<(usize, usize)> = Vec::new();
    for found in after.iter().filter_map(|frame| colour(frame.centre)) {
        match runs.last_mut() {
            Some((colour, frames)) if *colour == found => *frames += 1,
            _ => runs.push((found, 1)),
        }
    }
    assert!(runs.len() >= 3, "too few colours: {runs:?}");
    // While a new window is searched one colour can pass unseen, but the
    // colours never go back.
    let in_order = runs.windows(2).all(|pair| (1..=2).contains(&((pair[1].0 + COLOURS.len() - pair[0].0) % COLOURS.len())));
    assert!(in_order, "colours out of order: {runs:?}");
    // Each stays for a second. One that stays longer is a picture that was
    // repeated because the capture had stopped.
    let longest = runs.iter().map(|run| run.1).max().unwrap() as f64 / clip.fps;
    assert!(longest < 2.5, "a picture stood still for {longest} s: {runs:?}");
}

/// Whether the picture stands between black bars at its sides.
fn upright(frame: &Seen) -> bool {
    frame.edge < 24
}

#[test]
#[ignore = "needs Direct3D"]
fn without_a_window_nothing_is_recorded_in_its_place() {
    let _alone = alone();
    let folder = Folder::new("capture");
    log::init(&folder.0.join("renver.log"));
    let config = Config { fps: 30, output_dir: folder.0.to_str().unwrap().to_string(), audio_tracks: Vec::new(), ..Config::default() };
    let recorder = Recorder::start(&config, &[], false, Arc::new(|text| panic!("{text}"))).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let (sender, saved) = mpsc::channel();
    recorder.save("Test window", None, true, move |result| drop(sender.send(result)));
    assert_eq!(saved.recv_timeout(PATIENCE).unwrap().unwrap_err(), "the game's window has not been captured yet");
    // The frames are there all the same, all black.
    assert!(!recorder.status().contains(" 0 of "), "{}", recorder.status());
    assert!(recorder.is_alive());
    recorder.stop();
    assert!(!folder.0.join("Test window").exists());
}

#[test]
#[ignore = "needs Direct3D"]
fn a_window_becomes_a_clip() {
    let (clip, windows) = record(&[]);
    check_clip(&clip);
    assert_eq!(windows, 1);
    // A window wider than the monitor's shape reaches both sides.
    assert!(!upright(clip.frames.last().unwrap()));
}

#[test]
#[ignore = "needs Direct3D"]
fn a_whole_display_is_recorded_with_what_is_on_it() {
    let display = displays::pick(None).unwrap().display.name;
    for monitor in [None, Some(display)] {
        // Larger than the display, so that its middle is the window wherever
        // Windows opens it.
        let config = Config { monitor, ..Config::default() };
        let (clip, windows) = record_from(&["--size", "6000x4000"], config, true, |_| std::thread::sleep(LENGTH));
        assert_eq!(windows, 0, "nothing is known about the window");
        let mut seen: Vec<[u8; 3]> = clip.frames.iter().map(|frame| frame.centre).collect();
        seen.dedup();
        assert!(seen.iter().filter(|centre| colour(**centre).is_some()).count() >= 3, "too few colours of the window: {seen:?}");
    }
}

#[test]
#[ignore = "needs Direct3D"]
fn no_other_display_is_recorded_for_a_missing_one() {
    let _alone = alone();
    let config = Config { monitor: Some("SAM0000#gone".to_string()), audio_tracks: Vec::new(), ..Config::default() };
    let error = Recorder::start(&config, &[], true, Arc::new(|text| panic!("{text}"))).err().unwrap();
    assert_eq!(error, "the display that was chosen is off or not connected");
}

#[test]
#[ignore = "needs Direct3D"]
fn a_resized_window_stays_in_the_same_clip() {
    let (clip, windows) = record(&["--resize-after", "2"]);
    check_clip(&clip);
    assert_eq!(windows, 1);
    let first = clip.frames.iter().find(|frame| colour(frame.centre).is_some()).unwrap();
    assert!(!upright(first), "the clip does not show the old size");
    assert!(upright(clip.frames.last().unwrap()), "the clip does not show the new size");
}

#[test]
#[ignore = "needs Direct3D"]
fn a_new_window_of_the_game_stays_in_the_same_clip() {
    let (clip, windows) = record(&["--reopen-after", "2"]);
    check_clip(&clip);
    assert_eq!(windows, 2, "the new window did not come while the clip was recorded");
}

/// The space bar, by its place on the keyboard.
fn send_space(down: bool) {
    let flags = if down { KEYEVENTF_SCANCODE } else { KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP };
    let key = INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wScan: 57, dwFlags: flags, ..Default::default() } } };
    // SAFETY: the size is that of the struct.
    assert_eq!(unsafe { SendInput(&[key], size_of::<INPUT>() as i32) }, 1);
}

#[test]
#[ignore = "needs a desktop"]
fn a_held_key_is_in_the_clip() {
    // On a monitor of 16 to 9 this puts the middle of the frame on the space
    // bar, next to its text.
    let config = Config { input_overlay: true, input_overlay_position: [54, 40], input_overlay_theme: Theme::Custom, ..Config::default() };
    let (clip, _) = record_while(&[], config, |pid| {
        let window = processes::windows().iter().find(|window| window.pid == pid).map(|window| HWND(window.id as *mut _)).unwrap();
        let start = Instant::now();
        while !common::bring_to_front(window) && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_secs(2));
        // SAFETY: takes nothing.
        assert_eq!(unsafe { GetForegroundWindow() }, window, "the test window is not in front");
        send_space(true);
        std::thread::sleep(Duration::from_secs(1));
        send_space(false);
        std::thread::sleep(Duration::from_secs(2));
    });
    // The pink of the custom theme, ff2e88, in the limited range of BT.709.
    let pink = [99.0, 146.0, 216.0];
    let held: Vec<bool> = clip.frames.iter().map(|frame| frame.centre.iter().zip(pink).all(|(&value, pink)| (f64::from(value) - pink).abs() < 12.0)).collect();
    let shown = held.iter().filter(|held| **held).count();
    assert!((25..=35).contains(&shown), "a key held for a second shows in {shown} frames of 30 a second");
    let first = held.iter().position(|held| *held).unwrap();
    assert!(held[first..first + shown].iter().all(|held| *held), "the key flickers");
}
