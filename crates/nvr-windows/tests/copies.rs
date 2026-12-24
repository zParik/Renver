//! Small copies on a real Windows. Start it from a folder that also holds
//! `renver.exe`, `ffmpeg.exe` and `ffprobe.exe`:
//! `copies.exe --ignored --test-threads=1`.

#![cfg(windows)]

use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use nvr_windows::{child, processes};
use windows::Wdk::System::Threading::{NtQueryInformationProcess, ProcessIoPriority};
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::JobObjects::IsProcessInJob;
use windows::Win32::System::Threading::{GetPriorityClass, IDLE_PRIORITY_CLASS, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::core::Owned;

/// Set for the copy of this program that has to be killed.
const VICTIM: &str = "RENVER_TEST_VICTIM";

fn endless() -> Child {
    let mut command = child::tool("ffmpeg");
    command.args(["-v", "error", "-nostdin", "-re", "-f", "lavfi", "-i", "color=s=16x16:r=1", "-f", "null", child::NOTHING]);
    child::start(&command, "ffmpeg.exe", false).unwrap()
}

fn encoders() -> usize {
    processes::list().iter().filter(|process| process.exe.to_lowercase().ends_with("ffmpeg.exe")).count()
}

fn beside(name: &str) -> PathBuf {
    std::env::current_exe().unwrap().with_file_name(name)
}

#[test]
#[ignore = "needs a real Windows"]
fn an_encode_has_no_window_and_gets_what_others_leave() {
    let mut encode = endless();
    std::thread::sleep(Duration::from_secs(1));
    let process = HANDLE(encode.as_raw_handle());
    let (mut inside, mut disk) = (false.into(), u32::MAX);
    // SAFETY: `encode` keeps its process open, and each value has the size that
    // is passed.
    let class = unsafe {
        IsProcessInJob(process, None, &mut inside).unwrap();
        NtQueryInformationProcess(process, ProcessIoPriority, (&raw mut disk).cast::<c_void>(), 4, std::ptr::null_mut()).ok().unwrap();
        GetPriorityClass(process)
    };
    let windows = processes::open_windows().iter().filter(|window| window.pid == encode.id()).count();
    encode.kill().unwrap();
    encode.wait().unwrap();
    assert!(inside.as_bool());
    assert_eq!((class, disk, windows), (IDLE_PRIORITY_CLASS.0, 0, 0));
}

#[test]
#[ignore = "needs a real Windows"]
fn an_encode_ends_with_a_killed_renver() {
    if std::env::var_os(VICTIM).is_some() {
        let _encode = endless();
        std::thread::sleep(Duration::from_secs(60));
        return;
    }
    let mut victim = Command::new(std::env::current_exe().unwrap());
    victim.args(["--ignored", "--exact", "an_encode_ends_with_a_killed_renver"]).env(VICTIM, "1").stdout(Stdio::null());
    let mut victim = victim.spawn().unwrap();
    std::thread::sleep(Duration::from_secs(3));
    let encode = processes::list().into_iter().find(|process| process.parent == victim.id() && process.exe.to_lowercase().ends_with("ffmpeg.exe"));
    let encode = encode.expect("the victim has started no encode").pid;
    // Asks this very process whether it has ended. A list of processes also
    // has the encodes of other tests, and can name one that has ended.
    // SAFETY: the process is closed when dropped.
    let encode: Owned<HANDLE> = unsafe { Owned::new(OpenProcess(PROCESS_SYNCHRONIZE, false, encode).unwrap()) };
    // SAFETY: the process is open.
    let ended = |millis| unsafe { WaitForSingleObject(*encode, millis) } == WAIT_OBJECT_0;
    assert!(!ended(0), "the encode ended by itself");
    victim.kill().unwrap();
    victim.wait().unwrap();
    assert!(ended(10_000), "the encode outlives Renver by ten seconds");
}

fn video(path: &Path) {
    let mut command = child::tool("ffmpeg");
    command.args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=60:d=5,noise=alls=60:allf=t", "-c:v", "libx264", "-preset", "ultrafast", "-qp", "10"]).arg(path);
    assert!(command.status().unwrap().success());
    assert!(std::fs::metadata(path).unwrap().len() > 10 << 20);
}

#[test]
#[ignore = "needs a real Windows"]
fn the_menu_makes_two_copies_one_after_the_other() {
    let dir = std::env::temp_dir().join(format!("renver copies d'été ゲーム {}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let clips = [dir.join("one 1.mp4"), dir.join("zwei ü.mp4")];
    clips.iter().for_each(|clip| video(clip));
    let mut menus: Vec<Child> = clips.iter().map(|clip| Command::new(beside("renver.exe")).args(["compress", "--size", "10"]).arg(clip).spawn().unwrap()).collect();
    let (start, mut most) = (Instant::now(), 0);
    while menus.iter_mut().any(|menu| menu.try_wait().unwrap().is_none()) {
        assert!(start.elapsed() < Duration::from_secs(600), "still not done");
        most = most.max(encoders());
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(menus.iter_mut().all(|menu| menu.wait().unwrap().success()));
    assert_eq!(most, 1);
    for (clip, copy) in clips.iter().zip(["one 1_10MB.mp4", "zwei ü_10MB.mp4"]) {
        let bytes = std::fs::metadata(dir.join(copy)).unwrap().len();
        assert!(clip.exists() && bytes > 0 && bytes <= 10 << 20, "{copy}: {bytes}");
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 4, "nothing is left over");
    std::fs::remove_dir_all(dir).unwrap();
}
