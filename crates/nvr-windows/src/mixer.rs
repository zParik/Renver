//! One audio track's sound before it is encoded: blocks from any number of
//! sources, placed by the clock and added together.
//!
//! Positions are sample frames since the recording started; samples are
//! interleaved stereo.

use std::collections::{HashMap, VecDeque};

use crate::recorder::AUDIO_SAMPLE_RATE;

const RATE: i64 = AUDIO_SAMPLE_RATE as i64;
const CHANNELS: usize = 2;
/// How far a source may drift from the clock before it is corrected, in sample
/// frames (100 ms).
const TOLERANCE: i64 = RATE / 10;
/// How far past the last taken position sound is kept, in sample frames. Far
/// more than the delay the caller takes at, and it keeps a stalled caller or a
/// wrong timestamp from growing the mixer without end (under 2 MB per track).
const LIMIT: i64 = 5 * RATE;

/// Where a block of captured sound goes on the timeline of its source.
#[derive(Debug, PartialEq)]
enum Placement {
    /// Directly after the sound that is already there.
    Append,
    /// After this many sample frames of silence, because the source was idle.
    AfterSilence(i64),
    /// Nowhere, because the source is ahead of the clock.
    Drop,
}

/// Places a block of `frames` sample frames, captured up to clock position
/// `now`, after a source that reaches `position`. Once a block was dropped,
/// `catching_up` keeps dropping until the source is back on the clock.
fn place(position: i64, now: i64, frames: i64, catching_up: bool) -> Placement {
    let gap = now - frames - position;
    if gap > TOLERANCE {
        Placement::AfterSilence(gap)
    } else if gap < -TOLERANCE || (catching_up && gap < 0) {
        Placement::Drop
    } else {
        Placement::Append
    }
}

#[derive(Clone, Copy)]
struct Source {
    /// Where its next sample goes.
    position: i64,
    catching_up: bool,
}

pub struct Mixer {
    /// Position of the next sample to take.
    taken: i64,
    /// The sum of all sources from `taken` on. What no source wrote is zero.
    mix: VecDeque<f32>,
    sources: HashMap<u64, Source>,
}

impl Mixer {
    pub fn new(start: i64) -> Self {
        Self { taken: start, mix: VecDeque::new(), sources: HashMap::new() }
    }

    /// Adds a block of `source` whose last sample was recorded at clock
    /// position `now`.
    ///
    /// A block is kept whole if it is added no later than the caller's delay,
    /// less the block's own length, after `now`: the delay `take` runs behind
    /// the clock has to cover that much delivery latency.
    pub fn add(&mut self, source: u64, now: i64, samples: &[f32]) {
        let frames = (samples.len() / CHANNELS) as i64;
        if frames == 0 {
            return;
        }
        // A source that was not heard yet is placed by the clock.
        let Source { mut position, catching_up } = self.sources.get(&source).copied().unwrap_or(Source { position: now - frames, catching_up: false });
        // A source may lag the clock within the tolerance, but not behind what
        // is taken: each block would be cut and the next one would lag as much.
        if position < self.taken {
            position = position.max(now - frames);
        }
        let start = match place(position, now, frames, catching_up) {
            Placement::Append => position,
            Placement::AfterSilence(gap) => position + gap,
            Placement::Drop => {
                self.sources.insert(source, Source { position, catching_up: true });
                return;
            }
        };
        // A block that lies wholly past the limit does not move its source:
        // one wrong timestamp would otherwise silence it until the clock got
        // there.
        let limit = self.taken + LIMIT;
        if start >= limit {
            return;
        }
        self.sources.insert(source, Source { position: start + frames, catching_up: false });
        // Only the part that is neither taken already nor past the limit.
        let from = start.max(self.taken);
        let to = (start + frames).min(limit);
        if from >= to {
            return;
        }
        let at = (from - self.taken) as usize * CHANNELS;
        let skip = (from - start) as usize * CHANNELS;
        let end = (to - self.taken) as usize * CHANNELS;
        if self.mix.len() < end {
            self.mix.resize(end, 0.0);
        }
        for (mixed, &sample) in self.mix.range_mut(at..end).zip(&samples[skip..]) {
            // One broken program must not silence the whole track.
            if sample.is_finite() {
                *mixed += sample;
            }
        }
    }

    /// Forgets where `source` was. What it added stays, so a restarted stream
    /// needs a new id: under the old one it could land on its own earlier
    /// sound, if it had run ahead.
    pub fn remove(&mut self, source: u64) {
        self.sources.remove(&source);
    }

    /// The sound from the last taken position up to `until`.
    pub fn take(&mut self, until: i64) -> Vec<f32> {
        if until <= self.taken {
            return Vec::new();
        }
        let len = (until - self.taken) as usize * CHANNELS;
        self.taken = until;
        // Limited only now, so sources that cancel out are not distorted.
        let mut sound: Vec<f32> = self.mix.drain(..len.min(self.mix.len())).map(|sample| sample.clamp(-1.0, 1.0)).collect();
        sound.resize(len, 0.0);
        sound
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(frames: usize, value: f32) -> Vec<f32> {
        vec![value; frames * CHANNELS]
    }

    /// The samples of the frames `from..to` in what was taken from position 0.
    fn span(sound: &[f32], from: usize, to: usize) -> &[f32] {
        &sound[from * CHANNELS..to * CHANNELS]
    }

    fn all(samples: &[f32], value: f32) -> bool {
        samples.iter().all(|&sample| sample == value)
    }

    #[test]
    fn sound_on_the_clock_is_appended() {
        assert_eq!(place(48_000, 49_024, 1024, false), Placement::Append);
        // A little early or late is normal scheduling jitter.
        assert_eq!(place(48_000, 49_024 + TOLERANCE, 1024, false), Placement::Append);
        assert_eq!(place(48_000, 49_024 - TOLERANCE, 1024, false), Placement::Append);
    }

    #[test]
    fn sound_after_a_pause_follows_silence_that_covers_the_pause() {
        let now = 48_000 * 60;
        assert_eq!(place(48_000, now, 1024, false), Placement::AfterSilence(now - 1024 - 48_000));
    }

    #[test]
    fn a_source_ahead_of_the_clock_drops_sound_until_it_is_back_on_it() {
        let ahead = 48_000 + TOLERANCE + 1;
        assert_eq!(place(ahead, 48_000 + 1024, 1024, false), Placement::Drop);
        assert_eq!(place(48_000 + 10, 48_000 + 1024, 1024, true), Placement::Drop);
        assert_eq!(place(48_000, 48_000 + 1024, 1024, true), Placement::Append);
        assert_eq!(place(48_000 + 10, 48_000 + 1024, 1024, false), Placement::Append);
    }

    #[test]
    fn two_sources_at_the_same_time_are_added() {
        let mut mixer = Mixer::new(0);
        mixer.add(1, 4800, &block(4800, 0.25));
        mixer.add(2, 4800, &block(4800, 0.5));
        let sound = mixer.take(4800);
        assert_eq!(sound.len(), 9600);
        assert!(all(&sound, 0.75));
    }

    #[test]
    fn loud_sources_are_limited() {
        let mut mixer = Mixer::new(0);
        for source in [1, 2] {
            mixer.add(source, 480, &block(480, 0.8));
            mixer.add(source, 960, &block(480, -0.8));
        }
        let sound = mixer.take(960);
        assert!(all(span(&sound, 0, 480), 1.0));
        assert!(all(span(&sound, 480, 960), -1.0));
    }

    #[test]
    fn only_the_sum_is_limited() {
        let mut mixer = Mixer::new(0);
        mixer.add(1, 480, &block(480, 0.8));
        mixer.add(2, 480, &block(480, 0.8));
        mixer.add(3, 480, &block(480, -0.8));
        assert!(all(&mixer.take(480), 0.8));
    }

    #[test]
    fn a_broken_sample_counts_as_silence() {
        let mut mixer = Mixer::new(0);
        mixer.add(1, 2, &[f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.5]);
        mixer.add(2, 2, &block(2, 0.25));
        assert_eq!(mixer.take(2), [0.25, 0.25, 0.25, 0.75]);
    }

    #[test]
    fn silence_fills_what_no_source_played() {
        let mut mixer = Mixer::new(0);
        let sound = mixer.take(9600);
        assert_eq!(sound.len(), 19_200);
        assert!(all(&sound, 0.0));
        assert!(mixer.take(9600).is_empty());
    }

    #[test]
    fn positions_never_go_back() {
        let mut mixer = Mixer::new(960);
        assert!(mixer.take(0).is_empty());
        assert_eq!(mixer.take(1440).len(), 480 * CHANNELS);
        assert!(mixer.take(960).is_empty());
        assert_eq!(mixer.take(1920).len(), 480 * CHANNELS);
    }

    #[test]
    fn a_source_that_starts_late_lands_at_its_time() {
        let mut mixer = Mixer::new(0);
        mixer.add(1, 48_000, &block(480, 0.5));
        let sound = mixer.take(48_480);
        assert!(all(span(&sound, 0, 47_520), 0.0));
        assert!(all(span(&sound, 47_520, 48_000), 0.5));
        assert!(all(span(&sound, 48_000, 48_480), 0.0));
    }

    #[test]
    fn jitter_leaves_no_hole_and_a_pause_does() {
        let mut mixer = Mixer::new(0);
        mixer.add(1, 480, &block(480, 0.5));
        // Late by less than the tolerance: joins the block before it.
        mixer.add(1, 1200, &block(480, 0.5));
        // Late by more: the source paused.
        mixer.add(1, 24_000, &block(480, 0.5));
        let sound = mixer.take(24_000);
        assert!(all(span(&sound, 0, 960), 0.5));
        assert!(all(span(&sound, 960, 23_520), 0.0));
        assert!(all(span(&sound, 23_520, 24_000), 0.5));
    }

    #[test]
    fn a_source_that_runs_ahead_is_cut_until_the_clock_reaches_it() {
        let mut mixer = Mixer::new(0);
        // Two blocks of 4800 frames in no time at all: it is 100 ms ahead.
        mixer.add(1, 4800, &block(4800, 0.5));
        mixer.add(1, 4800, &block(4800, 0.5));
        // Now more than the tolerance ahead, then a little ahead, then level.
        mixer.add(1, 4800, &block(480, 0.25));
        mixer.add(1, 9600, &block(480, 0.25));
        mixer.add(1, 10_080, &block(480, 0.125));
        let sound = mixer.take(10_080);
        assert!(all(span(&sound, 0, 9600), 0.5));
        assert!(all(span(&sound, 9600, 10_080), 0.125));
    }

    #[test]
    fn sound_older_than_what_was_taken_is_dropped() {
        let mut mixer = Mixer::new(0);
        mixer.take(4800);
        mixer.add(1, 4800, &block(480, 0.5));
        assert!(all(&mixer.take(9600), 0.0));
        // Half of this block is too old: the rest stays where it belongs.
        let mut samples = block(480, 0.25);
        samples.extend(block(480, 0.5));
        mixer.add(2, 10_080, &samples);
        let sound = mixer.take(10_560);
        assert!(all(span(&sound, 0, 480), 0.5));
        assert!(all(span(&sound, 480, 960), 0.0));
    }

    #[test]
    fn a_removed_source_leaves_the_others_in_place() {
        let mut mixer = Mixer::new(0);
        mixer.add(1, 480, &block(480, 0.25));
        mixer.add(2, 480, &block(480, 0.5));
        mixer.remove(1);
        mixer.add(2, 960, &block(480, 0.5));
        // Back again, it is placed by the clock like a new source.
        mixer.add(1, 1440, &block(480, 0.125));
        let sound = mixer.take(1440);
        assert!(all(span(&sound, 0, 480), 0.75));
        assert!(all(span(&sound, 480, 960), 0.5));
        assert!(all(span(&sound, 960, 1440), 0.125));
    }

    #[test]
    fn half_a_frame_does_not_swap_the_channels() {
        let mut mixer = Mixer::new(0);
        mixer.add(1, 1, &[0.25, 0.5, 0.75]);
        mixer.add(1, 2, &[0.25, 0.5]);
        assert_eq!(mixer.take(2), [0.25, 0.5, 0.25, 0.5]);
    }

    #[test]
    fn sound_far_past_the_last_take_is_not_kept() {
        let mut mixer = Mixer::new(0);
        for second in 1..=60 {
            mixer.add(1, second * RATE, &block(RATE as usize, 0.5));
        }
        assert_eq!(mixer.mix.len(), LIMIT as usize * CHANNELS);
        // Once taking goes on, the source is heard at its time again.
        mixer.take(60 * RATE);
        mixer.add(1, 61 * RATE, &block(RATE as usize, 0.25));
        assert!(all(&mixer.take(61 * RATE), 0.25));
    }

    #[test]
    fn a_timestamp_far_in_the_future_does_not_silence_its_source() {
        let mut mixer = Mixer::new(0);
        mixer.add(1, 480, &block(480, 0.5));
        mixer.add(1, i64::MAX / 2, &block(480, 0.5));
        assert!(mixer.mix.len() <= LIMIT as usize * CHANNELS);
        mixer.add(1, 960, &block(480, 0.25));
        let sound = mixer.take(960);
        assert!(all(span(&sound, 480, 960), 0.25));
    }

    /// How long the caller waits for blocks before it takes their time.
    const DELAY: i64 = RATE * 150 / 1000;

    #[test]
    fn a_source_that_lags_behind_what_is_taken_moves_to_the_clock() {
        let latency = RATE * 60 / 1000;
        let mut mixer = Mixer::new(0);
        let mut sound = Vec::new();
        let ends: Vec<i64> = (1..=100).map(|number| RATE + number * 480).collect();
        for (number, &end) in ends.iter().enumerate() {
            sound.extend(mixer.take(end + latency - DELAY));
            // The first timestamp is 100 ms early, which leaves the source that
            // far behind: further than the delay covers with this latency.
            let now = if number == 0 { end - TOLERANCE } else { end };
            mixer.add(1, now, &block(480, 0.5));
        }
        let last = ends[ends.len() - 1];
        sound.extend(mixer.take(last));
        for &end in &ends[1..] {
            assert!(all(span(&sound, end as usize - 480, end as usize), 0.5), "block that ends at {end}");
        }
    }

    /// Feeds 10 ms blocks of a source whose clock is off by `drift` (0.001 is
    /// 1000 ppm fast) for six minutes, and returns how often it was corrected.
    ///
    /// Six minutes at 1000 ppm drift as far as an hour at 100 ppm, and either
    /// rate moves less than a frame per block against a tolerance of 4800, so
    /// the corrections are the same in a tenth of the time.
    fn corrections_with_drift(drift: f64) -> usize {
        let latency = RATE * 20 / 1000;
        let mut mixer = Mixer::new(0);
        let (mut fed, mut dropped, mut heard) = (0, 0, 0);
        let (mut corrections, mut dropping, mut position) = (0, false, 0);
        let count = |sound: Vec<f32>| sound.iter().filter(|&&sample| sample == 0.5).count() / CHANNELS;
        let mut now = 0;
        for number in 1.. {
            now = (f64::from(number * 480) / (1.0 + drift)).round() as i64;
            if now > 360 * RATE {
                break;
            }
            heard += count(mixer.take(now + latency - DELAY));
            mixer.add(1, now, &block(480, 0.5));
            fed += 480;
            let after = mixer.sources[&1].position;
            if after == position {
                dropped += 480;
                corrections += usize::from(!dropping);
                dropping = true;
            } else {
                // Anything but the block's own length is a jump over silence.
                corrections += usize::from(number > 1 && after != position + 480);
                dropping = false;
            }
            position = after;
            assert!((position - now).abs() <= TOLERANCE + 1, "off by {} at {now}", position - now);
        }
        heard += count(mixer.take(now + RATE));
        assert_eq!(heard, fed - dropped, "sound was lost outside the corrections");
        corrections
    }

    #[test]
    fn a_source_with_a_fast_clock_is_rarely_cut_back() {
        // 360 ms of drift, corrected each time it passes 100 ms.
        assert_eq!(corrections_with_drift(0.001), 3);
    }

    #[test]
    fn a_source_with_a_slow_clock_is_rarely_moved_on() {
        assert_eq!(corrections_with_drift(-0.001), 3);
    }
}
