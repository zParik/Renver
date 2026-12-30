//! Tries the spoken phrase of `nvr_core::voice` with the microphone or with
//! files, to measure how well it is heard. For Linux: the microphone comes
//! from `pw-record` and files are read by `ffmpeg`. The phrase of this tool is
//! not the one of Renver.
//!
//!   voice enroll              say the phrase 3 times into the microphone
//!   voice enroll FILE...      each file is one take
//!   voice listen [--save]     print when the phrase is heard; --save runs `nvr save`
//!   voice scan FILE...        count how often the phrase is heard in files
//!
//! Options: --tolerance N (default 1.5, more hears the phrase sooner),
//! --track N (which audio track of a file, default 0), --show (print how near
//! the phrase was in every second).

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use nvr_core::voice::{self, EVEN, Listener, Phrase, RATE, TOLERANCE};

fn folder() -> PathBuf {
    let home = std::env::var("HOME").expect("HOME is not set");
    PathBuf::from(home).join(".cache/renver-voice")
}

/// Reads samples from a program that writes 32-bit floats.
struct Samples {
    child: Child,
}

impl Samples {
    fn microphone() -> Samples {
        let rate = RATE.to_string();
        Samples::of(Command::new("pw-record").args(["--rate", &rate, "--channels", "1", "--format", "f32", "--raw", "-"]))
    }

    fn file(path: &str, track: usize) -> Samples {
        let (rate, map) = (RATE.to_string(), format!("0:a:{track}"));
        Samples::of(Command::new("ffmpeg").args(["-v", "error", "-i", path, "-map", &map, "-ac", "1", "-ar", &rate, "-f", "f32le", "-"]))
    }

    fn of(command: &mut Command) -> Samples {
        let child = command.stdout(Stdio::piped()).stdin(Stdio::null()).spawn().unwrap_or_else(|error| {
            eprintln!("{:?} did not start: {error}", command.get_program());
            std::process::exit(1);
        });
        Samples { child }
    }

    /// The next `count` samples, fewer at the end of the sound.
    fn next(&mut self, count: usize) -> Vec<f32> {
        let mut bytes = vec![0u8; count * 4];
        let mut filled = 0;
        let output = self.child.stdout.as_mut().unwrap();
        while filled < bytes.len() {
            match output.read(&mut bytes[filled..]) {
                Ok(0) | Err(_) => break,
                Ok(read) => filled += read,
            }
        }
        bytes[..filled - filled % 4].chunks_exact(4).map(|sample| f32::from_le_bytes(sample.try_into().unwrap())).collect()
    }
}

impl Drop for Samples {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn enroll(files: &[String], track: usize) -> Result<(), String> {
    let mut takes = Vec::new();
    if files.is_empty() {
        let mut microphone = Samples::microphone();
        // The length of the phrase in each take that was kept, and how many
        // takes in a row did not fit the first.
        let (mut lengths, mut unlike): (Vec<f32>, u32) = (Vec::new(), 0);
        while takes.len() < 3 {
            println!("Take {} of 3. Get ready.", takes.len() + 1);
            microphone.next(RATE * 3 / 2);
            println!("  Say the phrase now.");
            let take = microphone.next(RATE * 3);
            let length = match voice::check(&take) {
                Ok(length) => length,
                Err(refusal) => {
                    println!("  This take cannot be used: {}. Once more.", refusal.reason());
                    continue;
                }
            };
            let first = *lengths.first().unwrap_or(&length);
            if length > first * EVEN || first > length * EVEN {
                unlike += 1;
                if unlike == 2 {
                    println!("  The phrase lasted {length:.2} s again, and {first:.2} s in the first take. Starting over.");
                    (takes, lengths, unlike) = (Vec::new(), Vec::new(), 0);
                } else {
                    println!("  The phrase lasted {length:.2} s, and {first:.2} s in the first take. Say it the same way. Once more.");
                }
                continue;
            }
            println!("  Got it, {length:.2} s.");
            (unlike, _) = (0, lengths.push(length));
            takes.push(take);
        }
    } else {
        for file in files {
            takes.push(Samples::file(file, track).next(RATE * 30));
        }
    }
    let phrase = Phrase::new(&takes).map_err(|refusal| format!("The phrase was not kept: {}. It was not said the same way each time, or a part of it is too quiet for the room. Run enroll again.", refusal.reason()))?;
    let folder = folder();
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    for (number, take) in takes.iter().enumerate() {
        let bytes: Vec<u8> = take.iter().flat_map(|sample| sample.to_le_bytes()).collect();
        std::fs::write(folder.join(format!("take-{number}.f32")), bytes).map_err(|error| error.to_string())?;
    }
    let lengths: Vec<String> = phrase.lengths().iter().map(|length| format!("{length:.2} s")).collect();
    println!("The phrase is kept in {}. Takes: {}. They are {:.2} apart.", folder.display(), lengths.join(", "), phrase.spread);
    Ok(())
}

fn phrase() -> Result<Phrase, String> {
    let mut takes = Vec::new();
    while let Ok(bytes) = std::fs::read(folder().join(format!("take-{}.f32", takes.len()))) {
        takes.push(bytes.chunks_exact(4).map(|sample| f32::from_le_bytes(sample.try_into().unwrap())).collect());
    }
    if takes.is_empty() {
        return Err("there is no phrase yet, run: voice enroll".to_string());
    }
    Phrase::new(&takes).map_err(|refusal| refusal.reason())
}

fn clock(seconds: f32) -> String {
    format!("{}:{:04.1}", seconds as u32 / 60, seconds % 60.0)
}

fn listen(save: bool, show: bool, tolerance: f32) -> Result<(), String> {
    let phrase = phrase()?;
    let lengths: Vec<String> = phrase.lengths().iter().map(|length| format!("{length:.2} s")).collect();
    println!("Listening for the phrase of {} ({}). Ctrl+C stops.", folder().display(), lengths.join(", "));
    let mut listener = Listener::new(phrase, tolerance);
    let mut microphone = Samples::microphone();
    loop {
        let samples = microphone.next(RATE / 10);
        if samples.is_empty() {
            return Err("pw-record ended".to_string());
        }
        if let Some(score) = listener.push(&samples) {
            println!("{}  heard the phrase ({score:.2} of the limit)", clock(listener.seconds()));
            if save {
                match Command::new("nvr").arg("save").status() {
                    Ok(status) if status.success() => {}
                    Ok(status) => println!("  nvr save: {status}"),
                    Err(error) => println!("  nvr save did not start: {error}"),
                }
            }
        }
        if show && ((listener.seconds() * 10.0) as u32).is_multiple_of(10) {
            let nearest = listener.nearest();
            if nearest.is_finite() {
                println!("{}  nearest {nearest:.2}", clock(listener.seconds()));
            }
            let _ = std::io::stdout().flush();
        }
    }
}

fn scan(files: &[String], track: usize, show: bool, tolerance: f32) -> Result<(), String> {
    let phrase = phrase()?;
    let mut listener = Listener::new(phrase, tolerance);
    // `under` counts the seconds in which the sound was near enough to the
    // phrase. The count of times leaves out repeats within 5 seconds, so it
    // stays small when the phrase is heard all the time.
    let (mut total, mut heard, mut under) = (0.0, 0, 0);
    for file in files {
        let mut sound = Samples::file(file, track);
        let start = listener.seconds();
        // The nearest that each second of the file came to the phrase.
        let mut seconds = Vec::new();
        loop {
            let samples = sound.next(RATE);
            if samples.is_empty() {
                break;
            }
            if let Some(score) = listener.push(&samples) {
                heard += 1;
                println!("{file}  {}  heard the phrase ({score:.2} of the limit)", clock(listener.seconds() - start));
            }
            seconds.push((listener.nearest(), listener.seconds() - start));
        }
        under += seconds.iter().filter(|(score, _)| *score <= 1.0).count();
        if show {
            seconds.sort_by(|a, b| a.0.total_cmp(&b.0));
            let nearest: Vec<String> = seconds.iter().take(5).map(|(score, at)| format!("{score:.2} at {}", clock(*at))).collect();
            println!("{file}  nearest: {}", nearest.join(", "));
        }
        total += listener.seconds() - start;
        // The next file is another recording, so a phrase in it is not a
        // repeat.
        listener.push(&vec![0.0; RATE * 6]);
    }
    println!("{heard} times in {:.1} minutes of sound, near enough in {under} seconds", total / 60.0);
    Ok(())
}

fn main() {
    let mut arguments: Vec<String> = std::env::args().skip(1).collect();
    let mut flag = |name: &str| arguments.iter().position(|argument| argument == name).map(|at| arguments.remove(at)).is_some();
    let (save, show) = (flag("--save"), flag("--show"));
    let mut value = |name: &str| {
        let at = arguments.iter().position(|argument| argument == name)?;
        arguments.remove(at);
        (at < arguments.len()).then(|| arguments.remove(at))
    };
    let tolerance = value("--tolerance").and_then(|text| text.parse().ok()).unwrap_or(TOLERANCE);
    let track = value("--track").and_then(|text| text.parse().ok()).unwrap_or(0);
    let result = match arguments.split_first().map(|(command, rest)| (command.as_str(), rest)) {
        Some(("enroll", files)) => enroll(files, track),
        Some(("listen", [])) => listen(save, show, tolerance),
        Some(("scan", files)) if !files.is_empty() => scan(files, track, show, tolerance),
        _ => Err("usage: voice enroll [FILE...] | voice listen [--save] | voice scan FILE...   options: --tolerance N, --track N, --show".to_string()),
    };
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
