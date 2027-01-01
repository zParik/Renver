//! For tests: how evenly the window draws, and how long its thread is held up.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How often the thread of the window is asked whether it is free.
const ASK: Duration = Duration::from_millis(4);

#[derive(Default)]
struct Pace {
    /// When each drawing of the window began, and how long it took.
    drawn: Vec<(Instant, Duration)>,
    begun: Option<Instant>,
    /// How long the thread of the window took to answer.
    held: Vec<Duration>,
    ticks: Vec<Duration>,
    pictures: u32,
}

static PACE: Mutex<Option<Pace>> = Mutex::new(None);

fn with(job: impl FnOnce(&mut Pace)) {
    if let Some(pace) = &mut *PACE.lock().unwrap() {
        job(pace);
    }
}

pub fn start() {
    *PACE.lock().unwrap() = Some(Pace::default());
    std::thread::spawn(|| {
        loop {
            let asked = Instant::now();
            if slint::invoke_from_event_loop(move || with(|pace| pace.held.push(asked.elapsed()))).is_err() {
                return;
            }
            std::thread::sleep(ASK);
        }
    });
}

pub fn begins() {
    with(|pace| pace.begun = Some(Instant::now()));
}

pub fn ends() {
    with(|pace| {
        if let Some(begun) = pace.begun.take() {
            pace.drawn.push((begun, begun.elapsed()));
        }
    });
}

/// A picture of the video was drawn.
pub fn picture() {
    with(|pace| pace.pictures += 1);
}

pub fn tick(took: Duration) {
    with(|pace| pace.ticks.push(took));
}

fn spread(mut times: Vec<Duration>) -> String {
    if times.is_empty() {
        return "none".into();
    }
    times.sort();
    let at = |part: f64| times[((times.len() - 1) as f64 * part) as usize].as_secs_f64() * 1000.0;
    format!("{:.1}/{:.1}/{:.1}/{:.1}", at(0.5), at(0.95), at(0.99), at(1.0))
}

/// What happened since the last call, in milliseconds as middle/95%/99%/longest.
pub fn report() -> String {
    let mut text = String::new();
    with(|pace| {
        let old = std::mem::take(pace);
        let gaps: Vec<Duration> = old.drawn.windows(2).map(|pair| pair[1].0 - pair[0].0).collect();
        let span = old.drawn.first().zip(old.drawn.last()).map_or(0.0, |(first, last)| (last.0 - first.0).as_secs_f64());
        let over = |limit: u64| old.held.iter().filter(|held| **held > Duration::from_millis(limit)).count();
        text = format!(
            "drawn={} in {span:.1}s pictures={} between=[{}] drawing=[{}] held=[{}] held>20ms={} >50ms={} >150ms={} tick=[{}]",
            old.drawn.len(),
            old.pictures,
            spread(gaps),
            spread(old.drawn.iter().map(|(_, took)| *took).collect()),
            spread(old.held.clone()),
            over(20),
            over(50),
            over(150),
            spread(old.ticks),
        );
    });
    text
}
