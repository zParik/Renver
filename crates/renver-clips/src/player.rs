//! The clip that is open: plays it with all of its tracks at once, and goes
//! where the user points.

use std::path::Path;
use std::time::{Duration, Instant};

use nvr_core::compress::cut::{Mute, silence};
use nvr_core::compress::look::{self, Area};

use crate::mpv::Mpv;

/// The sound is put together again at most this often while a volume moves.
const MIX_PAUSE: Duration = Duration::from_millis(60);

/// In the window's kind of OpenGL, libmpv draws broken rows from the format that
/// graphics cards decode to, so it gets this one.
const PLAIN: &str = "format=yuv420p";

pub struct Player {
    mpv: Mpv,
    /// Where to go, once the last way is done.
    wanted: Option<f64>,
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
        Ok(Self { mpv, wanted: None, volumes: Vec::new(), mutes: Vec::new(), mixed: None, stale: false })
    }

    pub fn mpv(&self) -> &Mpv {
        &self.mpv
    }

    /// Opens a video at a moment, not playing.
    pub fn open(&mut self, path: &Path, at: f64, volumes: &[f32]) -> Result<(), String> {
        (self.wanted, self.stale, self.volumes, self.mutes) = (None, false, volumes.to_vec(), Vec::new());
        self.mpv.set("lavfi-complex", "")?;
        self.mpv.set("pause", "yes")?;
        self.mpv.set("vf", PLAIN)?;
        let options = [option("start", &format!("{at:.3}")), option("lavfi-complex", &mix(volumes, &[]))].join(",");
        self.mpv.run(&["loadfile", &path.to_string_lossy(), "replace", "0", &options])
    }

    /// Lets go of the file.
    pub fn close(&mut self) {
        self.wanted = None;
        let _ = self.mpv.run(&["stop"]);
    }

    pub fn go(&mut self, at: f64) {
        self.wanted = Some(at);
        self.follow();
    }

    /// Starts the next way if the last one is done. Only the newest wish
    /// counts, so that the picture keeps up with the mouse.
    fn follow(&mut self) {
        if self.wanted.is_some() && self.mpv.string("seeking").as_deref() == Some("no") {
            let at = self.wanted.take().unwrap_or_default();
            let _ = self.mpv.run(&["seek", &format!("{at:.3}"), "absolute+exact"]);
        }
    }

    pub fn is_playing(&self) -> bool {
        self.mpv.string("pause").as_deref() == Some("no") && self.mpv.string("eof-reached").as_deref() != Some("yes")
    }

    pub fn pause(&self, pause: bool) {
        let _ = self.mpv.set("pause", if pause { "yes" } else { "no" });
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
        self.wanted.or_else(|| self.mpv.number("time-pos"))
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
        self.mpv.string("idle-active").as_deref() == Some("yes")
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
