//! A recording that the player starts and stops: everything between the two in
//! one file, however long it gets. It takes the packets that are encoded for
//! the replay buffer anyway, so it costs neither a second encoder nor memory.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::JoinHandle;

use crate::mux::Writer;
use crate::ring::{Packet, Ring};

/// Packets that may wait for the disk: several seconds, whatever the frame
/// rate and the tracks. Past that the film ends, so that a stuck disk never
/// fills the memory or holds up the encoder.
const WAITING: usize = 4096;

enum Piece {
    Video(Packet),
    Sound(usize, Packet),
}

/// Where a ring passes on what goes into it.
pub struct Tap {
    pieces: SyncSender<Piece>,
    /// The disk did not keep up.
    late: Arc<AtomicBool>,
}

impl Tap {
    fn send(&self, piece: Piece) -> bool {
        match self.pieces.try_send(piece) {
            Ok(()) => true,
            Err(error) => {
                self.late.store(matches!(error, std::sync::mpsc::TrySendError::Full(_)), Ordering::Release);
                false
            }
        }
    }

    /// Passes a packet on without waiting. False once nobody takes any more.
    pub fn video(&self, packet: &Packet) -> bool {
        self.send(Piece::Video(packet.clone()))
    }

    pub fn sound(&self, track: usize, packet: &Packet) -> bool {
        self.send(Piece::Sound(track, packet.clone()))
    }
}

/// A film that is being written, until its ring is told to `untap` or is gone.
pub struct Film {
    path: PathBuf,
    thread: JoinHandle<()>,
}

impl Film {
    /// Starts writing what goes into `ring` to `path`, from the last keyframe
    /// on. `open` makes the file for the first frame. It has its final name
    /// from the start, and can be played up to about the last second even if
    /// the computer goes off meanwhile. `done` gets the outcome once the file
    /// is complete.
    pub fn start(ring: &mut Ring, path: PathBuf, open: impl FnOnce(&Packet, &Path) -> Result<Writer, String> + Send + 'static, done: impl FnOnce(Result<PathBuf, String>) + Send + 'static) -> Self {
        let (pieces, inbox) = sync_channel(WAITING);
        let late = Arc::new(AtomicBool::new(false));
        ring.tap(Tap { pieces, late: late.clone() });
        let target = path.clone();
        let thread = std::thread::spawn(move || {
            let result = run(inbox, &target, open);
            done(match result {
                Ok(()) if late.load(Ordering::Acquire) => Err(format!("the disk was too slow, so {} ends early", target.display())),
                Ok(()) => Ok(target),
                Err(error) => Err(error),
            });
        });
        Self { path, thread }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// False once it ended, also by itself after a problem.
    pub fn runs(&self) -> bool {
        !self.thread.is_finished()
    }

    /// Ends the film and waits until its file is complete.
    pub fn finish(self, ring: &std::sync::Mutex<Ring>) {
        ring.lock().unwrap().untap();
        let _ = self.thread.join();
    }
}

fn run(inbox: Receiver<Piece>, path: &Path, open: impl FnOnce(&Packet, &Path) -> Result<Writer, String>) -> Result<(), String> {
    // A ring that is tapped starts with a keyframe.
    let first = loop {
        match inbox.recv() {
            Ok(Piece::Video(packet)) => break packet,
            Ok(Piece::Sound(..)) => {}
            Err(_) => return Err("nothing was recorded".to_string()),
        }
    };
    let mut writer = open(&first, path)?;
    writer.video(&first)?;
    for piece in inbox {
        match piece {
            Piece::Video(packet) => writer.video(&packet)?,
            Piece::Sound(track, packet) => writer.sound(track, &packet)?,
        }
    }
    writer.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(time_us: i64, key: bool) -> Packet {
        Packet { time_us, pts: time_us, duration: 1, key, data: Arc::from(vec![0u8; 10]) }
    }

    fn tapped(waiting: usize) -> (Ring, Receiver<Piece>, Arc<AtomicBool>) {
        let mut ring = Ring::new(5, 1);
        for frame in 0..25 {
            ring.push_video(packet(frame * 100_000, frame % 10 == 0));
            ring.push_audio(0, packet(frame * 100_000 + 1, true));
        }
        let (pieces, inbox) = sync_channel(waiting);
        let late = Arc::new(AtomicBool::new(false));
        ring.tap(Tap { pieces, late: late.clone() });
        (ring, inbox, late)
    }

    #[test]
    fn a_film_starts_at_the_last_keyframe_and_misses_nothing_after_it() {
        let (mut ring, inbox, _) = tapped(100);
        ring.push_video(packet(2_500_000, false));
        ring.push_audio(0, packet(2_500_001, true));
        ring.untap();
        ring.push_video(packet(2_600_000, false));
        let (mut video, mut sound) = (Vec::new(), Vec::new());
        for piece in inbox {
            match piece {
                Piece::Video(packet) => video.push(packet),
                Piece::Sound(track, packet) => sound.push((track, packet.time_us)),
            }
        }
        assert!(video[0].key);
        assert_eq!(video.iter().map(|packet| packet.time_us).collect::<Vec<_>>(), (20..=25).map(|frame| frame * 100_000).collect::<Vec<_>>());
        assert_eq!(sound, (20..=25).map(|frame| (0, frame * 100_000 + 1)).collect::<Vec<_>>());
    }

    #[test]
    fn a_stuck_disk_ends_the_film_and_not_the_recording() {
        let (mut ring, inbox, late) = tapped(12);
        for frame in 25..60 {
            ring.push_video(packet(frame * 100_000, frame % 10 == 0));
        }
        assert!(late.load(Ordering::Acquire));
        assert_eq!(inbox.into_iter().count(), 12, "and the ring let go of it");
        assert!(ring.buffered_secs() > 4.0);
    }

    #[test]
    fn a_film_of_nothing_says_so() {
        let mut ring = Ring::new(5, 0);
        let (tell, told) = std::sync::mpsc::channel();
        let film = Film::start(&mut ring, PathBuf::from("none.mp4"), |_, _| unreachable!(), move |result| tell.send(result).unwrap());
        film.finish(&std::sync::Mutex::new(ring));
        assert_eq!(told.recv().unwrap(), Err("nothing was recorded".to_string()));
    }
}
