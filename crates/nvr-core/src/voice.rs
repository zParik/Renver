//! A spoken phrase that saves a clip.
//!
//! The user says the phrase a few times, and each take becomes a template.
//! After that the sound of the microphone is compared with the templates all
//! the time. Both are turned into cepstral coefficients, 100 times a second,
//! and dynamic time warping says how far the last moments of the microphone
//! are from a template. No model is used, so the phrase works for the voice
//! that recorded it and for no other.

use std::collections::VecDeque;
use std::f32::consts::PI;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::config::Config;

/// The sample rate that this module takes, mono.
pub const RATE: usize = 16_000;
/// Frames in a second.
pub const FRAMES: usize = RATE / HOP;

const WINDOW: usize = 400;
const HOP: usize = 160;
const FFT: usize = 512;
const BANDS: usize = 26;
const STATIC: usize = 12;
const DIMS: usize = STATIC * 2;
/// How much louder than the quietest recent sound a frame must be to count as
/// speech, as a natural logarithm of power (about 9 dB).
const SPEECH: f32 = 2.0;
/// The shortest and the longest phrase, in frames.
const SHORTEST: usize = 3 * FRAMES / 10;
const LONGEST: usize = 2 * FRAMES;
/// A pause in a phrase is no longer than this many frames.
const GAP: usize = FRAMES / 4;
/// The microphone is compared with the templates once in this many frames.
const STEP: usize = 4;
/// How many frames of the microphone are kept.
const KEPT: usize = 4 * FRAMES;
/// After the phrase was heard, a repeat of it within this many frames is not
/// reported, and the wait starts again from the repeat. Someone who says the
/// phrase over and over gets one clip.
const PAUSE: usize = 5 * FRAMES;
/// How much farther than the takes are from each other the microphone may be
/// from a template.
pub const TOLERANCE: f32 = 1.5;
/// The longest take of a phrase is at most this many times as long as the
/// shortest. Takes that differ more were not cut at the same places, and a
/// phrase made of them is heard in any speech.
pub const EVEN: f32 = 1.4;
/// Sound that is this much quieter than the voice, in each band, is not looked
/// at: a part of the power of all bands in an average frame.
const QUIET: f32 = 1e-4;

/// The power in each band of one frame.
type Spectrum = [f32; BANDS];
type Cepstrum = [f32; STATIC];
type Feature = [f32; DIMS];

/// Turns samples into one spectrum and one loudness for every 10 ms.
struct Front {
    pending: Vec<f32>,
    last: f32,
    window: [f32; WINDOW],
    /// For every band, the first bin and the weights from there on.
    bands: Vec<(usize, Vec<f32>)>,
}

/// The numbers that turn a spectrum into a cepstrum.
struct Cosines {
    cosines: [[f32; BANDS]; STATIC],
    lifter: [f32; STATIC],
}

impl Cosines {
    fn new() -> Cosines {
        let mut cosines = [[0.0; BANDS]; STATIC];
        let mut lifter = [0.0; STATIC];
        for index in 0..STATIC {
            let order = (index + 1) as f32;
            for band in 0..BANDS {
                cosines[index][band] = (PI * order * (band as f32 + 0.5) / BANDS as f32).cos();
            }
            lifter[index] = 1.0 + 11.0 * (PI * order / 22.0).sin();
        }
        Cosines { cosines, lifter }
    }

    /// The cepstrum of `gain` times a spectrum with `added` on top of it.
    fn cepstrum(&self, spectrum: &Spectrum, gain: f32, added: &Spectrum) -> Cepstrum {
        let mut logs = [0.0f32; BANDS];
        for band in 0..BANDS {
            logs[band] = (spectrum[band] * gain + added[band]).ln();
        }
        let mut cepstrum = [0.0; STATIC];
        for index in 0..STATIC {
            let sum: f32 = (0..BANDS).map(|band| self.cosines[index][band] * logs[band]).sum();
            cepstrum[index] = sum * self.lifter[index];
        }
        cepstrum
    }
}

impl Front {
    fn new() -> Front {
        let mut window = [0.0; WINDOW];
        for (index, value) in window.iter_mut().enumerate() {
            *value = 0.54 - 0.46 * (2.0 * PI * index as f32 / (WINDOW - 1) as f32).cos();
        }
        let mel = |hz: f32| 2595.0 * (1.0 + hz / 700.0).log10();
        let hz = |mel: f32| 700.0 * (10f32.powf(mel / 2595.0) - 1.0);
        let (low, high) = (mel(100.0), mel(7000.0));
        let edge = |index: usize| hz(low + (high - low) * index as f32 / (BANDS + 1) as f32) * FFT as f32 / RATE as f32;
        let mut bands = Vec::new();
        for band in 0..BANDS {
            let (left, middle, right) = (edge(band), edge(band + 1), edge(band + 2));
            let first = left.ceil() as usize;
            let weights = (first..=right.floor() as usize)
                .map(|bin| if (bin as f32) < middle { (bin as f32 - left) / (middle - left) } else { (right - bin as f32) / (right - middle) })
                .collect();
            bands.push((first, weights));
        }
        Front { pending: Vec::new(), last: 0.0, window, bands }
    }

    fn push(&mut self, samples: &[f32], mut frame: impl FnMut(Spectrum, f32)) {
        self.pending.extend_from_slice(samples);
        let mut start = 0;
        while start + WINDOW <= self.pending.len() {
            let block = &self.pending[start..start + WINDOW];
            let (mut real, mut imaginary) = ([0.0f32; FFT], [0.0f32; FFT]);
            let mut before = if start == 0 { self.last } else { self.pending[start - 1] };
            for index in 0..WINDOW {
                real[index] = (block[index] - 0.97 * before) * self.window[index];
                before = block[index];
            }
            transform(&mut real, &mut imaginary);
            let mut power = [0.0f32; FFT / 2 + 1];
            let mut loudness = 1e-10;
            for bin in 0..=FFT / 2 {
                power[bin] = real[bin] * real[bin] + imaginary[bin] * imaginary[bin];
                loudness += power[bin];
            }
            let mut spectrum = [0.0f32; BANDS];
            for (band, (first, weights)) in self.bands.iter().enumerate() {
                spectrum[band] = weights.iter().enumerate().map(|(offset, weight)| weight * power[first + offset]).sum();
            }
            frame(spectrum, loudness.ln());
            start += HOP;
        }
        if start > 0 {
            self.last = self.pending[start - 1];
            self.pending.drain(..start);
        }
    }
}

/// The Fourier transform of 512 values, in place.
fn transform(real: &mut [f32; FFT], imaginary: &mut [f32; FFT]) {
    let mut swap = 0;
    for index in 1..FFT {
        let mut bit = FFT >> 1;
        while swap & bit != 0 {
            swap ^= bit;
            bit >>= 1;
        }
        swap |= bit;
        if index < swap {
            real.swap(index, swap);
            imaginary.swap(index, swap);
        }
    }
    let mut size = 2;
    while size <= FFT {
        let angle = -2.0 * PI / size as f32;
        for start in (0..FFT).step_by(size) {
            for offset in 0..size / 2 {
                let (sine, cosine) = (angle * offset as f32).sin_cos();
                let (a, b) = (start + offset, start + offset + size / 2);
                let (re, im) = (real[b] * cosine - imaginary[b] * sine, real[b] * sine + imaginary[b] * cosine);
                (real[b], imaginary[b]) = (real[a] - re, imaginary[a] - im);
                (real[a], imaginary[a]) = (real[a] + re, imaginary[a] + im);
            }
        }
        size *= 2;
    }
}

/// Follows the quietest recent sound and says which frames are speech.
struct Gate {
    floor: Option<f32>,
}

impl Gate {
    fn speech(&mut self, loudness: f32) -> bool {
        let floor = match self.floor {
            Some(floor) if loudness > floor => floor + 0.002,
            _ => loudness,
        };
        self.floor = Some(floor);
        loudness > floor + SPEECH
    }
}

/// Follows the steady noise in each band: the quietest that the band was in
/// the last seconds.
struct Noise {
    smooth: Spectrum,
    floor: Spectrum,
    started: bool,
}

impl Noise {
    fn new() -> Noise {
        Noise { smooth: [0.0; BANDS], floor: [0.0; BANDS], started: false }
    }

    fn push(&mut self, spectrum: &Spectrum) {
        if !self.started {
            (self.smooth, self.floor, self.started) = (*spectrum, *spectrum, true);
        }
        for band in 0..BANDS {
            self.smooth[band] += 0.2 * (spectrum[band] - self.smooth[band]);
            self.floor[band] = if self.smooth[band] < self.floor[band] { self.smooth[band] } else { self.floor[band] * 1.003 };
        }
    }

    /// The noise in each band. The quietest moment of a noise is below its
    /// average, so the floor is raised.
    fn level(&self) -> Spectrum {
        self.floor.map(|floor| floor * 1.5)
    }
}

/// The cepstra of a stretch of sound, with the mean of `mean` taken off, and
/// how fast they change.
fn features(cepstra: &[Cepstrum], mean: &[Cepstrum]) -> Vec<Feature> {
    let mut average = [0.0; STATIC];
    for cepstrum in mean {
        for index in 0..STATIC {
            average[index] += cepstrum[index] / mean.len() as f32;
        }
    }
    (0..cepstra.len())
        .map(|at| {
            let (before, after) = (&cepstra[at.saturating_sub(2)], &cepstra[(at + 2).min(cepstra.len() - 1)]);
            let mut feature = [0.0; DIMS];
            for index in 0..STATIC {
                feature[index] = cepstra[at][index] - average[index];
                feature[STATIC + index] = after[index] - before[index];
            }
            feature
        })
        .collect()
}

/// How far `sound` is from `template`, for each frame on the best path. The
/// path ends at the end of both. With `anywhere` it may start at any frame of
/// the sound, otherwise it starts at the first. A path may go at half to
/// double the speed of the template.
fn distance(template: &[Feature], sound: &[Feature], anywhere: bool) -> f32 {
    let (rows, columns) = (template.len(), sound.len());
    if rows == 0 || columns == 0 {
        return f32::INFINITY;
    }
    // The cost of the best path to each cell and the number of its steps.
    let mut cells = vec![(f32::INFINITY, 0u32); rows * columns];
    let apart = |row: usize, column: usize| -> f32 {
        template[row].iter().zip(&sound[column]).map(|(a, b)| (a - b) * (a - b)).sum::<f32>().sqrt()
    };
    for column in 0..if anywhere { columns } else { 1 } {
        cells[column] = (apart(0, column), 1);
    }
    for row in 1..rows {
        for column in 1..columns {
            let mut best = cells[(row - 1) * columns + column - 1];
            if row >= 2 && cells[(row - 2) * columns + column - 1].0 < best.0 {
                best = cells[(row - 2) * columns + column - 1];
            }
            if column >= 2 && cells[(row - 1) * columns + column - 2].0 < best.0 {
                best = cells[(row - 1) * columns + column - 2];
            }
            if best.0.is_finite() {
                cells[row * columns + column] = (best.0 + apart(row, column), best.1 + 1);
            }
        }
    }
    let (cost, steps) = cells[rows * columns - 1];
    cost / steps as f32
}

/// Why a take does not count, with what was measured in seconds.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    /// The take itself is too short to hold a phrase.
    Short,
    /// Nothing in it was louder than the room.
    Quiet,
    /// The phrase in it is shorter than `least` or longer than `most`.
    Length { secs: f32, least: f32, most: f32 },
    /// It did not last as long as the first take.
    Unlike { secs: f32, first: f32 },
    /// The same for the second time, so all takes start over.
    UnlikeAgain { secs: f32, first: f32 },
    /// Why takes make no phrase together, so that all of them start over: there
    /// are too few, or one is longer than another by too much.
    Few,
    Uneven { shortest: f32, longest: f32 },
    Twice,
    /// Any other reason, in English.
    Other(String),
}

/// What follows a reason after which no take is kept.
const START_OVER: &str = ", so all takes start over";

impl Refusal {
    /// What was wrong, without what follows from it.
    pub fn reason(&self) -> String {
        match self {
            Refusal::Short => "it is too short".to_string(),
            Refusal::Quiet => "nothing in it was louder than the room".to_string(),
            Refusal::Length { secs, least, most } => format!("the phrase in it lasted {secs:.1} s, and a phrase lasts {least:.1} to {most:.0} s"),
            Refusal::Unlike { secs, first } => format!("it lasted {secs:.1} s, and the first take {first:.1} s. Say it the same way each time"),
            Refusal::UnlikeAgain { secs, first } => format!("it lasted {secs:.1} s again, and the first take {first:.1} s"),
            Refusal::Few => "a phrase needs two takes or more".to_string(),
            Refusal::Uneven { shortest, longest } => format!("one take lasted {shortest:.1} s and another {longest:.1} s"),
            Refusal::Twice => "one take is more than twice as long as another".to_string(),
            Refusal::Other(why) => why.clone(),
        }
    }

    /// Why the last take did not count, for a player who records a phrase.
    pub fn english(&self) -> String {
        match self {
            Refusal::UnlikeAgain { .. } | Refusal::Few | Refusal::Uneven { .. } | Refusal::Twice => self.reason() + START_OVER,
            Refusal::Short | Refusal::Quiet | Refusal::Length { .. } | Refusal::Unlike { .. } | Refusal::Other(_) => self.reason(),
        }
    }
}

/// Where the phrase is in a take, from the loudness of its frames: the stretch
/// that is louder than the room. A click or a breath elsewhere in the take is
/// left out.
fn spoken(loudness: &[f32]) -> Result<std::ops::Range<usize>, Refusal> {
    if loudness.len() < SHORTEST {
        return Err(Refusal::Short);
    }
    // The loudness of 50 ms around each frame.
    let smooth: Vec<f32> = (0..loudness.len())
        .map(|at| {
            let around = &loudness[at.saturating_sub(2)..(at + 3).min(loudness.len())];
            around.iter().sum::<f32>() / around.len() as f32
        })
        .collect();
    let room = smooth.iter().copied().fold(f32::INFINITY, f32::min);
    let top = smooth.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    if top - room < SPEECH {
        return Err(Refusal::Quiet);
    }
    let limit = room + SPEECH.max(0.3 * (top - room));
    // Stretches above the limit. Two of them with a short pause between them
    // are one. The stretch with the most sound in it is the phrase.
    let mut best: Option<(f32, usize, usize)> = None;
    let mut current: Option<(f32, usize, usize)> = None;
    for (at, value) in smooth.iter().enumerate() {
        if *value > limit {
            current = match current {
                Some((sound, first, last)) if at - last <= GAP => Some((sound + value - limit, first, at)),
                _ => Some((value - limit, at, at)),
            };
        }
        if let Some(stretch) = current
            && best.is_none_or(|best| stretch.0 >= best.0 || stretch.1 == best.1)
        {
            best = Some(stretch);
        }
    }
    let (_, first, last) = best.expect("the loudest frame is above the limit");
    let range = first.saturating_sub(3)..(last + 4).min(loudness.len());
    if range.len() < SHORTEST || range.len() > LONGEST {
        let secs = |frames: usize| frames as f32 / FRAMES as f32;
        return Err(Refusal::Length { secs: secs(range.len()), least: secs(SHORTEST), most: secs(LONGEST) });
    }
    Ok(range)
}

/// One take of a phrase.
struct Take {
    spectra: Vec<Spectrum>,
    /// How loud the voice is: the power of all bands in an average frame,
    /// without the noise.
    voice: f32,
    /// The noise of the room that the take was made in.
    noise: Spectrum,
}

/// Finds the phrase in a take.
fn template(take: &[f32]) -> Result<Take, Refusal> {
    let (mut spectra, mut levels) = (Vec::new(), Vec::new());
    let mut noise = Noise::new();
    Front::new().push(take, |spectrum, loudness| {
        noise.push(&spectrum);
        spectra.push(spectrum);
        levels.push(loudness);
    });
    let spectra = spectra[spoken(&levels)?].to_vec();
    let noise = noise.level();
    let voice = voice(&spectra, &noise);
    Ok(Take { spectra, voice, noise })
}

/// How loud the voice is in a stretch of sound with this noise in it.
fn voice(spectra: &[Spectrum], noise: &Spectrum) -> f32 {
    let loudness = spectra.iter().map(|spectrum| spectrum.iter().sum::<f32>()).sum::<f32>() / spectra.len() as f32;
    (loudness - noise.iter().sum::<f32>()).max(loudness * 0.05)
}

/// Says whether a take can be used, and how long the phrase in it is in
/// seconds.
pub fn check(take: &[f32]) -> Result<f32, Refusal> {
    Ok(template(take)?.spectra.len() as f32 / FRAMES as f32)
}

/// A phrase that the user recorded.
pub struct Phrase {
    templates: Vec<Take>,
    /// How far the takes are from each other.
    pub spread: f32,
}

impl Phrase {
    /// Makes a phrase from takes of it, each a recording at [`RATE`] with some
    /// silence before and after.
    pub fn new(takes: &[Vec<f32>]) -> Result<Phrase, Refusal> {
        let mut templates = Vec::new();
        for (number, take) in takes.iter().enumerate() {
            templates.push(template(take).map_err(|refusal| Refusal::Other(format!("take {}: {}", number + 1, refusal.reason())))?);
        }
        if templates.len() < 2 {
            return Err(Refusal::Few);
        }
        let lengths = || templates.iter().map(|take| take.spectra.len());
        let (shortest, longest) = (lengths().min().unwrap(), lengths().max().unwrap());
        if longest as f32 > shortest as f32 * EVEN {
            return Err(Refusal::Uneven { shortest: shortest as f32 / FRAMES as f32, longest: longest as f32 / FRAMES as f32 });
        }
        let cosines = Cosines::new();
        let clean: Vec<Vec<Feature>> = templates
            .iter()
            .map(|take| {
                let cepstra: Vec<Cepstrum> = take.spectra.iter().map(|spectrum| cosines.cepstrum(spectrum, 1.0, &[take.voice * QUIET; BANDS])).collect();
                features(&cepstra, &cepstra)
            })
            .collect();
        let mut apart = Vec::new();
        for (index, template) in clean.iter().enumerate() {
            for other in clean.iter().skip(index + 1) {
                apart.push(distance(template, other, false).min(distance(other, template, false)));
            }
        }
        let spread = apart.iter().sum::<f32>() / apart.len() as f32;
        if !spread.is_finite() {
            return Err(Refusal::Twice);
        }
        Ok(Phrase { templates, spread })
    }

    /// The length of each take in seconds.
    pub fn lengths(&self) -> Vec<f32> {
        self.templates.iter().map(|take| take.spectra.len() as f32 / FRAMES as f32).collect()
    }

    /// How long the phrase lasts in seconds: the average of its takes.
    pub fn secs(&self) -> f32 {
        self.lengths().iter().sum::<f32>() / self.templates.len() as f32
    }
}

/// Listens to the microphone for a phrase.
pub struct Listener {
    phrase: Phrase,
    limit: f32,
    front: Front,
    cosines: Cosines,
    gate: Gate,
    noise: Noise,
    frames: VecDeque<(Spectrum, bool)>,
    count: usize,
    /// The frame until which a repeat of the phrase is not reported.
    repeat_until: usize,
    /// The nearest that the microphone came to the phrase since the last
    /// call of [`Listener::nearest`], as a part of the limit.
    nearest: f32,
}

impl Listener {
    /// `tolerance` is how much farther than the takes are from each other the
    /// microphone may be: [`TOLERANCE`], or more to hear the phrase sooner.
    pub fn new(phrase: Phrase, tolerance: f32) -> Listener {
        let limit = phrase.spread * tolerance;
        Listener { phrase, limit, front: Front::new(), cosines: Cosines::new(), gate: Gate { floor: None }, noise: Noise::new(), frames: VecDeque::new(), count: 0, repeat_until: 0, nearest: f32::INFINITY }
    }

    /// Takes sound at [`RATE`]. Returns how near the phrase was when it was
    /// heard in this sound, as a part of the limit.
    pub fn push(&mut self, samples: &[f32]) -> Option<f32> {
        let mut arrived = Vec::new();
        self.front.push(samples, |spectrum, loudness| arrived.push((spectrum, loudness)));
        let mut heard = None;
        for (spectrum, loudness) in arrived {
            let speech = self.gate.speech(loudness);
            self.noise.push(&spectrum);
            if self.frames.len() == KEPT {
                self.frames.pop_front();
            }
            self.frames.push_back((spectrum, speech));
            self.count += 1;
            if !self.count.is_multiple_of(STEP) {
                continue;
            }
            let score = self.compare() / self.limit;
            self.nearest = self.nearest.min(score);
            if score <= 1.0 {
                if self.count >= self.repeat_until {
                    heard = Some(score);
                }
                self.repeat_until = self.count + PAUSE;
            }
        }
        heard
    }

    /// The nearest that the microphone came to the phrase since the last
    /// call, as a part of the limit: 1 or less is heard.
    pub fn nearest(&mut self) -> f32 {
        std::mem::replace(&mut self.nearest, f32::INFINITY)
    }

    /// Seconds of sound taken so far.
    pub fn seconds(&self) -> f32 {
        self.count as f32 / FRAMES as f32
    }

    /// How far the end of the kept sound is from the nearest template.
    fn compare(&mut self) -> f32 {
        let frames = self.frames.make_contiguous();
        let noise = self.noise.level();
        let mut nearest = f32::INFINITY;
        for take in &self.phrase.templates {
            let length = take.spectra.len();
            if frames.len() < length {
                continue;
            }
            let recent = &frames[frames.len() - length..];
            // The phrase is speech from start to end, so a stretch that is
            // mostly quiet cannot be it.
            if recent.iter().filter(|(_, speech)| *speech).count() * 2 < length {
                continue;
            }
            // The take is made as loud as the voice is now. After that, the
            // side with less noise in it gets the noise that it lacks, so
            // that both sides have the same noise. In the room that the take
            // was made in, nothing is added to either.
            let spoken: Vec<Spectrum> = recent.iter().map(|(spectrum, _)| *spectrum).collect();
            let voice = voice(&spoken, &noise);
            let gain = voice / take.voice;
            let quiet = voice * QUIET;
            let lacks_then: Spectrum = std::array::from_fn(|band| (noise[band] - take.noise[band] * gain).max(0.0) + quiet);
            let lacks_now: Spectrum = std::array::from_fn(|band| (take.noise[band] * gain - noise[band]).max(0.0) + quiet);
            let template: Vec<Cepstrum> = take.spectra.iter().map(|spectrum| self.cosines.cepstrum(spectrum, gain, &lacks_then)).collect();
            let template = features(&template, &template);
            let sound: Vec<Cepstrum> = frames[frames.len().saturating_sub(length * 2)..].iter().map(|(spectrum, _)| self.cosines.cepstrum(spectrum, 1.0, &lacks_now)).collect();
            let sound = features(&sound, &sound[sound.len() - length..]);
            nearest = nearest.min(distance(&template, &sound, true));
        }
        nearest
    }
}

/// How many takes a phrase is recorded with.
pub const TAKES: usize = 3;
/// How long the user gets ready before a take, and how long a take lasts, in
/// samples.
const READY: usize = RATE * 3 / 2;
const TAKE: usize = RATE * 3;

/// What the user is asked for while a phrase is recorded.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// The take with this number comes next. `refused` says why the take
    /// before it did not count, if it did not.
    Ready { take: usize, refused: Option<Refusal> },
    /// The phrase is said now, for the take with this number.
    Speak { take: usize },
    /// Every take is kept.
    Done,
}

/// Records a phrase. It takes the sound of the microphone, and its step says
/// what the user is asked for at that moment.
#[derive(Default)]
pub struct Recording {
    takes: Vec<Vec<f32>>,
    /// How long the phrase lasted in the first take that was kept, in seconds.
    first: Option<f32>,
    /// How many takes in a row did not last as long as the first.
    unlike: u32,
    speaking: bool,
    /// The take that is spoken.
    sound: Vec<f32>,
    /// Samples of the step so far.
    count: usize,
    refused: Option<Refusal>,
}

impl Recording {
    pub fn new() -> Recording {
        Recording::default()
    }

    pub fn step(&self) -> Step {
        let take = self.takes.len() + 1;
        match self.speaking {
            _ if self.takes.len() == TAKES => Step::Done,
            true => Step::Speak { take },
            false => Step::Ready { take, refused: self.refused.clone() },
        }
    }

    /// Takes sound at [`RATE`]. True when that changed the step.
    pub fn push(&mut self, mut samples: &[f32]) -> bool {
        let mut changed = false;
        while !samples.is_empty() && self.takes.len() < TAKES {
            let length = if self.speaking { TAKE } else { READY };
            let (now, later) = samples.split_at(samples.len().min(length - self.count));
            samples = later;
            self.count += now.len();
            if self.speaking {
                self.sound.extend_from_slice(now);
            }
            if self.count == length {
                if self.speaking {
                    self.judge();
                }
                (self.speaking, self.count, changed) = (!self.speaking, 0, true);
            }
        }
        changed
    }

    /// Keeps the take that was spoken, or says why it does not count.
    fn judge(&mut self) {
        let take = std::mem::take(&mut self.sound);
        self.refused = match check(&take) {
            Err(refusal) => Some(refusal),
            Ok(length) => {
                let first = self.first.unwrap_or(length);
                if length > first * EVEN || first > length * EVEN {
                    self.unlike += 1;
                    // The first take can be the odd one.
                    if self.unlike == 2 {
                        self.start_over();
                        Some(Refusal::UnlikeAgain { secs: length, first })
                    } else {
                        Some(Refusal::Unlike { secs: length, first })
                    }
                } else {
                    (self.first, self.unlike) = (Some(first), 0);
                    self.takes.push(take);
                    match Phrase::new(&self.takes) {
                        Err(refusal) if self.takes.len() == TAKES => {
                            self.start_over();
                            Some(match refusal {
                                Refusal::Other(why) => Refusal::Other(why + START_OVER),
                                refusal => refusal,
                            })
                        }
                        _ => None,
                    }
                }
            }
        };
    }

    fn start_over(&mut self) {
        (self.first, self.unlike) = (None, 0);
        self.takes.clear();
    }

    /// The takes, once every one is kept.
    pub fn takes(&self) -> Option<&[Vec<f32>]> {
        (self.takes.len() == TAKES).then_some(&self.takes)
    }
}

/// The file that holds the takes of the phrase, beside the config file.
pub fn path() -> PathBuf {
    beside(&Config::path())
}

/// The same for the config file at `config`.
pub fn beside(config: &Path) -> PathBuf {
    config.with_file_name("voice-phrase")
}

/// The first bytes of that file.
const MAGIC: &[u8] = b"renver voice phrase 1\n";

/// Writes the takes of a phrase to `path`. They are written beside the file
/// and renamed, so a reader never sees half of them.
pub fn write(path: &Path, takes: &[Vec<f32>]) -> std::io::Result<()> {
    let mut bytes = MAGIC.to_vec();
    bytes.extend((takes.len() as u32).to_le_bytes());
    for take in takes {
        bytes.extend((take.len() as u32).to_le_bytes());
        bytes.extend(take.iter().flat_map(|sample| sample.to_le_bytes()));
    }
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut partial = path.as_os_str().to_owned();
    partial.push(".partial");
    std::fs::write(&partial, bytes)?;
    std::fs::rename(&partial, path)
}

/// Reads the takes of the phrase from `path`. `None` when there is no file.
pub fn read(path: &Path) -> Result<Option<Vec<Vec<f32>>>, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    takes_of(&bytes).map(Some).ok_or_else(|| format!("{} is not a recorded phrase. Record the phrase again", path.display()))
}

/// The phrase that the file at `path` holds. `None` when there is no file.
pub fn load(path: &Path) -> Result<Option<Phrase>, String> {
    let Some(takes) = read(path)? else { return Ok(None) };
    Phrase::new(&takes).map(Some).map_err(|refusal| format!("the recorded phrase cannot be used: {}. Record the phrase again", refusal.reason()))
}

/// Writes the takes of a phrase to `path` and reads the phrase from there:
/// what the file holds from now on.
pub fn keep(path: &Path, takes: &[Vec<f32>]) -> Result<Option<Phrase>, String> {
    write(path, takes).map_err(|error| format!("the phrase cannot be kept: {}: {error}", path.display()))?;
    load(path)
}

fn takes_of(bytes: &[u8]) -> Option<Vec<Vec<f32>>> {
    let mut rest = bytes.strip_prefix(MAGIC)?;
    let number = |rest: &mut &[u8]| {
        let (number, later) = rest.split_first_chunk::<4>()?;
        *rest = later;
        Some(u32::from_le_bytes(*number) as usize)
    };
    let mut takes = Vec::new();
    for _ in 0..number(&mut rest)? {
        let length = number(&mut rest)?;
        // No take is longer than the file.
        let (samples, later) = rest.split_at_checked(length.checked_mul(4)?)?;
        rest = later;
        takes.push(samples.chunks_exact(4).map(|sample| f32::from_le_bytes(sample.try_into().unwrap())).collect());
    }
    rest.is_empty().then_some(takes)
}

/// Makes the mono sound at `RATE` that the phrase takes out of interleaved
/// sound at a multiple of that rate.
pub struct Downsample {
    channels: usize,
    factor: usize,
    /// A filter that keeps the low tones. Without it the tones above half of
    /// `RATE` would come out as lower ones.
    taps: Vec<f32>,
    /// Mono sound at the rate that comes in, as far as more is to be made of it.
    waiting: Vec<f32>,
}

impl Downsample {
    /// For sound with `channels` channels at `factor` times `RATE`.
    pub fn new(channels: usize, factor: usize) -> Downsample {
        // A windowed sinc that ends a little below half of `RATE`.
        let count = 16 * factor + 1;
        let (middle, cutoff) = ((count - 1) as f32 / 2.0, 0.47 / factor as f32);
        let tap = |index: usize| {
            let at = index as f32 - middle;
            let sinc = if at == 0.0 { 2.0 * cutoff } else { (2.0 * PI * cutoff * at).sin() / (PI * at) };
            sinc * (0.54 - 0.46 * (2.0 * PI * index as f32 / (count - 1) as f32).cos())
        };
        let mut taps: Vec<f32> = (0..count).map(tap).collect();
        let sum: f32 = taps.iter().sum();
        taps.iter_mut().for_each(|tap| *tap /= sum);
        Downsample { channels, factor, taps, waiting: Vec::new() }
    }

    /// Takes the next block and returns the sound that it completes.
    pub fn push(&mut self, sound: &[f32]) -> Vec<f32> {
        self.waiting.extend(sound.chunks_exact(self.channels).map(|frame| frame.iter().sum::<f32>() / self.channels as f32));
        let (mut made, mut at) = (Vec::new(), 0);
        while at + self.taps.len() <= self.waiting.len() {
            made.push(self.waiting[at..at + self.taps.len()].iter().zip(&self.taps).map(|(sample, tap)| sample * tap).sum());
            at += self.factor;
        }
        self.waiting.drain(..at);
        made
    }
}

/// The microphone of a platform. It runs until the flag is set and gives each
/// block of mono sound at `RATE` to the first function. The second hears why
/// no sound comes, when the platform says so and waits on. It returns before
/// the flag is set, with the reason, when it cannot go on.
pub type Microphone = fn(Arc<AtomicBool>, Sound, Trouble) -> Result<(), String>;
/// Takes each block of sound from a `Microphone`.
pub type Sound = Box<dyn FnMut(&[f32])>;
/// Hears from a `Microphone` why no sound comes.
pub type Trouble = Box<dyn FnMut(String)>;

/// A thread that uses the microphone until this is dropped.
struct Worker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    /// `work` gets the flag that tells it to end.
    fn start(work: impl FnOnce(Arc<AtomicBool>) + Send + 'static) -> Worker {
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn({
            let stop = stop.clone();
            move || work(stop)
        });
        Worker { stop, thread: Some(thread) }
    }

    /// True once the thread ended by itself.
    fn ended(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// How long to wait before a microphone that gave up is tried again.
const AGAIN: Duration = Duration::from_secs(15);

/// How long `Listening::hush` lasts.
const HUSH: Duration = Duration::from_secs(10);

/// Listens for the phrase with the microphone, while it is asked to.
pub struct Listening {
    path: PathBuf,
    microphone: Microphone,
    heard: Arc<dyn Fn() + Send + Sync>,
    /// The thread that listens, with the tolerance it has.
    ear: Option<(Worker, f32)>,
    /// Why no sound comes from the microphone, while none comes.
    silent: Arc<Mutex<Option<String>>>,
    /// Why the phrase in the file cannot be used.
    unusable: Option<String>,
    /// When to try again after the microphone gave up, or after the phrase
    /// could not be used.
    again_at: Instant,
    /// The problem that the log has.
    told: Option<String>,
    /// Until when `hush` keeps it from listening.
    hushed_until: Option<Instant>,
}

impl Listening {
    /// For the phrase in the file at `path`. `heard` is called on a thread of
    /// the microphone each time the phrase is heard.
    pub fn new(path: PathBuf, microphone: Microphone, heard: impl Fn() + Send + Sync + 'static) -> Listening {
        Listening { path, microphone, heard: Arc::new(heard), ear: None, silent: Arc::default(), unusable: None, again_at: Instant::now(), told: None, hushed_until: None }
    }

    /// Listens with `tolerance`, which is as `Listener::new` takes it, and not
    /// at all without one. To be called again and again: a microphone that
    /// gave up is tried again after a while. `log` takes what is worth a line.
    pub fn follow(&mut self, tolerance: Option<f32>, mut log: impl FnMut(&str)) {
        let tolerance = tolerance.filter(|_| self.hushed_until.is_none_or(|until| Instant::now() >= until));
        if tolerance.is_none() || self.ear.as_ref().is_some_and(|(_, with)| Some(*with) != tolerance) {
            self.stop();
        }
        if let Some(tolerance) = tolerance
            && !self.ear.as_ref().is_some_and(|(ear, _)| !ear.ended())
            && Instant::now() >= self.again_at
        {
            self.again_at = Instant::now() + AGAIN;
            // One that gave up makes room. Its reason stays until sound comes.
            let again = self.ear.take().is_some();
            self.unusable = match load(&self.path) {
                Ok(Some(phrase)) => {
                    self.ear = Some((self.listen(phrase, tolerance), tolerance));
                    if !again {
                        log("listening for the phrase that saves a clip");
                    }
                    None
                }
                // Nothing to listen for, and the panel says so.
                Ok(None) => None,
                Err(error) => Some(error),
            };
        }
        let problem = self.problem();
        if problem != self.told {
            if let Some(problem) = &problem {
                log(&format!("cannot listen for the phrase: {problem}"));
            }
            self.told = problem;
        }
    }

    /// Stops listening for some seconds. The panel records the phrase then,
    /// and who says it there wants no clip. To be called again while that
    /// goes on.
    pub fn hush(&mut self) {
        self.hushed_until = Some(Instant::now() + HUSH);
        self.stop();
    }

    /// Has the next `follow` read the phrase again: it may be another one now.
    /// Ends a `hush`.
    pub fn renew(&mut self) {
        self.hushed_until = None;
        self.stop();
    }

    fn stop(&mut self) {
        self.ear = None;
        *self.silent.lock().unwrap() = None;
        self.unusable = None;
        self.again_at = Instant::now();
    }

    /// Why the phrase is not listened for although it is asked for.
    pub fn problem(&self) -> Option<String> {
        let silent = || self.silent.lock().unwrap().as_ref().map(|reason| format!("the microphone cannot be used: {reason}"));
        self.unusable.clone().or_else(silent)
    }

    fn listen(&self, phrase: Phrase, tolerance: f32) -> Worker {
        let (microphone, heard, silent) = (self.microphone, self.heard.clone(), self.silent.clone());
        Worker::start(move |stop| {
            let mut listener = Listener::new(phrase, tolerance);
            let sound = {
                let silent = silent.clone();
                move |samples: &[f32]| {
                    // Sound comes, so what kept it away is over.
                    silent.lock().unwrap().take();
                    if listener.push(samples).is_some() {
                        heard();
                    }
                }
            };
            let trouble = move |reason: String| *silent.lock().unwrap() = Some(reason);
            if let Err(error) = microphone(stop, Box::new(sound), Box::new(trouble.clone())) {
                trouble(error);
            }
        })
    }
}

/// What `Dictation` tells.
#[derive(Debug, Clone, PartialEq)]
pub enum Told {
    /// What the speaker is to do next.
    Step(Step),
    /// All takes, which ends it.
    Takes(Vec<Vec<f32>>),
    /// Why there are no takes, which ends it too.
    Failed(String),
}

/// Records the takes of the phrase with the microphone, on a thread of its
/// own, until it is dropped.
pub struct Dictation {
    _worker: Worker,
}

impl Dictation {
    /// `tell` is called on that thread.
    pub fn start(microphone: Microphone, tell: impl Fn(Told) + Send + 'static) -> Dictation {
        let worker = Worker::start(move |stop| {
            let tell = Rc::new(tell);
            let failed = {
                let tell = tell.clone();
                move |reason: String| tell(Told::Failed(format!("the microphone cannot be used: {reason}")))
            };
            let mut recording = Recording::new();
            let sound = {
                let stop = stop.clone();
                move |samples: &[f32]| {
                    if !recording.push(samples) {
                        return;
                    }
                    match recording.takes() {
                        Some(takes) => {
                            tell(Told::Takes(takes.to_vec()));
                            stop.store(true, Ordering::Relaxed);
                        }
                        None => tell(Told::Step(recording.step())),
                    }
                }
            };
            // Without sound there is no take, so the first reason ends it.
            let trouble = {
                let (failed, stop) = (failed.clone(), stop.clone());
                move |reason: String| {
                    failed(reason);
                    stop.store(true, Ordering::Relaxed);
                }
            };
            if let Err(error) = microphone(stop, Box::new(sound), Box::new(trouble)) {
                failed(error);
            }
        });
        Dictation { _worker: worker }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sound that changes like speech does: a tone that glides between the
    /// pitches of `notes`, each for `step` seconds.
    fn tune(notes: &[f32], step: f32) -> Vec<f32> {
        let mut samples = vec![0.0; RATE / 4];
        let mut phase = 0.0f32;
        let each = (step * RATE as f32) as usize;
        for pair in notes.windows(2) {
            for index in 0..each {
                let pitch = pair[0] + (pair[1] - pair[0]) * index as f32 / each as f32;
                phase += 2.0 * PI * pitch / RATE as f32;
                samples.push(0.3 * phase.sin() + 0.1 * (2.0 * phase).sin());
            }
        }
        samples.extend(vec![0.0; RATE / 4]);
        samples
    }

    const PHRASE: [f32; 6] = [300.0, 900.0, 500.0, 1500.0, 700.0, 400.0];
    const OTHER: [f32; 6] = [1200.0, 400.0, 1000.0, 300.0, 800.0, 1600.0];

    #[test]
    fn the_transform_finds_a_tone() {
        let (mut real, mut imaginary) = ([0.0; FFT], [0.0; FFT]);
        for (index, value) in real.iter_mut().enumerate() {
            *value = (2.0 * PI * 32.0 * index as f32 / FFT as f32).cos();
        }
        transform(&mut real, &mut imaginary);
        assert!((real[32] - FFT as f32 / 2.0).abs() < 0.01);
        assert!(real[31].abs() < 0.01 && real[100].abs() < 0.01);
    }

    #[test]
    fn the_phrase_is_heard_slower_and_faster_and_another_sound_is_not() {
        let takes = [tune(&PHRASE, 0.2), tune(&PHRASE, 0.22), tune(&PHRASE, 0.18)];
        let mut listener = Listener::new(Phrase::new(&takes).unwrap(), TOLERANCE);
        assert_eq!(listener.push(&tune(&OTHER, 0.2)), None);
        assert!(listener.push(&tune(&PHRASE, 0.25)).is_some());
        // A repeat within 5 seconds is not reported, and the 5 seconds start
        // again from each repeat.
        for _ in 0..3 {
            listener.push(&vec![0.0; 3 * RATE]);
            assert_eq!(listener.push(&tune(&PHRASE, 0.2)), None);
        }
        listener.push(&vec![0.0; 5 * RATE]);
        assert!(listener.push(&tune(&PHRASE, 0.16)).is_some());
        assert_eq!(listener.push(&tune(&OTHER, 0.2)), None);
    }

    /// Noise that is the same in every run, between -1 and 1.
    fn noise(count: usize) -> Vec<f32> {
        let mut state = 1u32;
        (0..count)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 8) as f32 / (1 << 23) as f32 - 1.0
            })
            .collect()
    }

    #[test]
    fn the_phrase_is_found_in_a_take_with_noise_and_a_click() {
        let tune = tune(&PHRASE, 0.1);
        let mut take: Vec<f32> = noise(3 * RATE).iter().map(|sample| sample * 0.02).collect();
        // A click of 30 ms after 0.3 s, and the phrase after 1.5 s.
        for sample in &mut take[RATE * 3 / 10..RATE * 33 / 100] {
            *sample *= 20.0;
        }
        for (index, sample) in tune.iter().enumerate() {
            take[RATE * 3 / 2 + index] += sample;
        }
        let length = check(&take).unwrap();
        assert!((0.45..0.65).contains(&length), "{length}");
        // The same phrase in a quiet take has about that length.
        assert!((check(&tune).unwrap() - length).abs() < 0.1);
    }

    #[test]
    fn takes_that_are_silent_or_too_few_are_refused() {
        assert!(check(&noise(3 * RATE)).is_err());
        assert!(Phrase::new(&[vec![0.0; RATE], tune(&PHRASE, 0.2)]).is_err());
        assert!(Phrase::new(&[tune(&PHRASE, 0.2)]).is_err());
    }

    /// A take of the phrase as the microphone gives it: 3 seconds with the
    /// phrase in them.
    fn take(step: f32) -> Vec<f32> {
        let mut take = tune(&PHRASE, step);
        take.resize(TAKE, 0.0);
        take
    }

    #[test]
    fn a_phrase_is_recorded_in_three_takes() {
        let mut recording = Recording::new();
        assert_eq!(recording.step(), Step::Ready { take: 1, refused: None });
        assert!(!recording.push(&vec![0.0; READY - 1]));
        assert!(recording.push(&[0.0]));
        assert_eq!(recording.step(), Step::Speak { take: 1 });
        // Sound comes in blocks that do not end where a step does.
        let mut sound = take(0.2);
        sound.extend(vec![0.0; READY]);
        sound.extend(take(0.22));
        assert!(recording.push(&sound));
        assert_eq!(recording.step(), Step::Ready { take: 3, refused: None });
        assert!(recording.takes().is_none());
        recording.push(&vec![0.0; READY]);
        recording.push(&take(0.18));
        assert_eq!(recording.step(), Step::Done);
        assert!(Phrase::new(recording.takes().unwrap()).is_ok());
        // Nothing is taken after the last take.
        assert!(!recording.push(&vec![0.0; TAKE]));
    }

    #[test]
    fn a_take_that_does_not_count_is_asked_for_again() {
        let mut recording = Recording::new();
        let mut say = |sound: Vec<f32>| {
            recording.push(&vec![0.0; READY]);
            recording.push(&sound);
            recording.step()
        };
        assert_eq!(say(vec![0.0; TAKE]), Step::Ready { take: 1, refused: Some(Refusal::Quiet) });
        assert_eq!(say(take(0.1)), Step::Ready { take: 2, refused: None });
        // Twice as slow as the first take.
        let Step::Ready { take: 2, refused: Some(why) } = say(take(0.2)) else { panic!("the take counted") };
        assert!(why.english().contains("Say it the same way"), "{why:?}");
        // Again: the first take can be the odd one, so all start over.
        let Step::Ready { take: 1, refused: Some(why) } = say(take(0.2)) else { panic!("the takes did not start over") };
        assert!(why.english().contains("start over"), "{why:?}");
        assert_eq!(say(take(0.2)), Step::Ready { take: 2, refused: None });
    }

    #[test]
    fn every_refusal_says_in_english_what_it_said() {
        for (refusal, english) in [
            (Refusal::Short, "it is too short"),
            (Refusal::Quiet, "nothing in it was louder than the room"),
            (Refusal::Length { secs: 2.31, least: 0.3, most: 2.0 }, "the phrase in it lasted 2.3 s, and a phrase lasts 0.3 to 2 s"),
            (Refusal::Unlike { secs: 0.9, first: 0.5 }, "it lasted 0.9 s, and the first take 0.5 s. Say it the same way each time"),
            (Refusal::UnlikeAgain { secs: 0.9, first: 0.5 }, "it lasted 0.9 s again, and the first take 0.5 s, so all takes start over"),
            (Refusal::Few, "a phrase needs two takes or more, so all takes start over"),
            (Refusal::Uneven { shortest: 0.5, longest: 0.9 }, "one take lasted 0.5 s and another 0.9 s, so all takes start over"),
            (Refusal::Twice, "one take is more than twice as long as another, so all takes start over"),
            (Refusal::Other("the card is gone".to_string()), "the card is gone"),
        ] {
            assert_eq!(refusal.english(), english);
        }
    }

    #[test]
    fn a_take_and_a_phrase_say_why_they_cannot_be_used() {
        let why = |takes: &[Vec<f32>]| Phrase::new(takes).err().map(|refusal| refusal.reason());
        assert_eq!(check(&vec![0.0; RATE / 10]), Err(Refusal::Short));
        let Err(Refusal::Length { secs, least, most }) = check(&take(0.02)) else { panic!("the phrase was not too short") };
        assert!(secs < least && (least, most) == (0.3, 2.0), "{secs}");
        // Without a word about the takes that start over: these are all there is.
        assert_eq!(why(&[take(0.2)]).as_deref(), Some("a phrase needs two takes or more"));
        assert_eq!(why(&[take(0.2), vec![0.0; TAKE]]).as_deref(), Some("take 2: nothing in it was louder than the room"));
        assert!(why(&[take(0.1), take(0.2)]).is_some_and(|why| why.starts_with("one take lasted ") && why.ends_with(" s")));
    }

    #[test]
    fn the_takes_come_back_from_their_file() {
        let path = std::env::temp_dir().join(format!("renver-voice-test-{}", std::process::id())).join("voice-phrase");
        let _ = std::fs::remove_file(&path);
        assert_eq!(read(&path), Ok(None));
        assert!(load(&path).is_ok_and(|phrase| phrase.is_none()));
        let takes = vec![vec![0.5, -0.25, 0.0], Vec::new(), vec![1.0]];
        write(&path, &takes).unwrap();
        assert_eq!(read(&path), Ok(Some(takes.clone())));
        assert!(load(&path).is_err_and(|error| error.contains("Record the phrase again")), "these takes are no phrase");
        write(&path, &[take(0.2), take(0.22), take(0.18)]).unwrap();
        assert!(load(&path).unwrap().is_some_and(|phrase| (phrase.secs() - 1.0).abs() < 0.2));
        write(&path, &takes).unwrap();
        // A file that was cut short, and one that is something else.
        let bytes = std::fs::read(&path).unwrap();
        for wrong in [&bytes[..bytes.len() - 1], &b"fps = 60\n"[..], &[bytes.as_slice(), &[0]].concat()] {
            std::fs::write(&path, wrong).unwrap();
            assert!(read(&path).unwrap_err().contains("Record the phrase again"));
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A tone of `pitch` Hz in stereo at three times `RATE`.
    fn stereo(pitch: f32, count: usize) -> Vec<f32> {
        (0..count).flat_map(|index| [0.5 * (2.0 * PI * pitch * index as f32 / (3 * RATE) as f32).sin(); 2]).collect()
    }

    fn loudness(sound: &[f32]) -> f32 {
        (sound.iter().map(|sample| sample * sample).sum::<f32>() / sound.len() as f32).sqrt()
    }

    #[test]
    fn sound_at_three_times_the_rate_becomes_the_sound_of_the_phrase() {
        let low = Downsample::new(2, 3).push(&stereo(1000.0, 3 * RATE));
        // One second, less what the filter needs before its first sample.
        assert!((RATE - 20..=RATE).contains(&low.len()), "{}", low.len());
        assert!((loudness(&low) - 0.5 / 2f32.sqrt()).abs() < 0.01, "{}", loudness(&low));
        // 16 samples for each wave of 1000 Hz.
        assert!(low[100..].iter().zip(&low[116..]).all(|(one, next)| (one - next).abs() < 0.01));
        // A tone that 16 kHz cannot hold is gone, and not a lower one.
        assert!(loudness(&Downsample::new(2, 3).push(&stereo(12_000.0, 3 * RATE))) < 0.005);
        // The blocks may end anywhere.
        let (sound, mut pieces) = (stereo(1000.0, 3 * RATE), Downsample::new(2, 3));
        let made: Vec<f32> = sound.chunks(2 * 7).flat_map(|block| pieces.push(block)).collect();
        assert_eq!(made, low);
    }

    /// Waits until `done`, and gives up after ten seconds.
    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(10), "{what} did not come");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn rest(stop: &AtomicBool) {
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// A file for one test, in a folder of its own.
    fn file(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("renver-voice-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        folder.join("voice-phrase")
    }

    #[test]
    fn listening_follows_what_is_asked_and_hears_the_phrase() {
        fn microphone(stop: Arc<AtomicBool>, mut sound: Sound, _: Trouble) -> Result<(), String> {
            sound(&tune(&OTHER, 0.2));
            sound(&tune(&PHRASE, 0.25));
            rest(&stop);
            Ok(())
        }
        let path = file("heard");
        let (count, lines) = (Arc::new(Mutex::new(0)), std::cell::RefCell::new(Vec::new()));
        let mut listening = Listening::new(path.clone(), microphone, {
            let count = count.clone();
            move || *count.lock().unwrap() += 1
        });
        let log = |line: &str| lines.borrow_mut().push(line.to_string());
        // Without a phrase there is nothing to listen for, and nothing wrong.
        listening.follow(Some(TOLERANCE), log);
        assert!(listening.ear.is_none() && listening.problem().is_none() && lines.borrow().is_empty());
        write(&path, &[take(0.2), take(0.22), take(0.18)]).unwrap();
        listening.follow(Some(TOLERANCE), log);
        assert!(listening.ear.is_none(), "the file is not read with every look");
        listening.renew();
        listening.follow(Some(TOLERANCE), log);
        until("the phrase", || *count.lock().unwrap() == 1);
        listening.follow(Some(TOLERANCE), log);
        assert_eq!(*count.lock().unwrap(), 1, "the same thread listens on");
        // Another strictness is another listener.
        listening.follow(Some(1.8), log);
        until("the phrase again", || *count.lock().unwrap() == 2);
        listening.follow(None, log);
        assert!(listening.ear.is_none());
        assert_eq!(*lines.borrow(), ["listening for the phrase that saves a clip"; 2]);
        // While the panel records the phrase, saying it saves no clip.
        listening.follow(Some(TOLERANCE), log);
        until("the phrase once more", || *count.lock().unwrap() == 3);
        listening.hush();
        listening.follow(Some(TOLERANCE), log);
        assert!(listening.ear.is_none());
        // That ends by itself, or with a new phrase.
        listening.hushed_until = Some(Instant::now());
        listening.follow(Some(TOLERANCE), log);
        assert!(listening.ear.is_some());
        listening.hush();
        listening.renew();
        listening.follow(Some(TOLERANCE), log);
        assert!(listening.ear.is_some());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_microphone_that_gives_up_is_tried_again_after_a_while() {
        static TRIED: Mutex<u32> = Mutex::new(0);
        fn microphone(stop: Arc<AtomicBool>, mut sound: Sound, _: Trouble) -> Result<(), String> {
            let mut tried = TRIED.lock().unwrap();
            *tried += 1;
            if *tried < 3 {
                return Err("none is connected".to_string());
            }
            drop(tried);
            sound(&[0.0; 160]);
            rest(&stop);
            Ok(())
        }
        let path = file("gone");
        write(&path, &[take(0.2), take(0.22), take(0.18)]).unwrap();
        let lines = std::cell::RefCell::new(Vec::new());
        let log = |line: &str| lines.borrow_mut().push(line.to_string());
        let mut listening = Listening::new(path.clone(), microphone, || {});
        let problem = Some("the microphone cannot be used: none is connected".to_string());
        listening.follow(Some(TOLERANCE), log);
        until("the reason", || listening.problem() == problem);
        listening.follow(Some(TOLERANCE), log);
        assert_eq!(*TRIED.lock().unwrap(), 1, "not with every look");
        // The reason stays while the next try runs, and the log has it once.
        listening.again_at = Instant::now();
        listening.follow(Some(TOLERANCE), log);
        until("the second try", || *TRIED.lock().unwrap() == 2);
        assert_eq!(listening.problem(), problem);
        until("its end", || listening.ear.as_ref().is_some_and(|(ear, _)| ear.ended()));
        listening.again_at = Instant::now();
        listening.follow(Some(TOLERANCE), log);
        until("sound", || listening.problem().is_none());
        listening.follow(Some(TOLERANCE), log);
        assert_eq!(*lines.borrow(), ["listening for the phrase that saves a clip", "cannot listen for the phrase: the microphone cannot be used: none is connected"]);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_phrase_file_that_cannot_be_used_is_a_problem_until_it_is_recorded_again() {
        fn microphone(stop: Arc<AtomicBool>, _: Sound, _: Trouble) -> Result<(), String> {
            rest(&stop);
            Ok(())
        }
        let path = file("damaged");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "fps = 60\n").unwrap();
        let lines = std::cell::RefCell::new(Vec::new());
        let log = |line: &str| lines.borrow_mut().push(line.to_string());
        let mut listening = Listening::new(path.clone(), microphone, || {});
        listening.follow(Some(TOLERANCE), log);
        listening.follow(Some(TOLERANCE), log);
        assert!(listening.problem().is_some_and(|problem| problem.contains("Record the phrase again")));
        assert_eq!(lines.borrow().len(), 1, "{lines:?}");
        assert!(keep(&path, &[take(0.2), take(0.22), take(0.18)]).is_ok_and(|phrase| phrase.is_some()));
        listening.renew();
        listening.follow(Some(TOLERANCE), log);
        assert!(listening.ear.is_some() && listening.problem().is_none());
        // Off, nothing is wrong either.
        std::fs::write(&path, "fps = 60\n").unwrap();
        listening.follow(None, log);
        assert!(listening.problem().is_none());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_takes_are_recorded_on_a_thread_that_tells_each_step() {
        fn microphone(stop: Arc<AtomicBool>, mut sound: Sound, _: Trouble) -> Result<(), String> {
            for step in [0.2, 0.22, 0.18] {
                sound(&vec![0.0; READY]);
                sound(&take(step));
            }
            // It was told to end with the last take.
            assert!(stop.load(Ordering::Relaxed));
            Ok(())
        }
        let (tell, told) = std::sync::mpsc::channel();
        let dictation = Dictation::start(microphone, move |told| drop(tell.send(told)));
        let told: Vec<Told> = told.iter().collect();
        let ready = |take| Told::Step(Step::Ready { take, refused: None });
        let speak = |take| Told::Step(Step::Speak { take });
        assert_eq!(told[..5], [speak(1), ready(2), speak(2), ready(3), speak(3)]);
        let Some(Told::Takes(takes)) = told.get(5) else { panic!("{:?}", told.get(5)) };
        assert!(told.len() == 6 && Phrase::new(takes).is_ok());
        drop(dictation);
    }

    #[test]
    fn a_microphone_without_sound_ends_the_recording_of_the_takes() {
        fn waits(stop: Arc<AtomicBool>, _: Sound, mut trouble: Trouble) -> Result<(), String> {
            trouble("none is connected".to_string());
            rest(&stop);
            Ok(())
        }
        fn gives_up(_: Arc<AtomicBool>, _: Sound, _: Trouble) -> Result<(), String> {
            Err("cannot connect to PipeWire".to_string())
        }
        for (microphone, reason) in [(waits as Microphone, "none is connected"), (gives_up, "cannot connect to PipeWire")] {
            let (tell, told) = std::sync::mpsc::channel();
            let _dictation = Dictation::start(microphone, move |told| drop(tell.send(told)));
            assert_eq!(told.iter().collect::<Vec<_>>(), [Told::Failed(format!("the microphone cannot be used: {reason}"))]);
        }
    }
}
