//! Records three programs that play a tone each and listens to the clip.
//!
//! To run it on another computer, copy the test program, `test-window.exe` and
//! the FFmpeg DLLs into one folder, and set `RENVER_TEST_SOUND` to 1.

mod common;

use std::f64::consts::TAU;
use std::ffi::{CStr, CString};
use std::path::Path;
use std::ptr;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use common::{Folder, PATIENCE, TestWindow};
use nvr_windows::config::{Config, Track};
use nvr_windows::ffi::{self, check};
use nvr_windows::log;
use nvr_windows::recorder::Recorder;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};

const RATE: usize = 48_000;

/// Which tone belongs to which track, in Hz.
const TONES: [(Track, f64); 3] = [(Track::Game, 440.0), (Track::Discord, 880.0), (Track::Background, 1320.0)];

fn has_output_device() -> bool {
    // SAFETY: COM is initialised before it is used, and stays so until the
    // thread of the test ends.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
        devices.GetDefaultAudioEndpoint(eRender, eConsole).is_ok()
    }
}

#[test]
#[ignore = "needs sound"]
fn each_program_is_in_its_own_track_only() {
    if !has_output_device() {
        assert!(std::env::var("RENVER_TEST_SOUND").as_deref() != Ok("1"), "there is no output device");
        eprintln!("NOT TESTED: there is no output device");
        return;
    }
    // SAFETY: Windows guards its environment, and no other test here uses it.
    unsafe { std::env::set_var("NVR_TEST_ENCODER", "software") };
    // For the size of the test windows in real pixels.
    // SAFETY: concerns this thread only, which ends with the test.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    // First, so that it is removed after the programs in it have ended.
    let folder = Folder::new("tracks");
    log::init(&folder.0.join("renver.log"));
    // All three are started by this test, which stands for Renver itself, so
    // none of them holds another.
    let open = |name: &str, tone: &str| {
        let program = folder.0.join(name);
        std::fs::copy(common::test_window(), &program).unwrap();
        TestWindow::open(&program, &["--tone", tone, "--exit-after", "180"])
    };
    let game = open("game.exe", "440");
    let _discord = open("Discord.exe", "880");
    let _music = open("music.exe", "1320");

    let tracks = vec![Track::Game, Track::Discord, Track::Background, Track::Mic];
    let output_dir = folder.0.to_str().unwrap().to_string();
    let config = Config { fps: 30, bitrate_mbps: 5, output_dir, audio_tracks: tracks.clone(), ..Config::default() };
    let recorder = Recorder::start(&config, &[game.0.id()], Arc::new(|text| eprintln!("told: {text}"))).unwrap();
    std::thread::sleep(Duration::from_secs(8));
    let (sender, saved) = mpsc::channel();
    recorder.save("Tones", move |result| drop(sender.send(result)));
    let saved = saved.recv_timeout(PATIENCE);
    let alive = recorder.is_alive();
    recorder.stop();
    let clip = saved.expect("the save never ended").unwrap();
    assert!(alive, "the recording ended by itself");

    let sound = read(&clip);
    let titles: Vec<_> = sound.iter().map(|(title, _)| title.as_str()).collect();
    assert_eq!(titles, tracks.iter().map(|track| track.title()).collect::<Vec<_>>());
    let mut wrong = Vec::new();
    for ((track, own), (title, samples)) in TONES.iter().zip(&sound) {
        assert_eq!(*title, track.title());
        // The streams need a moment to open, so the second before the last.
        assert!(samples.len() > 4 * RATE, "{title} is only {} samples long", samples.len());
        let part = &samples[samples.len() - 2 * RATE..samples.len() - RATE];
        let strengths = TONES.map(|(_, hz)| strength(part, hz));
        eprintln!("{title}: {strengths:?} at 440, 880 and 1320 Hz");
        let of_own = strength(part, *own);
        // 40 dB are a factor of 100.
        let apart = TONES.iter().filter(|(_, hz)| hz != own).all(|&(_, hz)| of_own >= 100.0 * strength(part, hz));
        if of_own < 0.01 || !apart {
            wrong.push(title);
        }
    }
    assert!(wrong.is_empty(), "not only their own tone is in {wrong:?}");
}

#[test]
fn the_strength_of_a_tone_is_its_amplitude() {
    let sound: Vec<f32> = (0..RATE)
        .map(|at| {
            let wave = |hz: f64| (TAU * hz * at as f64 / RATE as f64 + 0.7).sin();
            (0.2 * wave(440.0) + 0.001 * wave(880.0)) as f32
        })
        .collect();
    assert!((strength(&sound, 440.0) - 0.2).abs() < 1e-4);
    assert!((strength(&sound, 880.0) - 0.001).abs() < 1e-4);
    assert!(strength(&sound, 1320.0) < 1e-4);
}

/// The amplitude of the part of `samples` that is a sine of `hz`.
fn strength(samples: &[f32], hz: f64) -> f64 {
    let (mut real, mut imaginary, mut weight) = (0.0, 0.0, 0.0);
    for (at, &sample) in samples.iter().enumerate() {
        // Faded in and out, so that the cut ends are no sound of their own.
        let fade = 0.5 - 0.5 * (TAU * at as f64 / samples.len() as f64).cos();
        let (sin, cos) = (TAU * hz * at as f64 / RATE as f64).sin_cos();
        real += f64::from(sample) * fade * cos;
        imaginary += f64::from(sample) * fade * sin;
        weight += fade;
    }
    2.0 * f64::hypot(real, imaginary) / weight
}

/// The title and the left channel of each audio track of a clip.
fn read(path: &Path) -> Vec<(String, Vec<f32>)> {
    let name = CString::new(path.to_str().unwrap()).unwrap();
    // SAFETY: the clip is opened, read and decoded in the order FFmpeg
    // requires. Streams are read below their count, and samples within the
    // decoded frame, as the planar floats that the AAC decoder gives. A failed
    // check ends the test, and what is not freed then goes with the process.
    unsafe {
        let mut input = ptr::null_mut();
        check(ffi::avformat_open_input(&mut input, name.as_ptr(), ptr::null(), ptr::null_mut()), "cannot open the clip").unwrap();
        check(ffi::avformat_find_stream_info(input, ptr::null_mut()), "cannot read the clip").unwrap();
        let mut decoders = Vec::new();
        let mut sound = Vec::new();
        for &stream in std::slice::from_raw_parts((*input).streams, (*input).nb_streams as usize) {
            if (*(*stream).codecpar).codec_type != ffi::AVMEDIA_TYPE_AUDIO {
                continue;
            }
            let codec = ffi::avcodec_find_decoder((*(*stream).codecpar).codec_id);
            let context = ffi::avcodec_alloc_context3(codec);
            check(ffi::avcodec_parameters_to_context(context, (*stream).codecpar), "cannot set up the decoder").unwrap();
            check(ffi::avcodec_open2(context, codec, ptr::null_mut()), "cannot open the decoder").unwrap();
            decoders.push(((*stream).index, context));
            let title = ffi::av_dict_get((*stream).metadata, c"handler_name".as_ptr(), ptr::null(), 0);
            assert!(!title.is_null(), "a track without a title");
            sound.push((CStr::from_ptr((*title).value).to_str().unwrap().to_string(), Vec::new()));
        }
        let mut packet = ffi::av_packet_alloc();
        let mut frame = ffi::av_frame_alloc();
        while ffi::av_read_frame(input, packet) >= 0 {
            if let Some(track) = decoders.iter().position(|(index, _)| *index == (*packet).stream_index) {
                check(ffi::avcodec_send_packet(decoders[track].1, packet), "cannot decode").unwrap();
                while ffi::avcodec_receive_frame(decoders[track].1, frame) >= 0 {
                    assert_eq!((*frame).format, ffi::AV_SAMPLE_FMT_FLTP as i32);
                    sound[track].1.extend_from_slice(std::slice::from_raw_parts((*frame).data[0].cast::<f32>(), (*frame).nb_samples as usize));
                }
            }
            ffi::av_packet_unref(packet);
        }
        ffi::av_frame_free(&mut frame);
        ffi::av_packet_free(&mut packet);
        for (_, mut context) in decoders {
            ffi::avcodec_free_context(&mut context);
        }
        ffi::avformat_close_input(&mut input);
        sound
    }
}
