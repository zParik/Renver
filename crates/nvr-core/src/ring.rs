//! The replay buffer: encoded packets of the last N seconds, kept in memory.
//!
//! Video can only be cut at a keyframe, so video is stored as groups that each
//! start with one. The buffer always holds at least the configured window (once
//! that much has been recorded) and at most one extra group.

use std::collections::VecDeque;
use std::sync::Arc;

use crate::film::Tap;
use crate::inputs::Shown;

/// One encoded packet.
#[derive(Clone, Debug)]
pub struct Packet {
    /// Presentation time in microseconds since the recording started.
    pub time_us: i64,
    /// Presentation timestamp in the time base of its stream.
    pub pts: i64,
    /// Length in the time base of its stream.
    pub duration: i64,
    pub key: bool,
    pub data: Arc<[u8]>,
}

/// Everything needed to write a clip: video plus one packet list per audio track.
#[derive(Clone)]
pub struct Snapshot {
    pub video: Vec<Packet>,
    pub audio: Vec<Vec<Packet>>,
    /// What the input overlay showed from a time on, `None` for nothing, if it
    /// goes to a file of its own. The first can be from before the video.
    pub inputs: Vec<(i64, Option<Shown>)>,
}

pub struct Ring {
    window_us: i64,
    groups: VecDeque<Vec<Packet>>,
    audio: Vec<VecDeque<Packet>>,
    inputs: VecDeque<(i64, Option<Shown>)>,
    /// Bytes of encoded data currently held, kept up to date with every
    /// packet that comes and goes.
    bytes: usize,
    /// Takes everything that comes in while a film is recorded.
    tap: Option<Tap>,
    /// Where the last clip ended that the buffer let go of.
    forgotten: Option<i64>,
}

impl Snapshot {
    /// Drops the groups that end by `end`, but never the last one.
    fn drop_until(&mut self, end: i64) {
        let next = self.video.partition_point(|packet| packet.time_us <= end);
        let Some(first) = self.video.iter().take(next + 1).rposition(|packet| packet.key) else { return };
        self.video.drain(..first);
        let start = self.video[0].time_us;
        for track in &mut self.audio {
            track.drain(..track.partition_point(|packet| packet.time_us < start));
        }
        self.inputs.drain(..self.inputs.partition_point(|(time, _)| *time <= start).saturating_sub(1));
    }
}

impl Ring {
    pub fn new(window_secs: u32, audio_tracks: usize) -> Self {
        Self {
            window_us: window_secs as i64 * 1_000_000,
            groups: VecDeque::new(),
            audio: (0..audio_tracks).map(|_| VecDeque::new()).collect(),
            inputs: VecDeque::new(),
            bytes: 0,
            tap: None,
            forgotten: None,
        }
    }

    /// Passes every packet on to `tap` from now on, beginning with what came
    /// since the last keyframe, in place of any tap before it.
    pub fn tap(&mut self, tap: Tap) {
        let mut open = true;
        if let Some(group) = self.groups.back() {
            let start = group[0].time_us;
            open = group.iter().all(|packet| tap.video(packet));
            for (index, track) in self.audio.iter().enumerate() {
                let first = track.partition_point(|packet| packet.time_us < start);
                open = open && track.range(first..).all(|packet| tap.sound(index, packet));
            }
        }
        self.tap = open.then_some(tap);
    }

    /// Passes nothing on any more.
    pub fn untap(&mut self) {
        self.tap = None;
    }

    /// Changes the length of the buffer. A shorter one takes effect with the
    /// next video packet; a longer one fills up as recording goes on.
    pub fn set_window(&mut self, window_secs: u32) {
        self.window_us = window_secs as i64 * 1_000_000;
    }

    pub fn push_video(&mut self, packet: Packet) {
        let (newest, size) = (packet.time_us, packet.data.len());
        if packet.key {
            self.groups.push_back(vec![packet]);
        } else if let Some(group) = self.groups.back_mut() {
            group.push(packet);
        } else {
            // Nothing can be decoded before the first keyframe.
            return;
        }
        if let (Some(tap), Some(packet)) = (&self.tap, self.groups.back().and_then(|group| group.last())) {
            if !tap.video(packet) {
                self.tap = None;
            }
        }
        self.bytes += size;
        // Drop the oldest group while the rest still covers the whole window.
        while self.groups.len() >= 2 && newest - self.groups[1][0].time_us >= self.window_us {
            self.drop_group();
        }
        self.follow_video();
    }

    /// Drops what a clip holds that ends at `end`. The group that goes on after
    /// that stays whole, as nothing in it can be decoded without its start, and
    /// so does the last one.
    pub fn forget(&mut self, end: i64) {
        while self.groups.len() >= 2 && self.groups[0].last().is_some_and(|last| last.time_us <= end) {
            self.drop_group();
        }
        self.follow_video();
        self.forgotten = Some(end);
    }

    /// Takes out of `clip` what the buffer let go of after it was copied: a
    /// clip can be asked for while the one before it is still being written.
    pub fn catch_up(&self, clip: &mut Snapshot) {
        if let Some(end) = self.forgotten {
            clip.drop_until(end);
        }
    }

    fn drop_group(&mut self) {
        let dropped = self.groups.pop_front().unwrap_or_default();
        self.bytes -= dropped.iter().map(|p| p.data.len()).sum::<usize>();
    }

    /// Drops the sound and the overlay from before the first group.
    fn follow_video(&mut self) {
        let Some(start) = self.groups.front().map(|group| group[0].time_us) else { return };
        for track in &mut self.audio {
            while let Some(dropped) = track.pop_front_if(|p| p.time_us < start) {
                self.bytes -= dropped.data.len();
            }
        }
        // The one that still holds at the start is kept.
        while self.inputs.get(1).is_some_and(|(time, _)| *time <= start) {
            self.inputs.pop_front();
        }
    }

    /// Notes what the input overlay shows from `time_us` on, if that is news.
    pub fn push_inputs(&mut self, time_us: i64, shown: Option<Shown>) {
        if self.inputs.back().map_or(shown.is_some(), |(_, last)| *last != shown) {
            self.inputs.push_back((time_us, shown));
        }
    }

    pub fn push_audio(&mut self, track: usize, packet: Packet) {
        // Audio from before the first video frame can never be part of a clip.
        if self.groups.front().is_some_and(|group| packet.time_us >= group[0].time_us) {
            self.bytes += packet.data.len();
            if self.tap.as_ref().is_some_and(|tap| !tap.sound(track, &packet)) {
                self.tap = None;
            }
            self.audio[track].push_back(packet);
        }
    }

    /// Copies the buffer. Packet payloads are shared, not duplicated.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            video: self.groups.iter().flatten().cloned().collect(),
            audio: self.audio.iter().map(|track| track.iter().cloned().collect()).collect(),
            inputs: self.inputs.iter().copied().collect(),
        }
    }

    /// Copies the last `secs` seconds, and what it takes to start with a
    /// keyframe. All there is when the buffer holds less.
    pub fn snapshot_last(&self, secs: u32) -> Snapshot {
        let end = self.groups.back().and_then(|group| group.last()).map_or(0, |last| last.time_us);
        let from = end - i64::from(secs) * 1_000_000;
        let first = self.groups.iter().rposition(|group| group[0].time_us <= from).unwrap_or(0);
        let start = self.groups.get(first).map_or(0, |group| group[0].time_us);
        // The last change before the start still holds there.
        let shown = self.inputs.partition_point(|(time, _)| *time <= start).saturating_sub(1);
        Snapshot {
            video: self.groups.range(first..).flatten().cloned().collect(),
            audio: self.audio.iter().map(|track| track.range(track.partition_point(|packet| packet.time_us < start)..).cloned().collect()).collect(),
            inputs: self.inputs.range(shown..).copied().collect(),
        }
    }

    /// Seconds of video currently held.
    pub fn buffered_secs(&self) -> f64 {
        match (self.groups.front(), self.groups.back().and_then(|g| g.last())) {
            (Some(first), Some(last)) => (last.time_us - first[0].time_us) as f64 / 1e6,
            _ => 0.0,
        }
    }

    /// Bytes of encoded data currently held.
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(time_us: i64, key: bool) -> Packet {
        Packet { time_us, pts: time_us, duration: 1, key, data: Arc::from(vec![0u8; 10]) }
    }

    /// Pushes `secs` seconds of 10 fps video with a keyframe every second.
    fn fill(ring: &mut Ring, secs: i64) {
        for frame in 0..secs * 10 {
            ring.push_video(packet(frame * 100_000, frame % 10 == 0));
        }
    }

    #[test]
    fn starts_at_a_keyframe() {
        let mut ring = Ring::new(5, 0);
        ring.push_video(packet(0, false));
        assert!(ring.snapshot().video.is_empty());
        ring.push_video(packet(100_000, true));
        ring.push_video(packet(200_000, false));
        assert_eq!(ring.snapshot().video.len(), 2);
    }

    #[test]
    fn keeps_at_least_the_window_and_at_most_one_extra_group() {
        let mut ring = Ring::new(5, 0);
        fill(&mut ring, 60);
        let video = ring.snapshot().video;
        assert!(video[0].key);
        let span = video.last().unwrap().time_us - video[0].time_us;
        assert!(span >= 5_000_000, "span {span}");
        assert!(span < 6_000_000, "span {span}");
    }

    #[test]
    fn a_shorter_window_takes_effect_with_the_next_packet() {
        let mut ring = Ring::new(30, 0);
        fill(&mut ring, 20);
        ring.set_window(5);
        ring.push_video(packet(20_000_000, true));
        let video = ring.snapshot().video;
        let span = video.last().unwrap().time_us - video[0].time_us;
        assert!((5_000_000..6_000_000).contains(&span), "span {span}");
        // A longer window keeps what is there and grows from it.
        ring.set_window(30);
        for frame in 201..400 {
            ring.push_video(packet(frame * 100_000, frame % 10 == 0));
        }
        let video = ring.snapshot().video;
        assert_eq!(video[0].time_us, 15_000_000);
    }

    #[test]
    fn short_recording_is_kept_whole() {
        let mut ring = Ring::new(300, 0);
        fill(&mut ring, 3);
        assert_eq!(ring.snapshot().video.len(), 30);
    }

    #[test]
    fn audio_is_trimmed_to_the_video_start() {
        let mut ring = Ring::new(5, 2);
        ring.push_audio(0, packet(0, true));
        assert!(ring.snapshot().audio[0].is_empty(), "audio before any video is dropped");
        for frame in 0..600 {
            let time = frame * 100_000;
            ring.push_video(packet(time, frame % 10 == 0));
            ring.push_audio(0, packet(time, true));
            ring.push_audio(1, packet(time + 50_000, true));
        }
        let snapshot = ring.snapshot();
        let start = snapshot.video[0].time_us;
        for track in &snapshot.audio {
            assert!(track[0].time_us >= start);
            assert!(track[0].time_us < start + 200_000);
        }
    }

    #[test]
    fn the_byte_count_follows_what_is_held() {
        let mut ring = Ring::new(5, 2);
        assert_eq!(ring.bytes(), 0);
        for frame in 0..600 {
            let time = frame * 100_000;
            ring.push_video(packet(time, frame % 10 == 0));
            ring.push_audio(0, packet(time, true));
            ring.push_audio(1, packet(time + 50_000, true));
            let snapshot = ring.snapshot();
            let held = snapshot.video.iter().chain(snapshot.audio.iter().flatten()).map(|packet| packet.data.len()).sum::<usize>();
            assert_eq!(ring.bytes(), held);
        }
    }

    #[test]
    fn what_the_overlay_shows_is_noted_when_it_changes_and_goes_with_the_video() {
        let mut ring = Ring::new(1, 0);
        let shown = |inputs| Some(Shown { inputs, motion: [0, 0] });
        ring.push_inputs(0, None);
        for second in 0..5 {
            let time_us = second * 1_000_000;
            for part in 0..3 {
                ring.push_inputs(time_us + part, shown(second as u128));
            }
            ring.push_video(Packet { time_us, pts: second, duration: 1, key: true, data: Arc::from([0u8; 1]) });
        }
        let snapshot = ring.snapshot();
        assert_eq!(snapshot.video[0].time_us, 3_000_000);
        assert_eq!(snapshot.inputs, [(3_000_000, shown(3)), (4_000_000, shown(4))]);
    }

    /// Ten seconds of 10 fps video with a keyframe every second, a track of
    /// audio and a change of the overlay every second.
    fn ten_seconds() -> Ring {
        let mut ring = Ring::new(300, 1);
        for frame in 0..100 {
            let time = frame * 100_000;
            ring.push_inputs(time, Some(Shown { inputs: (frame / 10) as u128, motion: [0, 0] }));
            ring.push_video(packet(time, frame % 10 == 0));
            ring.push_audio(0, packet(time, true));
        }
        ring
    }

    #[test]
    fn a_clip_that_waited_for_another_does_not_repeat_it() {
        let mut ring = ten_seconds();
        let mut clip = ring.snapshot();
        ring.catch_up(&mut clip);
        assert_eq!(clip.video.len(), 100, "nothing was written");
        // The first clip ended in the middle of a group.
        ring.forget(6_450_000);
        ring.catch_up(&mut clip);
        assert_eq!((clip.video[0].time_us, clip.video.len(), clip.video[0].key), (6_000_000, 40, true));
        assert_eq!((clip.audio[0][0].time_us, clip.audio[0].len(), clip.inputs[0].0), (6_000_000, 40, 6_000_000));
        let left = ring.snapshot();
        assert_eq!((left.video.len(), left.audio[0].len(), left.inputs.len()), (clip.video.len(), clip.audio[0].len(), clip.inputs.len()));
        // The last group stays, also when all of it was in the first clip.
        ring.forget(9_900_000);
        ring.catch_up(&mut clip);
        assert_eq!((clip.video[0].time_us, clip.video.len()), (9_000_000, 10));
        let mut nothing = Ring::new(5, 1).snapshot();
        ring.catch_up(&mut nothing);
        assert!(nothing.video.is_empty());
    }

    #[test]
    fn a_shorter_clip_holds_the_end_of_the_buffer_and_leaves_it_alone() {
        let ring = ten_seconds();
        let clip = ring.snapshot_last(3);
        assert!(clip.video[0].key);
        assert_eq!((clip.video[0].time_us, clip.video.last().unwrap().time_us), (6_000_000, 9_900_000));
        assert_eq!((clip.audio[0][0].time_us, clip.audio[0].len()), (6_000_000, 40));
        assert_eq!(clip.inputs[0].0, 6_000_000);
        assert_eq!(ring.snapshot().video.len(), 100);
    }

    #[test]
    fn a_shorter_clip_starts_with_what_the_overlay_showed_already() {
        let mut ring = Ring::new(300, 0);
        let shown = Some(Shown { inputs: 1, motion: [0, 0] });
        ring.push_inputs(0, shown);
        fill(&mut ring, 10);
        assert_eq!(ring.snapshot_last(3).inputs, [(0, shown)]);
    }

    #[test]
    fn a_shorter_clip_of_a_buffer_with_less_holds_all_of_it() {
        assert_eq!(ten_seconds().snapshot_last(30).video.len(), 100);
        assert!(Ring::new(300, 1).snapshot_last(30).video.is_empty());
    }

    #[test]
    fn what_a_clip_holds_is_forgotten_up_to_the_last_keyframe() {
        let mut ring = ten_seconds();
        let end = ring.snapshot().video.last().unwrap().time_us;
        // The recording went on while the clip was written.
        for frame in 100..125 {
            ring.push_video(packet(frame * 100_000, frame % 10 == 5));
            ring.push_audio(0, packet(frame * 100_000, true));
        }
        ring.forget(end);
        let left = ring.snapshot();
        // The group that started before the end goes on after it, so it stays.
        assert_eq!(left.video[0].time_us, 9_000_000);
        assert_eq!(left.audio[0][0].time_us, 9_000_000);
        assert_eq!(left.inputs[0].0, 9_000_000);
        assert_eq!(ring.bytes(), (left.video.len() + left.audio[0].len()) * 10);
    }

    #[test]
    fn a_group_that_a_clip_holds_whole_is_forgotten_once_another_follows() {
        let mut ring = ten_seconds();
        ring.forget(9_900_000);
        assert_eq!(ring.snapshot().video[0].time_us, 9_000_000, "without it, nothing could be decoded");
        ring.push_video(packet(10_000_000, true));
        ring.forget(9_900_000);
        assert_eq!(ring.snapshot().video[0].time_us, 10_000_000);
        Ring::new(300, 1).forget(9_900_000);
    }
}
