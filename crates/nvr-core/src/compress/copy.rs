//! Copies of a video with the sound that the user picks: some of its audio
//! tracks, each on its own or all in one. The picture is taken over as it is,
//! unless the copy has to fit into a size.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use super::{Media, Plan, Settings, Sound, WorkDir, audio_args, checked, copy_path, fitted, put_in_place, run, system, work_path};
use crate::config::{COMPRESS_SIZES, Encoder, Track};

/// Below this rate, in bits per second, a track may be silent. Silence takes
/// about 2 kbit/s of the 160 that a clip gives a track.
const LOW_RATE: u64 = 16_000;
/// The loudest point of a track that nobody hears, in decibels.
const SILENCE: f64 = -70.0;
/// Longest video, in seconds, whose tracks are listened to when it does not
/// say at which rate they are.
const SHORT: f64 = 600.0;
/// Longest list of tracks in the name of a copy, in bytes.
const MAX_NAMES: usize = 40;

/// An audio track of a video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
    /// Which of Renver's tracks it is.
    pub track: Option<Track>,
    /// What the video calls it. Empty when it has no name.
    pub name: String,
    rate: Option<u64>,
}

/// A video to copy.
#[derive(Debug, Clone)]
pub struct Source {
    pub path: PathBuf,
    pub tracks: Vec<Heard>,
    pub(super) media: Media,
}

/// What the copy is to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wish {
    pub sound: Sound,
    /// The size in MB that it has to fit into. Without one the picture stays
    /// as it is.
    pub size_mb: Option<u32>,
}

/// Reads the tracks from what `ffprobe` prints, one line for each.
fn parse(text: &str) -> Vec<Heard> {
    let track = |line: &str| {
        let value = |key: &str| line.split('|').filter_map(|entry| entry.split_once('=')).find(|(name, _)| *name == key).map(|(_, value)| value.trim());
        let handler = value("tag:handler_name").unwrap_or_default();
        let track = Track::ALL.into_iter().find(|track| track.title() == handler);
        // Most programs write the same handler for every track.
        let own = |name: &&str| !name.is_empty() && !name.contains("Handler");
        let name = [value("tag:title"), Some(handler), value("tag:language").filter(|language| *language != "und")].into_iter().flatten().find(own);
        Heard { track, name: name.unwrap_or_default().to_string(), rate: value("bit_rate").and_then(|rate| rate.parse().ok()) }
    };
    text.lines().filter(|line| line.contains("index=")).map(track).collect()
}

impl Source {
    pub fn read(path: &Path) -> Result<Self, String> {
        let never = AtomicBool::new(false);
        let path = std::path::absolute(path).map_err(|e| e.to_string())?;
        let media = Media::read(&path, &never)?;
        let mut command = system::tool("ffprobe");
        command.args(["-v", "error", "-select_streams", "a", "-of", "compact=p=0", "-show_entries", "stream=index,bit_rate:stream_tags=handler_name,title,language"]).arg(&path);
        let tracks = parse(&run(command, false, &never)?.text);
        Ok(Self { path, tracks, media })
    }

    pub fn secs(&self) -> f64 {
        self.media.secs
    }

    pub fn bytes(&self) -> u64 {
        self.media.bytes
    }

    /// Lines of the picture.
    pub fn height(&self) -> u32 {
        self.media.height
    }

    pub fn fps(&self) -> f64 {
        self.media.fps
    }

    /// A video that is not there, for tests of what is shown of one.
    #[cfg(test)]
    pub(crate) fn sample(name: &str, secs: f64, bytes: u64, tracks: &[(Option<Track>, &str)]) -> Self {
        let tracks: Vec<Heard> = tracks.iter().map(|(track, name)| Heard { track: *track, name: name.to_string(), rate: Some(160_000) }).collect();
        Self { path: PathBuf::from(name), media: Media { secs, bytes, height: 1440, fps: 60.0, audio_tracks: 1, sounds: tracks.len() }, tracks }
    }

    /// Whether Renver recorded it. The tracks of any other video may be the
    /// same speech in several languages.
    pub fn is_clip(&self) -> bool {
        !self.tracks.is_empty() && self.tracks.iter().all(|heard| heard.track.is_some())
    }

    /// The sizes in MB that are smaller than the video and that a copy with
    /// this sound can fit into.
    pub fn sizes(&self, sound: &Sound) -> Vec<u32> {
        let fits = |size: &u32| {
            let limit = Settings { size_mb: *size, encoder: Encoder::Cpu, keep_original: true }.limit();
            limit < self.media.bytes && Plan::possible(&self.media, sound, limit)
        };
        COMPRESS_SIZES.into_iter().filter(fits).collect()
    }

    /// Whether nothing can be heard in the track. Listens to it only when it
    /// is so small that this may be.
    pub fn is_silent(&self, track: usize, stop: &AtomicBool) -> bool {
        match self.tracks[track].rate {
            Some(rate) if rate >= LOW_RATE => return false,
            None if self.media.secs > SHORT => return false,
            _ => {}
        }
        let mut command = system::tool("ffmpeg");
        command.args(["-v", "info", "-nostats", "-nostdin", "-i"]).arg(&self.path);
        command.args(["-map", &format!("0:a:{track}"), "-af", "volumedetect", "-f", "null", system::NOTHING]);
        run(command, false, stop).is_ok_and(|output| is_silence(&output.errors))
    }

    /// The end of the name of such a copy.
    fn suffix(&self, wish: &Wish) -> String {
        let picked = &wish.sound.tracks;
        let all = picked.len() == self.tracks.len();
        let names: Vec<String> = picked.iter().map(|&track| self.tracks[track].track.map_or(format!("Track{}", track + 1), |track| track.title().to_string())).collect();
        let names = names.join("_");
        let what = match (all, wish.size_mb) {
            (true, Some(_)) => String::new(),
            (true, None) if wish.sound.mixed && picked.len() > 1 => "Mixed".to_string(),
            (true, None) => "Copy".to_string(),
            _ if picked.is_empty() => "NoSound".to_string(),
            _ if names.len() > MAX_NAMES => format!("{}Tracks", picked.len()),
            _ => names,
        };
        let size = wish.size_mb.map(|size| format!("{size}MB"));
        [Some(what).filter(|what| !what.is_empty()), size].into_iter().flatten().collect::<Vec<_>>().join("_")
    }

    /// Makes the copy beside the video, which stays. Gives its path.
    pub fn save(&self, wish: &Wish, encoder: Encoder, game: bool, stop: &AtomicBool) -> Result<PathBuf, String> {
        let work = WorkDir::create(work_path(&self.path, wish.size_mb.unwrap_or(0))?)?;
        let Some(size_mb) = wish.size_mb else {
            let kind = self.kind();
            let made = work.path.join(format!("copy.{kind}"));
            self.rewrap(&wish.sound, &made, game, stop)?;
            return put_in_place(&made, copy_path(&self.path, &self.suffix(wish), kind));
        };
        #[cfg(windows)]
        let encoder = system::encoder(encoder);
        let settings = Settings { size_mb, encoder, keep_original: true };
        fitted(&self.path, &self.media, &wish.sound, settings, game, &work, stop)?;
        put_in_place(&work.path.join(super::COPY), copy_path(&self.path, &self.suffix(wish), "mp4"))
    }

    /// The kind of file for a copy with the same picture: that of the video if
    /// it takes the usual sound, and otherwise one that takes everything.
    fn kind(&self) -> &'static str {
        let kind = self.path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        ["mp4", "mov"].into_iter().find(|known| *known == kind).unwrap_or("mkv")
    }

    /// Writes the picture as it is and this sound to `made`.
    fn rewrap(&self, sound: &Sound, made: &Path, game: bool, stop: &AtomicBool) -> Result<(), String> {
        let mut command = system::tool("ffmpeg");
        command.args(["-v", "error", "-nostdin", "-y", "-i"]).arg(&self.path).args(["-map", "0:V", "-c:v", "copy"]).args(audio_args(sound, None));
        if sound.streams() > 0 {
            // Players begin with the track that is marked.
            command.args(["-disposition:a", "0", "-disposition:a:0", "default"]);
        }
        if sound.mixed && sound.tracks.len() > 1 {
            command.args(["-metadata:s:a:0", "title=Mixed", "-metadata:s:a:0", "handler_name=Mixed"]);
        }
        command.arg(made);
        run(command, game, stop)?;
        checked(made, &self.media, sound, stop).map(drop)
    }
}

/// Makes a copy of the video with this track alone, and says so in words for the
/// user.
pub fn save_track(video: &Path, track: Track, game: bool, stop: &AtomicBool) -> Result<String, String> {
    let source = Source::read(video)?;
    let name = track.title();
    let index = source.tracks.iter().position(|heard| heard.track == Some(track)).ok_or_else(|| format!("it has no {name} track"))?;
    let wish = Wish { sound: Sound { tracks: vec![index], mixed: true }, size_mb: None };
    let copy = source.save(&wish, Encoder::Cpu, game, stop)?;
    let silent = if source.is_silent(index, stop) { format!(". Its {name} track is silent") } else { String::new() };
    Ok(format!("Copy saved: {}{silent}", copy.display()))
}

/// What `copy` is asked to do by the arguments after it.
#[derive(Debug, PartialEq, Eq)]
pub enum Request<'a> {
    /// To ask in the window what the copy is to hold.
    Ask(&'a Path),
    /// To keep one track of each video.
    Keep(Track, Vec<&'a Path>),
}

impl<'a> Request<'a> {
    pub fn read(args: &'a [OsString]) -> Result<Self, String> {
        match args {
            [flag, track, videos @ ..] if flag == "--track" => {
                let track = track.to_str().and_then(Track::from_key).ok_or("--track must be game, background, mic or discord")?;
                if videos.is_empty() { Err("no video given".to_string()) } else { Ok(Self::Keep(track, videos.iter().map(Path::new).collect())) }
            }
            [video] => Ok(Self::Ask(Path::new(video))),
            [] => Err("no video given".to_string()),
            _ => Err("the window takes one video at a time".to_string()),
        }
    }
}

/// Whether `volumedetect` found nothing that can be heard.
fn is_silence(printed: &str) -> bool {
    let after = |key: &str| printed.split(key).nth(1).and_then(|rest| rest.split_whitespace().next());
    match after("max_volume: ") {
        Some(loudest) => loudest.parse().is_ok_and(|loudest: f64| loudest < SILENCE),
        None => after("n_samples: ") == Some("0"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{folder, loudness, names};
    use super::*;

    static NEVER: AtomicBool = AtomicBool::new(false);

    fn wish(tracks: &[usize], mixed: bool, size_mb: Option<u32>) -> Wish {
        Wish { sound: Sound { tracks: tracks.to_vec(), mixed }, size_mb }
    }

    /// The picture of a video, as a number that changes with every bit of it.
    fn picture(path: &Path) -> String {
        let output = system::tool("ffmpeg").args(["-v", "error", "-i"]).arg(path).args(["-map", "0:v", "-c", "copy", "-f", "md5", "-"]).output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    }

    #[test]
    fn the_tracks_are_read_with_their_names() {
        let text = "index=1|bit_rate=159435|tag:handler_name=Game\nindex=2|bit_rate=N/A|tag:language=eng|tag:handler_name=SoundHandler|tag:title=Director\nindex=3|tag:language=und|tag:handler_name=SoundHandler\nindex=4|tag:language=fra\n";
        let heard = |track, name: &str, rate| Heard { track, name: name.to_string(), rate };
        assert_eq!(parse(text), [heard(Some(Track::Game), "Game", Some(159_435)), heard(None, "Director", None), heard(None, "", None), heard(None, "fra", None)]);
        assert_eq!(parse(""), []);
    }

    #[test]
    fn silence_is_told_from_a_quiet_sound() {
        assert!(is_silence("[x] n_samples: 960\n[x] mean_volume: -91.0 dB\n[x] max_volume: -91.0 dB\n"));
        assert!(!is_silence("[x] n_samples: 960\n[x] mean_volume: -80.2 dB\n[x] max_volume: -41.5 dB\n"));
        assert!(is_silence("[x] n_samples: 0\n") && !is_silence("nothing of the kind"));
    }

    #[test]
    fn a_copy_keeps_the_picture_and_only_the_picked_track() {
        let Some((dir, clip)) = folder("pick", &[400, 1500, 6000]) else { return };
        let source = Source::read(&clip).unwrap();
        assert!(source.is_clip() && source.tracks.len() == 3);
        let copy = source.save(&wish(&[1], true, None), Encoder::Cpu, false, &NEVER).unwrap();
        assert_eq!(names(&dir), ["Replay 1.mp4", "Replay 1_Background.mp4"]);
        assert_eq!(picture(&copy), picture(&clip));
        assert!(loudness(&copy, 1500) > -35.0 && loudness(&copy, 400) < -40.0 && loudness(&copy, 6000) < -40.0);
        // It is still a clip of Renver, with the name of the track.
        assert_eq!(Source::read(&copy).unwrap().tracks[0].track, Some(Track::Background));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_track_is_kept_by_its_name() {
        let Some((dir, clip)) = folder("keep", &[400, 1500]) else { return };
        let said = save_track(&clip, Track::Background, false, &NEVER).unwrap();
        let copy = dir.join("Replay 1_Background.mp4");
        assert_eq!(said, format!("Copy saved: {}", copy.display()));
        assert!(loudness(&copy, 1500) > -35.0 && loudness(&copy, 400) < -40.0);
        assert_eq!(save_track(&clip, Track::Discord, false, &NEVER), Err("it has no Discord track".to_string()));
        assert_eq!(names(&dir).len(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_arguments_open_the_window_or_name_a_track() {
        let args = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
        let (one, track, two) = (args(&["a b.mp4"]), args(&["--track", "mic", "a.mp4", "b.mp4"]), args(&["a.mp4", "b.mp4"]));
        assert_eq!(Request::read(&one), Ok(Request::Ask(Path::new("a b.mp4"))));
        assert_eq!(Request::read(&track), Ok(Request::Keep(Track::Mic, vec![Path::new("a.mp4"), Path::new("b.mp4")])));
        assert_eq!(Request::read(&two), Err("the window takes one video at a time".to_string()));
        for wrong in [&[][..], &["--track", "desktop", "a.mp4"], &["--track", "mic"], &["--track"]] {
            let wrong = args(wrong);
            // A video can have any name, also this one.
            assert_eq!(Request::read(&wrong).is_err(), wrong.len() != 1, "{wrong:?}");
        }
    }

    #[test]
    fn a_mix_holds_every_picked_track_and_separate_ones_stay_apart() {
        let Some((dir, clip)) = folder("mix", &[400, 1500, 6000]) else { return };
        let source = Source::read(&clip).unwrap();
        let mix = source.save(&wish(&[0, 1, 2], true, None), Encoder::Cpu, false, &NEVER).unwrap();
        assert!(mix.ends_with("Replay 1_Mixed.mp4"), "{mix:?}");
        assert_eq!(picture(&mix), picture(&clip));
        assert_eq!(Source::read(&mix).unwrap().tracks.len(), 1);
        for tone in [400, 1500, 6000] {
            assert!(loudness(&mix, tone) > -35.0, "{tone} Hz is at {} dB", loudness(&mix, tone));
        }
        let apart = source.save(&wish(&[0, 2], false, None), Encoder::Cpu, false, &NEVER).unwrap();
        assert!(apart.ends_with("Replay 1_Game_Microphone.mp4"), "{apart:?}");
        let tracks = Source::read(&apart).unwrap().tracks;
        assert_eq!(tracks.iter().map(|heard| heard.track).collect::<Vec<_>>(), [Some(Track::Game), Some(Track::Mic)]);
        let none = source.save(&wish(&[], true, None), Encoder::Cpu, false, &NEVER).unwrap();
        assert!(none.ends_with("Replay 1_NoSound.mp4") && Source::read(&none).unwrap().tracks.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_small_copy_has_the_picked_sound_and_fits() {
        let Some((dir, clip)) = folder("small", &[400, 1500]) else { return };
        let source = Source::read(&clip).unwrap();
        let one = source.save(&wish(&[1], true, Some(1)), Encoder::Cpu, false, &NEVER).unwrap();
        assert!(one.ends_with("Replay 1_Background_1MB.mp4"), "{one:?}");
        assert!(std::fs::metadata(&one).unwrap().len() <= 1 << 20);
        assert!(loudness(&one, 1500) > -35.0 && loudness(&one, 400) < -40.0);
        let both = source.save(&wish(&[0, 1], false, Some(1)), Encoder::Cpu, false, &NEVER).unwrap();
        assert!(both.ends_with("Replay 1_1MB.mp4") && std::fs::metadata(&both).unwrap().len() <= 1 << 20);
        assert_eq!(Source::read(&both).unwrap().tracks.len(), 2);
        // Every size on offer is larger than this clip.
        assert!(source.sizes(&Sound::mix_of(2)).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_silent_track_is_found_and_one_short_sound_is_enough_not_to_be() {
        let Some((dir, clip)) = folder("silent", &[400]) else { return };
        let mixed = dir.join("tracks.mp4");
        let output = system::tool("ffmpeg")
            .args(["-v", "error", "-i"]).arg(&clip)
            .args(["-f", "lavfi", "-t", "60", "-i", "anullsrc=r=48000:cl=stereo", "-f", "lavfi", "-t", "60", "-i", "aevalsrc=if(lt(t\\,0.3)\\,sin(2500*t)\\,0):s=48000:d=60"])
            .args(["-map", "0", "-map", "1", "-map", "2", "-c:v", "copy", "-c:a", "aac", "-b:a", "160k"]).arg(&mixed).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let source = Source::read(&mixed).unwrap();
        assert!(source.tracks[1..].iter().all(|heard| heard.rate.is_some_and(|rate| rate < LOW_RATE)), "{:?}", source.tracks);
        assert_eq!([0, 1, 2].map(|track| source.is_silent(track, &NEVER)), [false, true, false]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_video_of_another_program_is_copied_into_a_file_that_takes_it() {
        let Some((dir, clip)) = folder("other", &[400]) else { return };
        let other = dir.join("-old [1] 100%.avi");
        let output = system::tool("ffmpeg").args(["-v", "error", "-i"]).arg(&clip).args(["-c:v", "mpeg4", "-c:a", "pcm_s16le"]).arg(&other).output().unwrap();
        assert!(output.status.success());
        let source = Source::read(&other).unwrap();
        assert!(!source.is_clip());
        let copy = source.save(&wish(&[], true, None), Encoder::Cpu, false, &NEVER).unwrap();
        assert!(copy.ends_with("-old [1] 100%_NoSound.mkv"), "{copy:?}");
        let copy = source.save(&wish(&[0], true, None), Encoder::Cpu, false, &NEVER).unwrap();
        assert!(copy.ends_with("-old [1] 100%_Copy.mkv") && loudness(&copy, 400) > -35.0, "{copy:?}");
        assert!(Source::read(&dir.join("missing.mp4")).is_err());
        assert_eq!(names(&dir).len(), 4, "nothing is left over");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
