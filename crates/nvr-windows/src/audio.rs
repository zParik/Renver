//! The audio thread: finds out which programs play, records each into its
//! track, and encodes the tracks into the replay buffer.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::config::Track;
use crate::mixer::Mixer;
use crate::processes::{self, Process, Tree};
use crate::recorder::{AUDIO_SAMPLE_RATE, CodecParams, Shared};
use crate::video::Apartment;
use crate::wasapi::{self, Clock, Source};
use crate::{aac, log, sources};

/// How often the thread looks which programs play.
const LOOK: Duration = Duration::from_secs(1);
/// How long a stream that failed is left alone.
const RETRY: Duration = Duration::from_secs(5);
/// How often sound is encoded.
const STEP: Duration = Duration::from_millis(20);
/// How far behind the clock sound is encoded, in sample frames (150 ms): the
/// time a block has to arrive.
const DELAY: i64 = AUDIO_SAMPLE_RATE as i64 * 150 / 1000;

const NO_MICROPHONE: &str = "The microphone cannot be recorded. Check the microphone privacy settings of Windows.";

type Tell = Arc<dyn Fn(&str) + Send + Sync>;

/// `wasapi::record`, or what a test has in its place.
type Record = dyn Fn(&Source, Clock, &AtomicBool, &mut dyn FnMut(i64, Vec<f32>)) -> Result<(), String> + Send + Sync;

/// The computer at one moment.
struct Look {
    processes: Vec<Process>,
    /// The processes that play sound.
    playing: Vec<u32>,
    /// The id of the default microphone.
    microphone: Option<String>,
}

fn look() -> Result<Look, String> {
    let processes = processes::list();
    if processes.is_empty() {
        return Err("Windows does not list the processes".to_string());
    }
    Ok(Look { processes, playing: wasapi::playing()?, microphone: wasapi::microphone() })
}

/// Records `tracks` until the recording is stopped. Reports through `ready`
/// once: the parameters of all tracks, or why there is no sound at all. After
/// that nothing ends it early, because the video goes on as well.
pub fn run(tracks: Vec<Track>, shared: Arc<Shared>, tell: Tell, ready: Sender<Result<Vec<CodecParams>, String>>) {
    let _apartment = match Apartment::enter() {
        Ok(apartment) => apartment,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    capture(tracks, &shared, tell, ready, look, Arc::new(wasapi::record));
}

fn capture(
    tracks: Vec<Track>,
    shared: &Arc<Shared>,
    tell: Tell,
    ready: Sender<Result<Vec<CodecParams>, String>>,
    look: impl Fn() -> Result<Look, String>,
    record: Arc<Record>,
) {
    let encoders = (0..tracks.len()).map(|index| aac::Track::new(index, shared.clone())).collect::<Result<Vec<_>, _>>();
    let started = encoders.and_then(|encoders| {
        let params = encoders.iter().map(aac::Track::params).collect::<Result<Vec<_>, _>>()?;
        Ok((encoders, params))
    });
    let mut encoders: Vec<Option<aac::Track>> = match started {
        Ok((encoders, params)) => {
            let _ = ready.send(Ok(params));
            encoders.into_iter().map(Some).collect()
        }
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let mut streams = Streams::new(tracks, Clock::new(shared.start), record, tell);
    let mut looked: Option<Instant> = None;
    while !shared.stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if looked.is_none_or(|looked| now.duration_since(looked) >= LOOK) {
            looked = Some(now);
            let game = shared.target.lock().unwrap().clone();
            match look() {
                Ok(look) => streams.follow(&look, &game, now),
                Err(error) => streams.log_once(format!("cannot look for programs that play sound: {error}")),
            }
        }
        // Read before the blocks are: after a wait, all that was recorded
        // until then is added before it is taken.
        let until = streams.clock.now() - DELAY;
        streams.receive();
        for (index, encoder) in encoders.iter_mut().enumerate() {
            let sound = streams.mixers[index].take(until);
            if let Some(Err(error)) = encoder.as_mut().map(|encoder| encoder.append(&sound)) {
                log!("the {} track ends here: {error}", streams.tracks[index].title());
                *encoder = None;
            }
        }
        streams.drop_failed(now);
        thread::sleep(STEP);
    }
}

/// A block of sound on its way to the audio thread.
struct Sound {
    stream: u64,
    track: usize,
    /// The position where it ends.
    end: i64,
    samples: Vec<f32>,
}

/// One source, recorded on a thread of its own.
struct Stream {
    /// Never used twice, also not for the same source.
    id: u64,
    /// The track it belongs to, by index.
    track: usize,
    source: Source,
    /// The program's file name.
    name: String,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<Result<(), String>>,
    /// Whether any sound has come from it.
    delivered: bool,
}

/// All open streams and the mixers they play into.
struct Streams {
    clock: Clock,
    tracks: Vec<Track>,
    /// One per track.
    mixers: Vec<Mixer>,
    record: Arc<Record>,
    tell: Tell,
    open: Vec<Stream>,
    next_id: u64,
    /// Streams that ended by themselves, and when.
    failed: Vec<(usize, Source, Instant)>,
    /// Running processes that have played or are recorded, by id and creation
    /// time.
    heard: Vec<(u32, u64)>,
    logged: HashSet<String>,
    microphone_told: bool,
    sender: Sender<Sound>,
    receiver: Receiver<Sound>,
}

impl Streams {
    fn new(tracks: Vec<Track>, clock: Clock, record: Arc<Record>, tell: Tell) -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            clock,
            mixers: tracks.iter().map(|_| Mixer::new(0)).collect(),
            tracks,
            record,
            tell,
            open: Vec::new(),
            next_id: 0,
            failed: Vec::new(),
            heard: Vec::new(),
            logged: HashSet::new(),
            microphone_told: false,
            sender,
            receiver,
        }
    }

    /// Opens and closes streams so that they are those that `look` asks for.
    fn follow(&mut self, look: &Look, game: &[u32], now: Instant) {
        let wanted = self.wanted(look, game);
        if look.microphone.is_none() && self.tracks.contains(&Track::Mic) {
            self.log_once("there is no microphone".to_string());
            self.tell_microphone();
        }
        // Before any new one starts: that can hold the sound of an old one.
        self.close(|stream| !wanted.iter().any(|(track, source, _)| (*track, source) == (stream.track, &stream.source)));
        self.failed.retain(|(_, _, at)| now.duration_since(*at) < RETRY);
        for (track, source, name) in wanted {
            let open = self.open.iter().any(|stream| (stream.track, &stream.source) == (track, &source));
            let failed = self.failed.iter().any(|(index, failed, _)| (*index, failed) == (track, &source));
            if !open && !failed {
                self.start(track, source, name);
            }
        }
    }

    /// The sources of each track, with their names.
    fn wanted(&mut self, look: &Look, game: &[u32]) -> Vec<(usize, Source, String)> {
        let find = |pid: u32| look.processes.iter().find(|process| process.pid == pid);
        self.heard.retain(|&(pid, created)| find(pid).is_some_and(|process| process.created == created));
        // A program that pauses still counts as playing, so that the start of
        // its next sound is not lost. So does one that is recorded because of
        // a process it started, when that process ends.
        let recorded = self.open.iter().filter_map(|stream| match stream.source {
            Source::Program { pid, created } => Some((pid, created)),
            Source::Microphone { .. } => None,
        });
        let played = look.playing.iter().filter_map(|&pid| find(pid)).map(|process| (process.pid, process.created));
        for process in recorded.chain(played) {
            let runs = find(process.0).is_some_and(|found| found.created == process.1);
            if runs && !self.heard.contains(&process) {
                self.heard.push(process);
            }
        }
        let playing: Vec<u32> = self.heard.iter().map(|&(pid, _)| pid).collect();
        let discord: Vec<u32> = look.processes.iter().filter(|process| sources::is_discord(&process.exe)).map(|process| process.pid).collect();
        let tree = Tree::new(&look.processes);
        let plan = sources::plan(&tree, &playing, game, &discord, std::process::id());

        for process in plan.skipped.iter().filter_map(|&pid| find(pid)) {
            let holds = |pids: &[u32]| pids.iter().any(|&pid| tree.contains(process.pid, pid));
            let held = if holds(game) {
                "the game"
            } else if holds(&discord) {
                "Discord"
            } else {
                "Renver"
            };
            self.log_once(format!("the sound of {} is not recorded, because it started {held}", file_name(&process.exe)));
        }

        let mut wanted = Vec::new();
        for (index, track) in self.tracks.iter().enumerate() {
            let roots = match track {
                Track::Game => &plan.game,
                Track::Discord => &plan.discord,
                Track::Background => &plan.background,
                Track::Mic => {
                    let device = look.microphone.clone();
                    wanted.extend(device.map(|device| (index, Source::Microphone { device }, "the microphone".to_string())));
                    continue;
                }
            };
            for process in roots.iter().filter_map(|&pid| find(pid)) {
                let source = Source::Program { pid: process.pid, created: process.created };
                wanted.push((index, source, file_name(&process.exe).to_string()));
            }
        }
        wanted
    }

    fn start(&mut self, track: usize, source: Source, name: String) {
        let id = self.next_id;
        self.next_id += 1;
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (record, source, clock, stop, sender) = (self.record.clone(), source.clone(), self.clock, stop.clone(), self.sender.clone());
            thread::spawn(move || {
                record(&source, clock, &stop, &mut |end, samples| {
                    // Fails only when the recording has ended.
                    let _ = sender.send(Sound { stream: id, track, end, samples });
                })
            })
        };
        self.open.push(Stream { id, track, source, name, stop, thread, delivered: false });
    }

    /// Ends the streams that `which` picks and waits for them.
    fn close(&mut self, which: impl Fn(&Stream) -> bool) {
        let (closed, open) = std::mem::take(&mut self.open).into_iter().partition::<Vec<_>, _>(which);
        self.open = open;
        // All at once, so that they do not add up their waits.
        for stream in &closed {
            stream.stop.store(true, Ordering::Relaxed);
        }
        let ids: Vec<_> = closed.iter().map(|stream| (stream.track, stream.id)).collect();
        for stream in closed {
            let _ = stream.thread.join();
        }
        // Their last blocks still count.
        self.receive();
        for (track, id) in ids {
            self.mixers[track].remove(id);
        }
    }

    /// Adds all blocks that have arrived to their mixers.
    fn receive(&mut self) {
        while let Ok(sound) = self.receiver.try_recv() {
            self.mixers[sound.track].add(sound.stream, sound.end, &sound.samples);
            let first = self.open.iter_mut().find(|stream| stream.id == sound.stream && !stream.delivered).map(|stream| {
                stream.delivered = true;
                stream.name.clone()
            });
            if let Some(name) = first {
                self.log_once(format!("the {} track records {name}", self.tracks[sound.track].title()));
            }
        }
    }

    /// Removes the streams that ended by themselves. They are opened again
    /// after a while, if they are still wanted then.
    fn drop_failed(&mut self, now: Instant) {
        while let Some(index) = self.open.iter().position(|stream| stream.thread.is_finished()) {
            // Whether it has delivered is known only after its last block.
            self.receive();
            let stream = self.open.swap_remove(index);
            self.mixers[stream.track].remove(stream.id);
            let error = match stream.thread.join() {
                Ok(Ok(())) => "it ended".to_string(),
                Ok(Err(error)) => error,
                Err(_) => "its thread crashed".to_string(),
            };
            self.log_once(format!("the {} track cannot record {}: {error}", self.tracks[stream.track].title(), stream.name));
            // One that worked was unplugged, and another may take its place.
            if matches!(stream.source, Source::Microphone { .. }) && !stream.delivered {
                self.tell_microphone();
            }
            self.failed.push((stream.track, stream.source, now));
        }
    }

    fn tell_microphone(&mut self) {
        if !std::mem::replace(&mut self.microphone_told, true) {
            (self.tell)(NO_MICROPHONE);
        }
    }

    /// What repeats every second or every few would fill the log.
    fn log_once(&mut self, text: String) {
        if !self.logged.contains(&text) {
            log!("{text}");
            self.logged.insert(text);
        }
    }
}

impl Drop for Streams {
    fn drop(&mut self) {
        self.close(|_| true);
    }
}

/// The folder can hold the name of the user, which the log does not need.
fn file_name(exe: &str) -> &str {
    exe.rsplit(['\\', '/']).next().unwrap_or(exe)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;

    use windows::Win32::Foundation::E_ACCESSDENIED;

    use super::*;
    use crate::ring::Packet;

    /// Waits for what another thread does.
    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(20), "waited in vain: {what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Which streams were started and stopped, in this order.
    type History = Arc<Mutex<Vec<String>>>;

    fn name(source: &Source) -> String {
        match source {
            Source::Program { pid, .. } => pid.to_string(),
            Source::Microphone { device } => device.clone(),
        }
    }

    /// Streams that play one block of 0.5 and then wait to be stopped.
    fn working(history: &History) -> Arc<Record> {
        let history = history.clone();
        Arc::new(move |source, clock, stop, sound| {
            history.lock().unwrap().push(format!("+{}", name(source)));
            sound(clock.now(), vec![0.5; 960]);
            while !stop.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(1));
            }
            history.lock().unwrap().push(format!("-{}", name(source)));
            Ok(())
        })
    }

    /// Streams that Windows does not allow.
    fn blocked(opened: &Arc<AtomicUsize>) -> Arc<Record> {
        let opened = opened.clone();
        Arc::new(move |_, _, _, _| {
            opened.fetch_add(1, Ordering::Relaxed);
            Err(windows::core::Error::from(E_ACCESSDENIED).to_string())
        })
    }

    /// What the player is told.
    fn told() -> (Arc<Mutex<Vec<String>>>, Tell) {
        let texts = Arc::new(Mutex::new(Vec::new()));
        let tell = texts.clone();
        (texts, Arc::new(move |text: &str| tell.lock().unwrap().push(text.to_string())))
    }

    fn streams(tracks: &[Track], record: Arc<Record>, tell: Tell) -> Streams {
        // Old enough that a block of now does not begin before the recording.
        Streams::new(tracks.to_vec(), Clock::new(Instant::now() - Duration::from_secs(1)), record, tell)
    }

    /// Processes as `(pid, parent, program)`, started in the order of their ids.
    fn look(processes: &[(u32, u32, &str)], playing: &[u32], microphone: Option<&str>) -> Look {
        let process = |&(pid, parent, exe): &(u32, u32, &str)| Process { pid, parent, created: u64::from(pid), exe: exe.to_string() };
        Look { processes: processes.iter().map(process).collect(), playing: playing.to_vec(), microphone: microphone.map(str::to_string) }
    }

    /// Waits until `count` things have happened and returns them all.
    fn happened(history: &History, count: usize) -> Vec<String> {
        until(&format!("{count} starts and stops, there are {:?}", history.lock().unwrap()), || history.lock().unwrap().len() >= count);
        history.lock().unwrap().clone()
    }

    #[test]
    fn a_blocked_microphone_leaves_a_silent_track_and_is_told_once() {
        let shared = Arc::new(Shared::new(300, 1, &[]));
        shared.ring.lock().unwrap().push_video(Packet { time_us: -1_000_000, pts: 0, duration: 1, key: true, data: Arc::from([0u8; 1]) });
        let (texts, tell) = told();
        let opened = Arc::new(AtomicUsize::new(0));
        let (ready, started) = mpsc::channel();
        let recording = {
            let (shared, record) = (shared.clone(), blocked(&opened));
            thread::spawn(move || capture(vec![Track::Mic], &shared, tell, ready, || Ok(look(&[], &[], Some("headset"))), record))
        };
        assert_eq!(started.recv().unwrap().unwrap().len(), 1);

        let packets = || shared.ring.lock().unwrap().snapshot().audio[0].len();
        until("the microphone is opened", || opened.load(Ordering::Relaxed) == 1 && !texts.lock().unwrap().is_empty());
        let before = packets();
        until("a second of packets after the failure", || packets() > before + 47);
        assert!(!shared.stop.load(Ordering::Relaxed) && !recording.is_finished());

        shared.stop.store(true, Ordering::Relaxed);
        recording.join().unwrap();
        assert_eq!(*texts.lock().unwrap(), ["The microphone cannot be recorded. Check the microphone privacy settings of Windows."]);
    }

    #[test]
    fn a_failed_stream_is_opened_again_after_five_seconds() {
        let (texts, tell) = told();
        let opened = Arc::new(AtomicUsize::new(0));
        let mut streams = streams(&[Track::Mic], blocked(&opened), tell);
        let (look, start) = (look(&[], &[], Some("headset")), Instant::now());
        for (after, count) in [(0, 1), (1, 1), (4, 1), (5, 2), (9, 2), (10, 3)] {
            let now = start + Duration::from_secs(after);
            streams.follow(&look, &[], now);
            until("the stream has failed", || streams.open.iter().all(|stream| stream.thread.is_finished()));
            streams.drop_failed(now);
            assert_eq!(opened.load(Ordering::Relaxed), count, "after {after} s");
        }
        assert_eq!(texts.lock().unwrap().len(), 1);
    }

    #[test]
    fn the_microphone_follows_the_default_device() {
        let (texts, tell) = told();
        let history = History::default();
        let mut streams = streams(&[Track::Mic], working(&history), tell);
        let now = Instant::now();
        streams.follow(&look(&[], &[], Some("headset")), &[], now);
        happened(&history, 1);
        streams.follow(&look(&[], &[], Some("headset")), &[], now);
        streams.follow(&look(&[], &[], Some("webcam")), &[], now);
        assert_eq!(happened(&history, 3), ["+headset", "-headset", "+webcam"]);
        assert!(texts.lock().unwrap().is_empty());

        streams.follow(&look(&[], &[], None), &[], now);
        streams.follow(&look(&[], &[], None), &[], now);
        assert_eq!(*texts.lock().unwrap(), [NO_MICROPHONE]);
        streams.follow(&look(&[], &[], Some("headset")), &[], now);
        assert_eq!(happened(&history, 5)[3..], ["-webcam", "+headset"]);
    }

    #[test]
    fn a_microphone_that_is_unplugged_while_it_works_is_not_told() {
        let (texts, tell) = told();
        let record: Arc<Record> = Arc::new(|_, clock, _, sound| {
            sound(clock.now(), vec![0.5; 960]);
            Err("the device is gone".to_string())
        });
        let mut streams = streams(&[Track::Mic], record, tell);
        let now = Instant::now();
        streams.follow(&look(&[], &[], Some("headset")), &[], now);
        until("the stream has failed", || streams.open[0].thread.is_finished());
        streams.drop_failed(now);
        assert!(streams.open.is_empty() && texts.lock().unwrap().is_empty());
    }

    #[test]
    fn a_program_is_stopped_before_the_one_that_holds_it_starts() {
        let history = History::default();
        let mut streams = streams(&[Track::Background], working(&history), told().1);
        let processes = [(50, 1, "browser.exe"), (51, 50, "browser.exe")];
        streams.follow(&look(&processes, &[51], None), &[], Instant::now());
        happened(&history, 1);
        streams.follow(&look(&processes, &[50, 51], None), &[], Instant::now());
        assert_eq!(happened(&history, 3), ["+51", "-51", "+50"]);
    }

    #[test]
    fn a_stream_stays_open_while_its_program_runs() {
        let history = History::default();
        let mut streams = streams(&[Track::Background], working(&history), told().1);
        let now = Instant::now();
        streams.follow(&look(&[(50, 1, "music.exe")], &[], None), &[], now);
        assert!(streams.open.is_empty(), "it has not played yet");
        streams.follow(&look(&[(50, 1, "music.exe")], &[50], None), &[], now);
        streams.follow(&look(&[(50, 1, "music.exe")], &[], None), &[], now);
        assert_eq!(happened(&history, 1), ["+50"]);

        // Its id now belongs to another program, which plays as well.
        let mut reused = look(&[(50, 1, "video.exe")], &[50], None);
        reused.processes[0].created += 1000;
        streams.follow(&reused, &[], now);
        assert_eq!(happened(&history, 3), ["+50", "-50", "+50"]);
        streams.follow(&look(&[(60, 1, "other.exe")], &[], None), &[], now);
        assert_eq!(happened(&history, 4)[3], "-50");
    }

    #[test]
    fn a_stream_outlives_the_part_of_the_program_that_played() {
        let history = History::default();
        let mut streams = streams(&[Track::Game], working(&history), told().1);
        let now = Instant::now();
        streams.follow(&look(&[(20, 1, "game.exe"), (21, 20, "sound.exe")], &[21], None), &[20], now);
        assert_eq!(happened(&history, 1), ["+20"]);
        streams.follow(&look(&[(20, 1, "game.exe")], &[], None), &[20], now);
        assert_eq!(*history.lock().unwrap(), ["+20"]);
        streams.follow(&look(&[], &[], None), &[20], now);
        assert_eq!(happened(&history, 2), ["+20", "-20"]);
    }

    #[test]
    fn each_program_is_heard_in_its_own_track() {
        let history = History::default();
        let tracks = [Track::Discord, Track::Game, Track::Background];
        let mut streams = streams(&tracks, working(&history), told().1);
        let processes = [(10, 1, "steam.exe"), (20, 10, "game.exe"), (40, 1, r"C:\Discord.exe"), (41, 40, r"C:\Discord.exe"), (50, 1, "music.exe")];
        streams.follow(&look(&processes, &[10, 20, 41, 50], None), &[20], Instant::now());
        let planned: Vec<_> = streams.open.iter().map(|stream| (tracks[stream.track], name(&stream.source))).collect();
        assert_eq!(planned.len(), 3, "{planned:?}");
        for expected in [(Track::Discord, "40"), (Track::Game, "20"), (Track::Background, "50")] {
            assert!(planned.contains(&(expected.0, expected.1.to_string())), "{expected:?} in {planned:?}");
        }
        until("all three play", || {
            streams.receive();
            streams.open.iter().all(|stream| stream.delivered)
        });
        let end = streams.clock.now();
        for mixer in &mut streams.mixers {
            assert_eq!(mixer.take(end).iter().filter(|&&sample| sample == 0.5).count(), 960);
        }
    }

    #[test]
    fn a_track_that_is_off_gets_no_stream_and_its_sound_goes_nowhere_else() {
        let history = History::default();
        let mut streams = streams(&[Track::Background], working(&history), told().1);
        let processes = [(20, 1, "game.exe"), (40, 1, "Discord.exe"), (50, 1, "music.exe")];
        streams.follow(&look(&processes, &[20, 40, 50], None), &[20], Instant::now());
        assert_eq!(happened(&history, 1), ["+50"]);
        assert_eq!(streams.open.len(), 1);
    }

    #[test]
    fn a_restarted_stream_is_a_new_source() {
        let (_, tell) = told();
        let opened = Arc::new(AtomicUsize::new(0));
        let mut streams = streams(&[Track::Mic], blocked(&opened), tell);
        let look = look(&[], &[], Some("headset"));
        let now = Instant::now();
        streams.follow(&look, &[], now);
        let first = streams.open[0].id;
        until("the stream has failed", || streams.open[0].thread.is_finished());
        streams.drop_failed(now);
        streams.follow(&look, &[], now + RETRY);
        assert_ne!(streams.open[0].id, first);
    }

    #[test]
    fn a_look_that_fails_changes_nothing_and_the_end_stops_all_streams() {
        let shared = Arc::new(Shared::new(300, 1, &[]));
        let history = History::default();
        let (ready, started) = mpsc::channel();
        let looks = Arc::new(AtomicUsize::new(0));
        let recording = {
            let (shared, record, looks) = (shared.clone(), working(&history), looks.clone());
            let look = move || match looks.fetch_add(1, Ordering::Relaxed) {
                0 => Ok(look(&[(50, 1, "music.exe")], &[50], None)),
                _ => Err("no answer".to_string()),
            };
            thread::spawn(move || capture(vec![Track::Background], &shared, told().1, ready, look, record))
        };
        started.recv().unwrap().unwrap();
        until("a second look", || looks.load(Ordering::Relaxed) >= 2);
        thread::sleep(Duration::from_millis(100));
        assert_eq!(*history.lock().unwrap(), ["+50"]);
        shared.stop.store(true, Ordering::Relaxed);
        recording.join().unwrap();
        assert_eq!(*history.lock().unwrap(), ["+50", "-50"]);
    }
}
