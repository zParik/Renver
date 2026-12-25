//! The microphone for the phrase that saves a clip, on a computer that has one:
//! `voice.exe --ignored`.

#![cfg(windows)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use nvr_core::voice::RATE;
use nvr_windows::voice::capture;

#[test]
#[ignore = "needs a microphone"]
fn the_microphone_gives_sound_at_the_rate_of_the_phrase() {
    let (stop, count) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
    let listens = std::thread::spawn({
        let (stop, count) = (stop.clone(), count.clone());
        move || {
            let counts = move |sound: &[f32]| {
                count.fetch_add(sound.len(), Ordering::Relaxed);
            };
            capture(stop, Box::new(counts), Box::new(|_| {}))
        }
    });
    std::thread::sleep(Duration::from_secs(3));
    stop.store(true, Ordering::Relaxed);
    listens.join().unwrap().unwrap();
    // Less than the three seconds by what it took to open the microphone.
    let seconds = count.load(Ordering::Relaxed) as f32 / RATE as f32;
    assert!((2.0..=3.2).contains(&seconds), "{seconds} s of sound in 3 s");
}
