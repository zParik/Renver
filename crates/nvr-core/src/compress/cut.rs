//! A part of a video as a video of its own, which sounds as it was heard: all
//! tracks in one, each as loud as the user set it.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use super::copy::Source;
use super::{COPY, Encoder, MIX_KBPS, Media, Settings, Sound, WorkDir, checked, copy_path, fitted, put_in_place, run, system, work_path};

/// The shortest part, in seconds.
pub const SHORTEST: f64 = 1.0;

/// Which part of a video, and what becomes of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Cut {
    /// Where it starts and ends in the video, in seconds.
    pub from: f64,
    pub to: f64,
    /// How loud each audio track is, 1 for as it is and 0 for silent.
    pub volumes: Vec<f32>,
    /// The size in MB that it has to fit into. Without one the picture stays
    /// as it is.
    pub size_mb: Option<u32>,
    /// Put it in the place of the video, which is gone then.
    pub replace: bool,
}

/// The filter that makes one sound of the tracks that are heard. `None` when
/// there are none.
fn mix(volumes: &[f32]) -> Option<String> {
    let heard: Vec<(usize, f32)> = volumes.iter().copied().enumerate().filter(|(_, volume)| *volume > 0.0).collect();
    let each: String = heard.iter().map(|(track, volume)| format!("[0:a:{track}]volume={volume:.3}[a{track}];")).collect();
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
        let filter = mix(&cut.volumes);
        let made = work.path.join("cut.mp4");
        let damaged = self.take(from, to, filter.as_deref(), &made, game, stop)?;
        // What could not be read is still in the video, so that one stays.
        let replace = cut.replace && !damaged;
        let sound = Sound { tracks: if filter.is_some() { vec![0] } else { Vec::new() }, mixed: true };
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
            command.args(["-filter_complex", filter, "-map", "[mix]", "-c:a", "aac", "-b:a", &format!("{MIX_KBPS}k"), "-ac", "2"]);
        }
        command.args(["-map", "0:V:0", "-c:v", "copy", "-movflags", "+faststart"]).arg(made);
        run(command, game, stop).map(|output| output.complained)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{folder, loudness, names};
    use super::*;

    static NEVER: AtomicBool = AtomicBool::new(false);

    fn part(from: f64, to: f64, volumes: &[f32]) -> Cut {
        Cut { from, to, volumes: volumes.to_vec(), size_mb: None, replace: false }
    }

    /// The first picture of `path` from `at` on.
    fn picture(path: &Path, at: &str) -> Vec<u8> {
        let output = system::tool("ffmpeg").args(["-v", "error", "-ss", at, "-i"]).arg(path).args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]).output().unwrap();
        assert_eq!(output.stdout.len(), 640 * 360 * 3);
        output.stdout
    }

    #[test]
    fn silent_tracks_are_left_out_of_the_mix() {
        assert_eq!(mix(&[0.0, 0.0]), None);
        assert_eq!(mix(&[]), None);
        assert_eq!(mix(&[1.0, 0.0, 0.5]).unwrap(), "[0:a:0]volume=1.000[a0];[0:a:2]volume=0.500[a2];[a0][a2]amix=inputs=2:duration=longest:normalize=0,alimiter=limit=0.95:level=false[mix]");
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
