//! Records programs that play a tone each and listens to the clip.
//!
//! To run it on another computer, copy the test program, `test-window.exe` and
//! the FFmpeg DLLs into one folder, and set `RENVER_TEST_SOUND` to 1.

mod common;

use std::f64::consts::TAU;
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use common::{Folder, PATIENCE, TestWindow, alone};
use nvr_windows::config::{Config, Track};
use nvr_windows::ffi::{self, check};
use nvr_windows::processes::Tree;
use nvr_windows::recorder::Recorder;
use nvr_windows::{log, processes};
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows::core::Owned;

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

/// Whether the tests with sound can run. Says so if not.
fn can_test() -> bool {
    let can = has_output_device();
    if !can {
        assert!(std::env::var("RENVER_TEST_SOUND").as_deref() != Ok("1"), "there is no output device");
        eprintln!("NOT TESTED: there is no output device");
    }
    can
}

/// Puts a copy of the test window under this name into `folder`.
fn program(folder: &Folder, name: &str) -> PathBuf {
    let program = folder.0.join(name);
    std::fs::copy(common::test_window(), &program).unwrap();
    program
}

/// Ends all programs in a folder when dropped, whoever started them.
struct EndAll<'a>(&'a Folder);

impl Drop for EndAll<'_> {
    fn drop(&mut self) {
        // No other folder has this name. Its whole path can
        // be written in more than one way.
        let name = self.0.0.file_name().unwrap().to_str().unwrap();
        let start = Instant::now();
        // Until none is left, because one can start another meanwhile.
        while start.elapsed() < PATIENCE {
            let left: Vec<_> = processes::list().into_iter().filter(|process| process.exe.contains(name)).collect();
            if left.is_empty() {
                return;
            }
            for process in left {
                // SAFETY: the process is closed when dropped. One that has
                // ended by itself gives an error, which is as good.
                unsafe {
                    if let Ok(handle) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, process.pid).map(|handle| Owned::new(handle)) {
                        let _ = TerminateProcess(*handle, 1);
                        // Its file can be removed only when it is gone.
                        WaitForSingleObject(*handle, 5000);
                    }
                }
            }
        }
        eprintln!("some test programs in {name} are still running");
    }
}

/// Records the game with this process id for some seconds and returns the
/// sound of each of the tracks.
fn record(folder: &Folder, game: u32, tracks: &[Track]) -> Vec<Vec<f32>> {
    log::init(&folder.0.join("renver.log"));
    let output_dir = folder.0.to_str().unwrap().to_string();
    let config = Config { fps: 30, bitrate_mbps: 5, output_dir, audio_tracks: tracks.to_vec(), ..Config::default() };
    let recorder = Recorder::start(&config, &[game], Arc::new(|text| eprintln!("told: {text}"))).unwrap();
    std::thread::sleep(Duration::from_secs(8));
    let (sender, saved) = mpsc::channel();
    recorder.save("Tones", move |result| drop(sender.send(result)));
    let saved = saved.recv_timeout(PATIENCE);
    let alive = recorder.is_alive();
    recorder.stop();
    let clip = saved.expect("the save never ended").unwrap();
    assert!(alive, "the recording ended by itself");
    let (titles, sound): (Vec<_>, Vec<_>) = read(&clip).into_iter().unzip();
    assert_eq!(titles, tracks.iter().map(|track| track.title()).collect::<Vec<_>>());
    sound
}

/// How strong each of `TONES` is in a track, late enough for all streams to be
/// open.
fn strengths(track: Track, samples: &[f32]) -> [f64; 3] {
    assert!(samples.len() > 4 * RATE, "{} is only {} samples long", track.title(), samples.len());
    let part = &samples[samples.len() - 2 * RATE..samples.len() - RATE];
    let strengths = TONES.map(|(_, hz)| strength(part, hz));
    eprintln!("{}: {strengths:?} at 440, 880 and 1320 Hz", track.title());
    strengths
}

#[test]
#[ignore = "needs sound"]
fn each_program_is_in_its_own_track_only() {
    let _alone = alone();
    if !can_test() {
        return;
    }
    // For the size of the test windows in real pixels.
    // SAFETY: concerns this thread only, which ends with the test.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    // First, so that it is removed after the programs in it have ended.
    let folder = Folder::new("tracks");
    // All three are started by this test, which stands for Renver itself, so
    // none of them holds another.
    let open = |name: &str, tone: &str| TestWindow::open(&program(&folder, name), &["--tone", tone, "--exit-after", "180"]);
    let game = open("game.exe", "440");
    let _discord = open("Discord.exe", "880");
    let _music = open("music.exe", "1320");

    let sound = record(&folder, game.0.id(), &[Track::Game, Track::Discord, Track::Background, Track::Mic]);
    let mut wrong = Vec::new();
    for (own, ((track, _), samples)) in TONES.iter().zip(&sound).enumerate() {
        let strengths = strengths(*track, samples);
        // 40 dB are a factor of 100.
        let apart = (0..TONES.len()).all(|other| other == own || strengths[own] >= 100.0 * strengths[other]);
        if strengths[own] < 0.01 || !apart {
            wrong.push(track.title());
        }
    }
    assert!(wrong.is_empty(), "not only their own tone is in {wrong:?}");
}

/// Steam starts games this way: what it starts itself is gone when the game
/// runs, and nothing in the process tree links the two any more.
#[test]
#[ignore = "needs sound"]
fn a_game_whose_parent_is_gone_is_not_in_the_track_of_its_launcher() {
    let _alone = alone();
    if !can_test() {
        return;
    }
    // SAFETY: concerns this thread only, which ends with the test.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let folder = Folder::new("launcher");
    // Before the launcher, so that it also ends what that one started.
    let _end = EndAll(&folder);
    let [launcher, stub, game] = ["launcher.exe", "stub.exe", "game.exe"].map(|name| program(&folder, name));
    let mut args = vec!["--tone", "1320", "--exit-after", "180"];
    args.extend(["--start", stub.to_str().unwrap(), "--exit-after", "0"]);
    args.extend(["--start", game.to_str().unwrap(), "--tone", "440", "--exit-after", "180"]);
    let launcher = TestWindow::open(&launcher, &args);

    let start = Instant::now();
    let game = loop {
        let processes = processes::list();
        let find = |name: &str| processes.iter().find(|process| process.exe.contains(folder.0.file_name().unwrap().to_str().unwrap()) && process.exe.ends_with(name));
        if let (Some(game), None) = (find("game.exe"), find("stub.exe"))
            && processes::windows().iter().any(|window| window.pid == game.pid)
        {
            let tree = Tree::new(&processes);
            assert!(!tree.contains(launcher.0.id(), game.pid), "the launcher still holds the game");
            break game.pid;
        }
        assert!(start.elapsed() < PATIENCE, "the game did not start, or the stub did not end");
        std::thread::sleep(Duration::from_millis(20));
    };

    let sound = record(&folder, game, &[Track::Game, Track::Background]);
    let [of_game, _, of_launcher] = strengths(Track::Game, &sound[0]);
    let [game_behind, _, launcher_behind] = strengths(Track::Background, &sound[1]);
    assert!(of_game >= 0.01, "the game is not in its track");
    assert!(launcher_behind >= 0.01, "the launcher is not in the background");
    assert!(of_game >= 100.0 * game_behind, "the game is in the background too");
    assert!(launcher_behind >= 100.0 * of_launcher, "the launcher is in the game's track too");
}

#[test]
fn programs_that_were_started_from_a_folder_are_ended() {
    let folder = Folder::new("ended");
    let program = folder.0.join("waiting.exe");
    std::fs::copy(std::env::var_os("ComSpec").unwrap(), &program).unwrap();
    // It reads commands, and gets none.
    let mut waiting = Command::new(&program).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let ran = waiting.try_wait().unwrap().is_none();
    drop(EndAll(&folder));
    let ended = waiting.try_wait().unwrap();
    let _ = waiting.kill();
    assert!(ran, "it ended by itself");
    assert_eq!(ended.expect("it still runs").code(), Some(1));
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
