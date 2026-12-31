//! A part of a video as a video of its own, which sounds as it was heard: all
//! tracks in one, each as loud as the user set it. The picture is only encoded
//! again when something in it was changed.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::copy::Source;
use super::look::{ENCODERS, Look, size};
use super::{COPY, Encoder, MIX_KBPS, Media, Settings, Sound, WorkDir, checked, copy_path, fitted, put_in_place, run, system, work_path};

/// The shortest part, in seconds.
pub const SHORTEST: f64 = 1.0;

/// A stretch of one audio track that is silent, in seconds of the video.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mute {
    pub track: usize,
    pub from: f64,
    pub to: f64,
}

/// The filters that silence one track where it is muted, each after a comma.
/// `start` is the moment of the video at which the sound begins.
pub fn silence(mutes: &[Mute], track: usize, start: f64) -> String {
    let of_track = mutes.iter().filter(|mute| mute.track == track && mute.to > start);
    of_track.map(|mute| format!(",volume=0:enable='between(t,{:.3},{:.3})'", (mute.from - start).max(0.0), mute.to - start)).collect()
}

/// Which part of a video, and what becomes of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Cut {
    /// Where it starts and ends in the video, in seconds.
    pub from: f64,
    pub to: f64,
    /// How loud each audio track is, 1 for as it is and 0 for silent.
    pub volumes: Vec<f32>,
    /// Where single tracks are silent.
    pub mutes: Vec<Mute>,
    /// The size in MB that it has to fit into. Without one the picture stays
    /// as it is.
    pub size_mb: Option<u32>,
    /// Put it in the place of the video, which is gone then.
    pub replace: bool,
    /// What is changed in the picture.
    pub look: Look,
}

/// The arguments that encode the mix.
fn mixed() -> [String; 8] {
    ["-map", "[mix]", "-c:a", "aac", "-b:a", &format!("{MIX_KBPS}k"), "-ac", "2"].map(String::from)
}

/// The filter that makes one sound of the tracks that are heard. `None` when
/// there are none.
fn mix(volumes: &[f32], mutes: &[Mute], start: f64) -> Option<String> {
    let heard: Vec<(usize, f32)> = volumes.iter().copied().enumerate().filter(|(_, volume)| *volume > 0.0).collect();
    let each: String = heard.iter().map(|(track, volume)| format!("[0:a:{track}]volume={volume:.3}{}[a{track}];", silence(mutes, *track, start))).collect();
    let names: String = heard.iter().map(|(track, _)| format!("[a{track}]")).collect();
    (!heard.is_empty()).then(|| format!("{each}{names}amix=inputs={}:duration=longest:normalize=0,alimiter=limit=0.95:level=false[mix]", heard.len()))
}

impl Source {
    /// Makes the video of this part and gives its path. The video itself is
    /// only replaced once the new one is complete and on the disk.
    pub fn cut(&self, cut: &Cut, encoder: Encoder, game: bool, stop: &AtomicBool) -> Result<PathBuf, String> {
        let (from, to) = (cut.from.max(0.0), cut.to.min(self.secs()));
        if to - from < SHORTEST - 0.01 {
            return Err("the part is too short".to_string());
        }
        let work = WorkDir::create(work_path(&self.path, cut.size_mb.unwrap_or(0))?)?;
        let filter = mix(&cut.volumes, &cut.mutes, from);
        let made = work.path.join("cut.mp4");
        let damaged = if cut.look.is_plain() {
            self.take(from, to, filter.as_deref(), &made, game, stop)?
        } else {
            self.draw(from, to, filter.as_deref(), &cut.look, &made, &work, game, stop)?
        };
        // What could not be read is still in the video, so that one stays.
        let replace = cut.replace && !damaged;
        let sound = Sound { tracks: if filter.is_some() { vec![0] } else { Vec::new() }, mixed: true };
        // The height is read again, as a crop has another one.
        let part = checked(&made, &Media { secs: to - from, ..self.media }, &sound, stop)?;
        let (made, what) = match cut.size_mb {
            Some(size_mb) => {
                #[cfg(windows)]
                let encoder = system::encoder(encoder);
                fitted(&made, &part, &sound, Settings { size_mb, encoder, keep_original: true }, game, &work, stop)?;
                (work.path.join(COPY), format!("Clip_{size_mb}MB"))
            }
            None => (made, "Clip".to_string()),
        };
        let is_mp4 = self.path.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("mp4"));
        if !replace {
            return put_in_place(&made, copy_path(&self.path, &what, "mp4"));
        }
        if is_mp4 {
            return put_in_place(&made, self.path.clone());
        }
        let target = put_in_place(&made, copy_path(&self.path, &what, "mp4"))?;
        std::fs::remove_file(&self.path).map_err(|e| format!("the original could not be deleted: {e}"))?;
        Ok(target)
    }

    /// Writes the part to `made`. The picture is not encoded again: the file
    /// holds it from the key frame before the start, and tells players to
    /// begin at the start itself. Says whether some of it could not be read.
    fn take(&self, from: f64, to: f64, filter: Option<&str>, made: &Path, game: bool, stop: &AtomicBool) -> Result<bool, String> {
        let mut command = system::tool("ffmpeg");
        command.args(["-v", "error", "-nostdin", "-y", "-ss", &format!("{from:.3}"), "-t", &format!("{:.3}", to - from), "-i"]).arg(&self.path);
        if let Some(filter) = filter {
            command.args(["-filter_complex", filter]).args(mixed());
        }
        command.args(["-map", "0:V:0", "-c:v", "copy", "-movflags", "+faststart"]).arg(made);
        run(command, game, stop).map(|output| output.complained)
    }

    /// Writes the part with its picture changed. Says whether some of it could
    /// not be read.
    #[expect(clippy::too_many_arguments, reason = "each is a thing of its own")]
    fn draw(&self, from: f64, to: f64, filter: Option<&str>, look: &Look, made: &Path, work: &WorkDir, game: bool, stop: &AtomicBool) -> Result<bool, String> {
        let (inputs, picture) = look.args(size(&self.path, stop)?, &work.path)?;
        let filters = [Some(picture.as_str()), filter].into_iter().flatten().collect::<Vec<_>>().join(";");
        let mut last = Err("there is no encoder".to_string());
        for encoder in ENCODERS {
            let mut command = system::tool("ffmpeg");
            command.args(["-v", "error", "-nostdin", "-y", "-ss", &format!("{from:.3}"), "-t", &format!("{:.3}", to - from), "-i"]).arg(&self.path);
            command.args(&inputs).args(["-filter_complex", &filters]);
            if filter.is_some() {
                command.args(mixed());
            }
            command.args(["-map", "[pic]"]).args(encoder.split(' ')).args(["-movflags", "+faststart"]).arg(made);
            last = run(command, game, stop).map(|output| output.complained);
            if last.is_ok() || stop.load(Ordering::Relaxed) {
                break;
            }
        }
        last
    }
}

#[cfg(test)]
mod tests {
    use super::super::look::{Area, Mark};
    use super::super::tests::{folder, loudness, names};
    use super::*;

    static NEVER: AtomicBool = AtomicBool::new(false);

    fn part(from: f64, to: f64, volumes: &[f32]) -> Cut {
        Cut { from, to, volumes: volumes.to_vec(), mutes: Vec::new(), size_mb: None, replace: false, look: Look::default() }
    }

    /// The first picture of `path` from `at` on.
    fn picture(path: &Path, at: &str) -> Vec<u8> {
        let output = system::tool("ffmpeg").args(["-v", "error", "-ss", at, "-i"]).arg(path).args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]).output().unwrap();
        assert_eq!(output.stdout.len(), 640 * 360 * 3);
        output.stdout
    }

    #[test]
    fn silent_tracks_are_left_out_of_the_mix() {
        assert_eq!(mix(&[0.0, 0.0], &[], 0.0), None);
        assert_eq!(mix(&[], &[], 0.0), None);
        assert_eq!(mix(&[1.0, 0.0, 0.5], &[], 0.0).unwrap(), "[0:a:0]volume=1.000[a0];[0:a:2]volume=0.500[a2];[a0][a2]amix=inputs=2:duration=longest:normalize=0,alimiter=limit=0.95:level=false[mix]");
    }

    #[test]
    fn a_part_starts_and_ends_where_it_was_cut_and_the_video_stays() {
        let Some((dir, clip)) = folder("cut", &[300, 1000]) else { return };
        let before = std::fs::read(&clip).unwrap();
        let source = Source::read(&clip).unwrap();
        // Between two key frames.
        let made = source.cut(&part(1.3, 2.8, &[1.0, 0.0]), Encoder::Cpu, false, &NEVER).unwrap();
        assert_eq!(names(&dir), ["Replay 1.mp4", "Replay 1_Clip.mp4"]);
        assert_eq!(std::fs::read(&clip).unwrap(), before);
        assert!(picture(&made, "0") == picture(&clip, "1.3"), "not the picture at the start");
        let part = Source::read(&made).unwrap();
        assert!((part.secs() - 1.5).abs() < 0.1, "{} s", part.secs());
        assert_eq!(part.tracks.len(), 1);
        assert!(loudness(&made, 300) > -30.0 && loudness(&made, 1000) < -50.0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_mute_counts_from_the_start_of_the_part() {
        let mutes = [Mute { track: 1, from: 4.0, to: 6.5 }, Mute { track: 1, from: 8.0, to: 9.0 }, Mute { track: 0, from: 1.0, to: 2.0 }];
        assert_eq!(silence(&mutes, 1, 5.0), ",volume=0:enable='between(t,0.000,1.500)',volume=0:enable='between(t,3.000,4.000)'");
        assert_eq!(silence(&mutes, 0, 5.0), "");
    }

    #[test]
    fn only_the_muted_stretch_of_one_track_is_silent() {
        let Some((dir, clip)) = folder("cut-mute", &[300, 1000]) else { return };
        let source = Source::read(&clip).unwrap();
        let mutes = vec![Mute { track: 1, from: 1.0, to: 2.0 }];
        // Once with the picture as it is, once with a changed one.
        for look in [Look::default(), Look { blurs: vec![Area { x: 0.2, y: 0.2, w: 0.2, h: 0.2 }], ..Look::default() }] {
            let made = source.cut(&Cut { mutes: mutes.clone(), look, ..part(0.5, 2.9, &[1.0, 1.0]) }, Encoder::Cpu, false, &NEVER).unwrap();
            let stretch = |from: &str, name: &str| {
                let path = dir.join(name);
                let done = system::tool("ffmpeg").args(["-v", "error", "-y", "-ss", from, "-t", "0.4", "-i"]).arg(&made).args(["-vn"]).arg(&path).status().unwrap();
                assert!(done.success());
                [300, 1000].map(|tone| loudness(&path, tone))
            };
            // The mute is from 0.5 to 1.5 in the part.
            let [before, within, after] = [("0.05", "a.wav"), ("0.8", "b.wav"), ("1.7", "c.wav")].map(|(from, name)| stretch(from, name));
            assert!(before[1] > -35.0 && after[1] > -35.0, "{before:?} {after:?}");
            assert!(within[0] > -35.0 && within[1] < -50.0, "{within:?}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_track_is_as_loud_as_it_was_set() {
        let Some((dir, clip)) = folder("cut-loud", &[300, 1000]) else { return };
        let source = Source::read(&clip).unwrap();
        let made = source.cut(&part(0.0, 3.0, &[1.0, 0.1]), Encoder::Cpu, false, &NEVER).unwrap();
        let between = loudness(&made, 300) - loudness(&made, 1000);
        assert!((between - 20.0).abs() < 1.5, "{between} dB");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_part_takes_the_place_of_the_video_when_asked() {
        let Some((dir, clip)) = folder("cut-replace", &[300]) else { return };
        let source = Source::read(&clip).unwrap();
        let made = source.cut(&Cut { replace: true, ..part(1.0, 2.0, &[0.0]) }, Encoder::Cpu, false, &NEVER).unwrap();
        assert_eq!((names(&dir), &made), (vec!["Replay 1.mp4".to_string()], &clip));
        let part = Source::read(&clip).unwrap();
        assert!(part.tracks.is_empty() && part.secs() < 1.2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_part_fits_into_a_size() {
        let Some((dir, clip)) = folder("cut-size", &[300, 1000]) else { return };
        let source = Source::read(&clip).unwrap();
        let made = source.cut(&Cut { size_mb: Some(1), ..part(0.5, 2.9, &[1.0, 1.0]) }, Encoder::Cpu, false, &NEVER).unwrap();
        assert!(made.ends_with("Replay 1_Clip_1MB.mp4"));
        assert!(std::fs::metadata(&made).unwrap().len() <= 1024 * 1024);
        assert!((Source::read(&made).unwrap().secs() - 2.4).abs() < 0.1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The color at a place of a picture 640 wide.
    fn color(picture: &[u8], x: usize, y: usize) -> [i32; 3] {
        let at = (y * 640 + x) * 3;
        [0, 1, 2].map(|i| i32::from(picture[at + i]))
    }

    #[test]
    fn a_changed_picture_has_the_blur_the_mark_and_the_same_start() {
        let Some((dir, clip)) = folder("cut-look", &[300]) else { return };
        let source = Source::read(&clip).unwrap();
        let mark = Mark { width: 40, height: 20, rgba: [255, 0, 0, 255].repeat(800) };
        let blurred = Area { x: 0.25, y: 0.25, w: 0.25, h: 0.25 };
        let look = Look { blurs: vec![blurred], mark: Some(mark), ..Look::default() };
        let made = source.cut(&Cut { look, ..part(1.3, 2.8, &[1.0]) }, Encoder::Cpu, false, &NEVER).unwrap();
        let (before, after) = (picture(&clip, "1.3"), picture(&made, "0"));
        // How far the picture is from the one before, on average.
        let change = |xs: std::ops::Range<usize>, ys: std::ops::Range<usize>| {
            let all: Vec<i32> = ys.flat_map(|y| xs.clone().map(move |x| (x, y))).flat_map(|(x, y)| [0, 1, 2].map(|i| (color(&before, x, y)[i] - color(&after, x, y)[i]).abs())).collect();
            f64::from(all.iter().sum::<i32>()) / all.len() as f64
        };
        assert!(change(0..150, 0..80) < 6.0, "{} beside the blur", change(0..150, 0..80));
        assert!(change(170..310, 95..175) > 12.0, "{} in the blur", change(170..310, 95..175));
        // 18 high and 36 wide, 11 from the corner.
        let [r, g, b] = color(&after, 640 - 11 - 18, 360 - 11 - 9);
        assert!(r > 200 && g < 60 && b < 60, "{r} {g} {b} in the mark");
        let part = Source::read(&made).unwrap();
        assert!((part.secs() - 1.5).abs() < 0.1 && part.tracks.len() == 1);
        assert_eq!(names(&dir), ["Replay 1.mp4", "Replay 1_Clip.mp4"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_crop_has_its_own_shape_and_fits_into_a_size() {
        let Some((dir, clip)) = folder("cut-crop", &[300]) else { return };
        let source = Source::read(&clip).unwrap();
        let tall = Area { x: 0.3, y: 0.0, w: 9.0 / 16.0 * 360.0 / 640.0, h: 1.0 };
        let look = Look { crop: Some(tall), ..Look::default() };
        let made = source.cut(&Cut { look: look.clone(), ..part(0.0, 2.0, &[1.0]) }, Encoder::Cpu, false, &NEVER).unwrap();
        // As short as the video, and not a stamp of 202 by 360.
        assert_eq!(size(&made, &NEVER).unwrap(), (360, 642));
        let small = source.cut(&Cut { look, size_mb: Some(1), ..part(0.0, 2.0, &[1.0]) }, Encoder::Cpu, false, &NEVER).unwrap();
        assert!(std::fs::metadata(&small).unwrap().len() <= 1024 * 1024);
        let (width, height) = size(&small, &NEVER).unwrap();
        assert!(height > width);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_cut_leaves_the_video_and_nothing_else() {
        let Some((dir, clip)) = folder("cut-fail", &[300]) else { return };
        let source = Source::read(&clip).unwrap();
        let before = std::fs::read(&clip).unwrap();
        assert!(source.cut(&part(2.0, 2.2, &[1.0]), Encoder::Cpu, false, &NEVER).is_err());
        let stop = AtomicBool::new(true);
        assert!(source.cut(&Cut { replace: true, ..part(0.0, 2.0, &[1.0]) }, Encoder::Cpu, false, &stop).is_err());
        // A track that the video does not have.
        assert!(source.cut(&Cut { replace: true, ..part(0.0, 2.0, &[1.0, 1.0]) }, Encoder::Cpu, false, &NEVER).is_err());
        assert_eq!(names(&dir), ["Replay 1.mp4"]);
        assert_eq!(std::fs::read(&clip).unwrap(), before);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
