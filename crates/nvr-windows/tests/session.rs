//! Lets a session follow a real window, from its start to its end.

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use common::{EndAll, Folder, PATIENCE, TestWindow, alone, program};
use nvr_windows::hotkeys::{Action, Clip};
use nvr_windows::keys::Combo;
use nvr_windows::session::{Event, State, Ui, run_with};
use nvr_windows::window::View;
use nvr_windows::{log, processes};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::{SW_MINIMIZE, ShowWindowAsync};

const IDLE: &str = "state Not recording, no game is running";

/// Notes what the player would be told.
#[derive(Default)]
struct Notes(Mutex<Vec<String>>);

impl Notes {
    fn add(&self, text: String) {
        self.0.lock().unwrap().push(text);
    }

    fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }

    fn count(&self, start: &str) -> usize {
        self.all().iter().filter(|note| note.starts_with(start)).count()
    }

    /// Waits until `count` notes from the one at `from` on begin with `start`.
    fn wait(&self, from: usize, count: usize, start: &str) -> Vec<String> {
        let began = Instant::now();
        loop {
            let found: Vec<String> = self.all().into_iter().skip(from).filter(|note| note.starts_with(start)).collect();
            if found.len() >= count {
                return found;
            }
            assert!(began.elapsed() < PATIENCE, "{start:?} did not come {count} times: {:#?}", self.all());
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Ui for Notes {
    fn saved(&self, path: &Path, note: Option<&str>) {
        assert_eq!(note, None);
        self.add(format!("saved {}", path.display()));
    }

    fn failed(&self, reason: &str) {
        self.add(format!("failed {reason}"));
    }

    fn tell(&self, text: &str) {
        self.add(format!("tell {text}"));
    }

    fn state(&self, state: &State) {
        self.add(format!("state {}", state.text));
    }

    fn keys(&self, _: [Option<Combo>; Action::COUNT]) {}
}

/// A session with a config file of its own, ended when dropped.
struct Session {
    events: Sender<Event>,
    notes: Arc<Notes>,
    thread: Option<JoinHandle<()>>,
}

impl Session {
    /// `config` is added to what every test needs.
    fn start(folder: &Folder, config: &str) -> Self {
        let path = folder.0.join("config.toml");
        // Quoted as Rust does it, which TOML reads the same way.
        let output = folder.0.join("clips");
        let secs = if config.contains("duration_secs") { "" } else { "duration_secs = 5\n" };
        std::fs::write(&path, format!("{secs}fps = 30\nbitrate_mbps = 5\naudio_tracks = []\noutput_dir = {output:?}\n{config}\n")).unwrap();
        let (events, receiver) = mpsc::channel();
        let notes = Arc::new(Notes::default());
        let ui = notes.clone();
        // Nothing is downloaded: a copy that a test stored is new.
        let lists = folder.0.join("lists");
        let lists = lists.is_dir().then_some(lists);
        Self { events, notes, thread: Some(std::thread::spawn(move || run_with(&path, lists, receiver, ui))) }
    }

    fn send(&self, event: Event) {
        self.events.send(event).unwrap();
    }

    /// Quits, and returns how long that took.
    fn quit(&mut self) -> Duration {
        let began = Instant::now();
        let _ = self.events.send(Event::Quit);
        if let Some(thread) = self.thread.take() {
            let result = thread.join();
            assert!(result.is_ok() || std::thread::panicking(), "the session crashed");
        }
        began.elapsed()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.quit();
    }
}

/// The test window with its changing colours, and the path of its program as
/// Windows gives it.
fn open() -> (TestWindow, PathBuf) {
    let window = open_program(&common::test_window(), &[]);
    let exe = processes::list().into_iter().find(|process| process.pid == window.0.id()).unwrap().exe;
    (window, exe.into())
}

fn open_program(program: &Path, args: &[&str]) -> TestWindow {
    // For the size of the test window in real pixels.
    // SAFETY: concerns this thread only, which ends with the test.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let mut window = TestWindow::open(program, args);
    window.0.stdin.as_mut().unwrap().write_all(b"\n").unwrap();
    window
}

fn name(exe: &Path) -> String {
    exe.file_stem().unwrap().to_str().unwrap().to_string()
}

/// Closes the window and waits until the recording ends, ten seconds later.
fn close(window: TestWindow, notes: &Notes) {
    let from = notes.all().len();
    let closed = Instant::now();
    drop(window);
    notes.wait(from, 1, IDLE);
    // The last look at the running game was up to two seconds before.
    assert!(closed.elapsed() > Duration::from_secs(7), "ended after {:?}", closed.elapsed());
}

#[test]
#[ignore = "needs Direct3D"]
fn a_game_is_recorded_from_its_start_to_its_end() {
    let _alone = alone();
    let folder = Folder::new("session");
    log::init(&folder.0.join("renver.log"));
    let (window, exe) = open();
    let mut session = Session::start(&folder, &format!("games = [{exe:?}]"));
    let notes = session.notes.clone();
    notes.wait(0, 1, &format!("state {}: Recording", name(&exe)));
    std::thread::sleep(Duration::from_secs(5));

    // Three in the same second.
    (0..3).for_each(|_| session.send(Event::Save(Clip::Whole)));
    let saved = notes.wait(0, 3, "saved ");
    let mut clips: Vec<PathBuf> = saved.iter().map(|note| note["saved ".len()..].into()).collect();
    clips.sort();
    clips.dedup();
    assert_eq!(clips.len(), 3, "{saved:?}");
    for clip in &clips {
        assert_eq!(clip.parent().unwrap(), folder.0.join("clips").join(name(&exe)));
    }
    // One has it all, and the others only what came after it.
    let sizes: Vec<u64> = clips.iter().map(|clip| std::fs::metadata(clip).unwrap().len()).collect();
    assert!(sizes.iter().filter(|size| **size > 10_000).count() == 1 && sizes.iter().all(|size| *size > 1_000), "{sizes:?}");

    close(window, &notes);
    session.send(Event::Save(Clip::Whole));
    assert_eq!(notes.wait(0, 1, "failed "), ["failed no game is running"]);
    session.quit();
    assert_eq!(notes.count("tell "), 0, "{:#?}", notes.all());
}

#[test]
#[ignore = "needs Direct3D"]
fn a_clip_starts_where_the_last_one_ended_and_a_screenshot_shows_the_window() {
    let _alone = alone();
    let folder = Folder::new("session");
    let (window, exe) = open();
    let mut session = Session::start(&folder, &format!("games = [{exe:?}]\nduration_secs = 60\nshort_clip_secs = 6"));
    let notes = session.notes.clone();
    notes.wait(0, 1, &format!("state {}: Recording", name(&exe)));
    std::thread::sleep(Duration::from_secs(14));
    let saved = |event: Event| {
        let from = notes.all().len();
        session.send(event);
        PathBuf::from(&notes.wait(from, 1, "saved ")[0]["saved ".len()..])
    };
    let size = |file: &Path| std::fs::metadata(file).unwrap().len();

    let picture = saved(Event::Screenshot);
    let (short, whole, next) = (saved(Event::Save(Clip::Short)), saved(Event::Save(Clip::Whole)), saved(Event::Save(Clip::Whole)));
    let sizes = [size(&short), size(&whole), size(&next)];
    // The short one took nothing away from the whole one, and that all from the
    // next, except for the seconds since the last key frame.
    assert!(sizes[0] * 5 < sizes[1] * 4 && sizes[2] * 3 < sizes[1], "{sizes:?}");

    assert_eq!(picture.parent().unwrap(), folder.0.join("clips").join(name(&exe)));
    let bytes = std::fs::read(&picture).unwrap();
    let number = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
    assert_eq!(&bytes[1..4], b"PNG");
    println!("the picture has {}x{} pixels, the clips {sizes:?} bytes", number(16), number(20));
    assert!(number(16) > 100 && number(20) > 100);
    if let Ok(keep) = std::env::var("RENVER_KEEP") {
        for (file, name) in [(&picture, "picture.png"), (&short, "short.mp4"), (&whole, "whole.mp4"), (&next, "next.mp4")] {
            std::fs::copy(file, Path::new(&keep).join(name)).unwrap();
        }
    }
    drop(window);
    session.quit();
    assert_eq!(notes.count("tell ") + notes.count("failed "), 0, "{:#?}", notes.all());
}

#[test]
#[ignore = "needs Direct3D"]
fn a_recording_without_a_game_holds_the_display_and_ends_when_asked() {
    let _alone = alone();
    let folder = Folder::new("session");
    let mut session = Session::start(&folder, "");
    let notes = session.notes.clone();
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(notes.count("state Recording"), 0, "no game runs");
    session.send(Event::Film);
    notes.wait(0, 1, "tell Recording started");
    std::thread::sleep(Duration::from_secs(4));
    let from = notes.all().len();
    session.send(Event::Film);
    let file = PathBuf::from(&notes.wait(from, 1, "saved ")[0]["saved ".len()..]);
    assert_eq!(file.parent().unwrap(), folder.0.join("clips").join("Desktop"));
    assert!(file.file_name().unwrap().to_str().unwrap().starts_with("Recording_"));
    assert!(std::fs::metadata(&file).unwrap().len() > 10_000);
    notes.wait(from, 1, "state Not recording");
    // One that still runs is completed when Renver quits.
    let from = notes.all().len();
    session.send(Event::Film);
    notes.wait(from, 1, "tell Recording started");
    std::thread::sleep(Duration::from_secs(3));
    session.quit();
    assert_eq!(notes.all()[from..].iter().filter(|note| note.starts_with("saved ")).count(), 1, "{:#?}", notes.all());
}

#[test]
#[ignore = "needs Direct3D"]
fn all_the_time_one_recording_goes_on_through_a_game() {
    let _alone = alone();
    let folder = Folder::new("session");
    let log_file = folder.0.join("renver.log");
    log::init(&log_file);
    let (window, exe) = open();
    let config = format!("games = [{exe:?}]");
    drop(window);
    let mut session = Session::start(&folder, &format!("record = \"always\"\n{config}"));
    let notes = session.notes.clone();
    let saved_in = |from: usize| {
        std::thread::sleep(Duration::from_secs(3));
        session.send(Event::Save(Clip::Whole));
        let clip = PathBuf::from(&notes.wait(from, 1, "saved ")[0]["saved ".len()..]);
        clip.parent().unwrap().file_name().unwrap().to_str().unwrap().to_string()
    };

    notes.wait(0, 1, "state Recording");
    assert_eq!(saved_in(0), "Desktop");
    let (window, _) = open();
    let from = notes.all().len();
    notes.wait(from, 1, &format!("state {}: Recording", name(&exe)));
    assert_eq!(saved_in(from), name(&exe));
    let from = notes.all().len();
    drop(window);
    notes.wait(from, 1, "state Recording");
    let text = std::fs::read_to_string(&log_file).unwrap();
    assert_eq!((text.matches("recording on ").count(), text.matches("recording window").count()), (1, 0), "{text}");

    // Back to games in the file while none runs.
    let path = folder.0.join("config.toml");
    let from = notes.all().len();
    std::fs::write(&path, std::fs::read_to_string(&path).unwrap().replace("\"always\"", "\"games\"")).unwrap();
    notes.wait(from, 1, IDLE);
    session.quit();
    assert_eq!(notes.count("tell "), 0, "{:#?}", notes.all());
}

#[test]
#[ignore = "needs Direct3D"]
fn what_a_game_leaves_behind_does_not_keep_the_recording() {
    let _alone = alone();
    let folder = Folder::new("session");
    log::init(&folder.0.join("renver.log"));
    // Also ends the helper, which no window belongs to.
    let _end = EndAll(&folder);
    let [game, other] = ["game.exe", "other.exe"].map(|name| program(&folder, name));
    let helper = ["--start", game.to_str().unwrap(), "--no-window", "--exit-after", "180"];
    let window = open_program(&game, &[&["--exit-after", "180"], &helper[..]].concat());
    let mut session = Session::start(&folder, "games = [\"game.exe\", \"other.exe\"]");
    let notes = session.notes.clone();
    notes.wait(0, 1, "state game: Recording");

    close(window, &notes);
    let own = folder.0.file_name().unwrap().to_str().unwrap();
    let left = processes::list().iter().filter(|process| process.exe.contains(own) && process.exe.ends_with("game.exe")).count();
    assert_eq!(left, 1, "the helper does not run, so this showed nothing");

    let from = notes.all().len();
    let _window = open_program(&other, &["--exit-after", "180"]);
    notes.wait(from, 1, "state other: Recording");
    session.quit();
    assert_eq!(notes.count("tell ") + notes.count("failed "), 0, "{:#?}", notes.all());
}

#[test]
#[ignore = "needs Direct3D"]
fn a_minimised_game_keeps_its_recording() {
    let _alone = alone();
    let folder = Folder::new("session");
    log::init(&folder.0.join("renver.log"));
    let (window, exe) = open();
    let mut session = Session::start(&folder, &format!("games = [{exe:?}]"));
    let notes = session.notes.clone();
    notes.wait(0, 1, &format!("state {}: Recording", name(&exe)));
    std::thread::sleep(Duration::from_secs(5));

    let id = processes::windows().iter().find(|found| found.pid == window.0.id()).unwrap().id;
    // SAFETY: takes the handle of any window, also of one that has closed.
    assert!(unsafe { ShowWindowAsync(HWND(id as *mut _), SW_MINIMIZE) }.as_bool());
    // Longer than a game may be gone.
    std::thread::sleep(Duration::from_secs(14));
    assert!(processes::windows().iter().all(|found| found.id != id), "the window is not minimised");
    assert_eq!(processes::open_windows().iter().find(|found| found.id == id).map(|found| found.view), Some(View::Minimised));
    assert_eq!(notes.count(IDLE), 0, "{:#?}", notes.all());
    session.send(Event::Save(Clip::Whole));
    notes.wait(0, 1, "saved ");

    close(window, &notes);
    session.quit();
}

#[test]
#[ignore = "needs Direct3D"]
fn a_chosen_program_is_recorded_whatever_the_config_says() {
    let _alone = alone();
    let folder = Folder::new("session");
    log::init(&folder.0.join("renver.log"));
    let (window, exe) = open();
    let mut session = Session::start(&folder, &format!("games = [{exe:?}]\nnot_games = [{:?}]", exe.file_name().unwrap()));
    let config = std::fs::read(folder.0.join("config.toml")).unwrap();
    let notes = session.notes.clone();
    notes.wait(0, 1, IDLE);
    // Two more looks.
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(notes.count(IDLE), 1, "{:#?}", notes.all());
    assert!(notes.all().iter().all(|note| !note.contains(": Recording")), "{:#?}", notes.all());

    session.send(Event::RecordUntilClosed(exe.clone()));
    notes.wait(0, 1, &format!("state {}: Recording", name(&exe)));
    std::thread::sleep(Duration::from_secs(5));
    session.send(Event::Save(Clip::Whole));
    let saved = notes.wait(0, 1, "saved ");
    assert!(Path::new(&saved[0]["saved ".len()..]).is_file());

    close(window, &notes);
    session.quit();
    assert_eq!(notes.count("tell ") + notes.count("failed "), 0, "{:#?}", notes.all());
    assert_eq!(std::fs::read(folder.0.join("config.toml")).unwrap(), config);
}

#[test]
#[ignore = "needs Direct3D"]
fn quitting_ends_a_recording_that_is_just_starting() {
    let _alone = alone();
    let folder = Folder::new("session");
    log::init(&folder.0.join("renver.log"));
    let (_window, exe) = open();
    let mut session = Session::start(&folder, &format!("games = [{exe:?}]"));
    session.notes.wait(0, 1, &format!("state {}: ", name(&exe)));
    let took = session.quit();
    assert!(took < Duration::from_secs(10), "quitting took {took:?}");
    let log = std::fs::read_to_string(folder.0.join("renver.log")).unwrap();
    assert!(log.contains("the recording was stopped") && log.trim_end().ends_with("quit"), "{log}");
}

#[test]
#[ignore = "needs Direct3D"]
fn a_game_with_a_launcher_of_its_own_is_recorded_under_its_name() {
    let _alone = alone();
    let folder = Folder::new("session");
    log::init(&folder.0.join("renver.log"));
    let _end = EndAll(&folder);
    let program = program(&folder, "EscapeFromTarkov.exe");
    // What an older version downloaded is of no use any more.
    let old = folder.0.join("lists").join("discord-games.txt");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    std::fs::write(&old, "renver-games-1 0\n").unwrap();

    let mut session = Session::start(&folder, "");
    let notes = session.notes.clone();
    notes.wait(0, 1, IDLE);
    assert!(!old.exists(), "the old list is still there");
    let window = open_program(&program, &["--exit-after", "180"]);
    notes.wait(0, 1, "state Escape from Tarkov: Recording");
    close(window, &notes);
    session.quit();
    assert_eq!(notes.count("tell ") + notes.count("failed "), 0, "{:#?}", notes.all());
}

#[test]
#[ignore = "needs Direct3D"]
fn a_chosen_program_ends_when_the_player_says_so() {
    let _alone = alone();
    let folder = Folder::new("session");
    log::init(&folder.0.join("renver.log"));
    let (_window, exe) = open();
    let mut session = Session::start(&folder, "");
    let notes = session.notes.clone();
    notes.wait(0, 1, IDLE);
    session.send(Event::RecordUntilClosed(exe.clone()));
    notes.wait(0, 1, &format!("state {}: Recording", name(&exe)));

    let from = notes.all().len();
    let asked = Instant::now();
    session.send(Event::StopCapturing);
    notes.wait(from, 1, IDLE);
    assert!(asked.elapsed() < Duration::from_secs(5), "ended after {:?}", asked.elapsed());
    // Two more looks: the window is still open and must not count.
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(notes.all().len(), from + 1, "{:#?}", notes.all());
    session.quit();
}
