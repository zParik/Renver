//! What is shown of a video before it plays: a sheet of small pictures, and
//! how loud each track is over time.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::{run, system};

/// The pictures of a sheet, from left to right and then down.
pub const COLUMNS: u32 = 5;
pub const ROWS: u32 = 4;
pub const PICTURES: u32 = COLUMNS * ROWS;
/// The size of one of them.
pub const WIDTH: u32 = 320;
pub const HEIGHT: u32 = 180;

/// How many values a second the loudness has.
pub const PER_SEC: u32 = 4;
/// Samples a second that are enough to tell how loud it is.
const RATE: u32 = 4000;
/// What counts as silent, in decibels, and how far above it the loudest is.
const QUIET: f64 = -55.0;
const RANGE: f64 = 45.0;

/// Writes the sheet of a video of this length to `made`, a JPEG. Each picture
/// is the key frame before its moment, which is quick to get at.
pub fn sheet(video: &Path, secs: f64, made: &Path, stop: &AtomicBool) -> Result<(), String> {
    let mut command = system::tool("ffmpeg");
    command.args(["-v", "error", "-nostdin", "-y"]);
    let mut filter = String::new();
    for picture in 0..PICTURES {
        let at = secs * (picture as f64 + 0.5) / PICTURES as f64;
        command.args(["-skip_frame", "nokey", "-threads", "1", "-noaccurate_seek", "-ss", &format!("{at:.2}"), "-i"]).arg(video);
        filter.push_str(&format!("[{picture}:V:0]trim=end_frame=1,scale={WIDTH}:{HEIGHT}:force_original_aspect_ratio=increase,crop={WIDTH}:{HEIGHT},setsar=1,setpts=0[p{picture}];"));
    }
    (0..PICTURES).for_each(|picture| filter.push_str(&format!("[p{picture}]")));
    filter.push_str(&format!("concat=n={PICTURES},tile={COLUMNS}x{ROWS},scale=out_range=full,format=yuvj420p"));
    command.args(["-filter_complex", &filter, "-frames:v", "1", "-q:v", "4", "-f", "mjpeg"]).arg(made);
    run(command, false, stop).map(drop)
}

/// One picture of a video at a moment, as a JPEG at `made`.
pub fn picture(video: &Path, at: f64, made: &Path, stop: &AtomicBool) -> Result<(), String> {
    let mut command = system::tool("ffmpeg");
    command.args(["-v", "error", "-nostdin", "-y", "-ss", &format!("{at:.2}"), "-i"]).arg(video);
    command.args(["-frames:v", "1", "-vf", &format!("scale={WIDTH}:{HEIGHT}:force_original_aspect_ratio=increase,crop={WIDTH}:{HEIGHT},scale=out_range=full,format=yuvj420p"), "-q:v", "4", "-f", "mjpeg"]).arg(made);
    run(command, false, stop).map(drop)
}

/// How loud each of the first `tracks` audio tracks is, from 0 to 100,
/// `PER_SEC` times a second. `folder` takes the samples in between.
pub fn loudness(video: &Path, tracks: usize, folder: &Path, stop: &AtomicBool) -> Result<Vec<Vec<u8>>, String> {
    if tracks == 0 {
        return Ok(Vec::new());
    }
    let files: Vec<_> = (0..tracks).map(|track| folder.join(format!("samples-{track}"))).collect();
    let mut command = system::tool("ffmpeg");
    command.args(["-v", "error", "-nostdin", "-y", "-i"]).arg(video);
    for (track, file) in files.iter().enumerate() {
        command.args(["-map", &format!("0:a:{track}"), "-ac", "1", "-ar", &RATE.to_string(), "-f", "s16le"]).arg(file);
    }
    let ran = run(command, false, stop);
    let read = files.iter().map(|file| std::fs::read(file).map(|bytes| levels(&bytes)).map_err(|e| e.to_string())).collect();
    files.iter().for_each(|file| drop(std::fs::remove_file(file)));
    ran.and(read)
}

fn levels(samples: &[u8]) -> Vec<u8> {
    let level = |part: &[u8]| {
        let power = part.chunks_exact(2).map(|sample| (i16::from_le_bytes([sample[0], sample[1]]) as f64 / 32768.0).powi(2)).sum::<f64>() / (part.len() / 2).max(1) as f64;
        ((10.0 * power.max(1e-12).log10() - QUIET) / RANGE * 100.0).clamp(0.0, 100.0) as u8
    };
    samples.chunks((RATE / PER_SEC * 2) as usize).map(level).collect()
}

#[cfg(test)]
mod tests {
    use super::super::tests::folder;
    use super::*;

    static NEVER: AtomicBool = AtomicBool::new(false);

    #[test]
    fn silence_is_0_and_full_sound_is_100() {
        let samples = |value: i16| value.to_le_bytes().repeat((RATE / PER_SEC) as usize);
        assert_eq!(levels(&[samples(0), samples(i16::MAX), samples(327)].concat()), [0, 100, 33]);
        assert_eq!(levels(&[]), [0u8; 0]);
    }

    #[test]
    fn a_video_gives_a_sheet_a_picture_and_its_loudness() {
        let Some((dir, clip)) = folder("preview", &[300, 1000]) else { return };
        let (all, one) = (dir.join("sheet.jpg"), dir.join("one.jpg"));
        sheet(&clip, 3.0, &all, &NEVER).unwrap();
        picture(&clip, 1.5, &one, &NEVER).unwrap();
        let size = |path: &Path| {
            let output = system::tool("ffprobe").args(["-v", "error", "-show_entries", "stream=width,height", "-of", "csv=p=0"]).arg(path).output().unwrap();
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        };
        assert_eq!((size(&all), size(&one)), (format!("{},{}", WIDTH * COLUMNS, HEIGHT * ROWS), format!("{WIDTH},{HEIGHT}")));
        let loud = loudness(&clip, 2, &dir, &NEVER).unwrap();
        assert_eq!(loud.len(), 2);
        assert!(loud.iter().all(|track| track.len().abs_diff(12) <= 1 && track[5] > 50), "{loud:?}");
        assert_eq!(super::super::tests::names(&dir), ["Replay 1.mp4", "one.jpg", "sheet.jpg"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
