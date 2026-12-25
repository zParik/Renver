//! Spares the graphics card frames that show what the one before them did, and
//! keeps the key frames where they belong meanwhile.

/// How many times a second a picture that stands still is encoded. A player
/// shows each frame until the next one.
const PER_SECOND: i64 = 4;

/// Which frames of a recording are spared.
pub struct Still {
    fps: i64,
    /// Spares each frame without news, also between two of a moving picture.
    at_once: bool,
    /// The last frame with something new in it, and the last one encoded.
    news: i64,
    encoded: i64,
}

impl Still {
    /// Without `at_once`, a picture has to stand still for a moment first, so
    /// that a game with a low frame rate gets a steady video.
    pub fn new(fps: u32, at_once: bool) -> Self {
        Self { fps: fps.into(), at_once, news: i64::MIN / 2, encoded: i64::MIN / 2 }
    }

    /// Whether to leave out frame number `tick`. `changed` says that it would
    /// show something new.
    pub fn spares(&mut self, tick: i64, changed: bool) -> bool {
        if changed {
            self.news = tick;
        }
        let pause = self.fps / PER_SECOND;
        let spared = !changed && (self.at_once || tick - self.news > pause) && tick - self.encoded < pause;
        if !spared {
            self.encoded = tick;
        }
        spared
    }
}

/// Says when an encoder has to be told to make a key frame. It counts frames by
/// itself, so its next one comes late once some were spared, and clips start at
/// one.
#[derive(Default)]
pub struct Keys {
    /// Frames from one key frame to the next.
    interval: i64,
    last: i64,
    /// Number of the last frame, and how many are missing since `last`.
    before: Option<i64>,
    missing: i64,
}

impl Keys {
    pub fn new(interval: i64) -> Self {
        Self { interval, ..Self::default() }
    }

    /// Whether frame number `pts`, the next one to be encoded, has to be one.
    pub fn is_due(&mut self, pts: i64) -> bool {
        self.missing += self.before.map_or(0, |before| pts - before - 1);
        self.before = Some(pts);
        // A few that are missing were only late.
        let due = self.missing > self.interval / 16 && pts - self.last >= self.interval;
        if due {
            (self.last, self.missing) = (pts, 0);
        }
        due
    }

    /// Takes note of a key frame that the encoder made, asked or not.
    pub fn came(&mut self, pts: i64) {
        if pts > self.last {
            (self.last, self.missing) = (pts, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(still: &mut Still, ticks: std::ops::Range<i64>, changed: impl Fn(i64) -> bool) -> Vec<i64> {
        ticks.filter(|tick| !still.spares(*tick, changed(*tick))).collect()
    }

    #[test]
    fn a_moving_picture_keeps_every_frame() {
        assert_eq!(encoded(&mut Still::new(60, false), 0..600, |_| true).len(), 600);
        // A game at 5 frames a second.
        assert_eq!(encoded(&mut Still::new(60, false), 0..600, |tick| tick % 12 == 0).len(), 600);
        assert_eq!(encoded(&mut Still::new(60, true), 0..600, |tick| tick % 2 == 0).len(), 300);
    }

    #[test]
    fn one_that_stands_still_gets_four_a_second_until_it_moves() {
        let mut still = Still::new(60, false);
        assert_eq!(encoded(&mut still, 0..76, |tick| tick == 0), (0..=15).chain([30, 45, 60, 75]).collect::<Vec<_>>());
        assert!(!still.spares(77, true), "news is never late");
        assert_eq!(encoded(&mut still, 78..100, |_| false), (78..=92).collect::<Vec<_>>());
    }

    #[test]
    fn key_frames_are_asked_for_only_while_frames_are_spared() {
        let mut keys = Keys::new(120);
        for pts in 0..600 {
            assert!(!keys.is_due(pts));
            if pts % 120 == 0 {
                keys.came(pts);
            }
        }
        // 480 was the last one. The encoder is three frames behind.
        let due: Vec<i64> = (600..1200).step_by(15).filter(|pts| keys.is_due(*pts)).collect();
        assert_eq!(due, [615, 735, 855, 975, 1095]);
        // Every second frame, as a game with half the frame rate has it.
        let mut keys = Keys::new(120);
        assert_eq!((0..600).step_by(2).filter(|pts| keys.is_due(*pts)).collect::<Vec<_>>(), [120, 240, 360, 480]);
    }
}
