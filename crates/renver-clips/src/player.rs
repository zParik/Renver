//! The clip that is open: plays it with all of its tracks at once, and goes
//! where the user points.

use std::path::Path;
use std::time::{Duration, Instant};

use nvr_core::compress::cut::{Mute, silence};
use nvr_core::compress::look::{self, Area};

use crate::mpv::{Mpv, Watch};

/// The sound is put together again at most this often while a volume moves.
const MIX_PAUSE: Duration = Duration::from_millis(60);
/// What the player tells of by itself.
const FLAGS: [&str; 3] = ["pause", "eof-reached", "idle-active"];
const NUMBERS: [&str; 4] = ["time-pos", "video-params/aspect", "width", "height"];
/// A way that takes longer is not waited for: the next one starts.
const WAY_PATIENCE: Duration = Duration::from_secs(2);
/// How long the player may take to say that it is somewhere else, after it
/// was told to go there, and after a video was opened.
const HEARD_WITHIN: Duration = Duration::from_millis(250);
const OPENED_WITHIN: Duration = Duration::from_secs(2);

/// In the window's kind of OpenGL, libmpv draws broken rows from the format that
/// graphics cards decode to, so it gets this one.
const PLAIN: &str = "format=yuv420p";

/// Where the player was told to go.
struct Way {
    to: f64,
    since: Instant,
    /// Where it said it was then. Until it says something else, it has not
    /// heard of the way.
    before: Option<f64>,
    heard_within: Duration,
}

pub struct Player {
    mpv: Mpv,
    _watch: Watch,
    /// Where to go, once the last way is done.
    wanted: Option<f64>,
    going: Option<Way>,
    volumes: Vec<f32>,
    mutes: Vec<Mute>,
    mixed: Option<Instant>,
    stale: bool,
}

/// All tracks in one sound, each with its volume and silent where it is muted.
fn mix(volumes: &[f32], mutes: &[Mute]) -> String {
    if volumes.is_empty() {
        return String::new();
    }
    let each: String = volumes.iter().enumerate().map(|(i, volume)| format!("[aid{}]volume={volume:.3}{}[a{i}];", i + 1, silence(mutes, i, 0.0))).collect();
    let names: String = (0..volumes.len()).map(|i| format!("[a{i}]")).collect();
    format!("{each}{names}amix=inputs={}:normalize=0,alimiter=limit=0.95:level=false[ao]", volumes.len())
}

/// An option for one file, whatever signs are in it.
fn option(name: &str, value: &str) -> String {
    format!("{name}=%{}%{value}", value.len())
}

impl Player {
    pub fn new() -> Result<Self, String> {
        let mpv = Mpv::new(&[
            ("config", "no"),
            ("load-scripts", "no"),
            ("ytdl", "no"),
            ("osc", "no"),
            ("input-default-bindings", "no"),
            ("terminal", "no"),
            ("audio-client-name", "Renver Clips"),
            ("vo", "libmpv"),
            ("hwdec", "auto-copy-safe"),
            ("vf", PLAIN),
            ("keep-open", "yes"),
            ("hr-seek", "yes"),
            // What Renver recorded has no subtitles, but other videos may.
            ("sid", "no"),
        ])?;
        let watch = mpv.watch(&FLAGS, &NUMBERS)?;
        #[cfg(feature = "drive")]
        mpv.watch_also(&["estimated-vf-fps", "frame-drop-count", "vo-delayed-frame-count", "decoder-frame-drop-count"], &["hwdec-current"])?;
        Ok(Self { mpv, _watch: watch, wanted: None, going: None, volumes: Vec::new(), mutes: Vec::new(), mixed: None, stale: false })
    }

    fn way(&self, to: f64, heard_within: Duration) -> Way {
        Way { to, since: Instant::now(), before: self.mpv.number("time-pos"), heard_within }
    }

    fn set_pause(&self, pause: bool) -> Result<(), String> {
        self.mpv.assume("pause", pause);
        self.mpv.set("pause", if pause { "yes" } else { "no" })
    }

    pub fn mpv(&self) -> &Mpv {
        &self.mpv
    }

    /// Opens a video at a moment, not playing.
    pub fn open(&mut self, path: &Path, at: f64, volumes: &[f32]) -> Result<(), String> {
        (self.wanted, self.stale, self.volumes, self.mutes) = (None, false, volumes.to_vec(), Vec::new());
        // Until the video is open, the player still says where the last one was.
        self.going = Some(self.way(at, OPENED_WITHIN));
        self.mpv.set("lavfi-complex", "")?;
        self.set_pause(true)?;
        self.mpv.set("vf", PLAIN)?;
        let options = [option("start", &format!("{at:.3}")), option("lavfi-complex", &mix(volumes, &[]))].join(",");
        self.mpv.run(&["loadfile", &path.to_string_lossy(), "replace", "0", &options])
    }

    /// Lets go of the file.
    pub fn close(&mut self) {
        (self.wanted, self.going) = (None, None);
        let _ = self.mpv.run(&["stop"]);
    }

    pub fn go(&mut self, at: f64) {
        self.wanted = Some(at);
        self.follow();
    }

    /// Starts the next way if the last one is done. Only the newest wish
    /// counts, so that the picture keeps up with the mouse.
    fn follow(&mut self) {
        let busy = self.mpv.is_on_the_way() && self.going.as_ref().is_some_and(|way| way.since.elapsed() < WAY_PATIENCE);
        if !busy && let Some(at) = self.wanted.take() {
            self.going = Some(self.way(at, HEARD_WITHIN));
            let _ = self.mpv.go(at);
        }
    }

    pub fn is_playing(&self) -> bool {
        self.mpv.flag("pause") == Some(false) && self.mpv.flag("eof-reached") != Some(true)
    }

    pub fn pause(&self, pause: bool) {
        let _ = self.set_pause(pause);
    }

    /// Plays this part again and again once it is inside of it.
    pub fn repeat(&self, from: f64, to: f64) {
        let _ = self.mpv.set("ab-loop-a", &format!("{from:.3}"));
        let _ = self.mpv.set("ab-loop-b", &format!("{to:.3}"));
    }

    pub fn set_volume(&mut self, track: usize, volume: f32) {
        if let Some(old) = self.volumes.get_mut(track) {
            *old = volume;
            self.stale = true;
        }
    }

    pub fn mute(&mut self, mutes: Vec<Mute>) {
        self.stale |= self.mutes != mutes;
        self.mutes = mutes;
    }

    /// Where it is, if a video is open. To be called often: does what waits.
    pub fn at(&mut self) -> Option<f64> {
        if self.stale && self.mixed.is_none_or(|last| last.elapsed() > MIX_PAUSE) {
            (self.stale, self.mixed) = (false, Some(Instant::now()));
            let _ = self.mpv.set("lavfi-complex", &mix(&self.volumes, &self.mutes));
        }
        self.follow();
        let said = self.mpv.number("time-pos");
        if let Some(way) = &self.going {
            if said == way.before && way.since.elapsed() < way.heard_within {
                return Some(self.wanted.unwrap_or(way.to));
            }
            if !self.mpv.is_on_the_way() {
                self.going = None;
            }
        }
        self.wanted.or(said)
    }

    /// Shows the picture with these areas blurred.
    pub fn blur(&mut self, areas: &[Area]) {
        let size = self.mpv.number("width").zip(self.mpv.number("height")).map(|(width, height)| (width as u32, height as u32));
        let Some(size) = size else { return };
        let graph = look::blur(areas, size);
        let _ = self.mpv.set("vf", &if graph.is_empty() { PLAIN.to_string() } else { format!("{PLAIN},lavfi=graph=%{}%{graph}", graph.len()) });
        // A picture that stands still is only drawn again when it is looked for.
        if !self.is_playing()
            && let Some(at) = self.wanted.or_else(|| self.mpv.number("time-pos"))
        {
            self.go(at);
        }
    }

    /// Width of the picture for each line of it.
    pub fn shape(&self) -> Option<f64> {
        self.mpv.number("video-params/aspect").filter(|shape| *shape > 0.0)
    }

    /// Whether no video is open, because it is gone or not one.
    pub fn is_empty(&self) -> bool {
        self.mpv.flag("idle-active") == Some(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_track_is_in_the_sound_with_its_volume() {
        assert_eq!(mix(&[1.0, 0.0], &[]), "[aid1]volume=1.000[a0];[aid2]volume=0.000[a1];[a0][a1]amix=inputs=2:normalize=0,alimiter=limit=0.95:level=false[ao]");
        assert_eq!(mix(&[], &[]), "");
        let muted = mix(&[1.0, 0.5], &[Mute { track: 1, from: 2.0, to: 3.5 }]);
        assert!(muted.starts_with("[aid1]volume=1.000[a0];[aid2]volume=0.500,volume=0:enable='between(t,2.000,3.500)'[a1];"), "{muted}");
        assert_eq!(option("start", "1,5"), "start=%3%1,5");
    }
}
