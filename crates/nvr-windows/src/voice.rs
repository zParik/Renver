//! The microphone for the phrase that saves a clip.
//!
//! The phrase itself is in `nvr_core::voice`, with the threads that use this:
//! one of the session, which listens for the phrase while it records, and one
//! of the settings panel, which records the phrase.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use nvr_core::voice::{Downsample, RATE, Sound, Trouble};

use crate::mux::AUDIO_SAMPLE_RATE;
use crate::video::Apartment;
use crate::wasapi::{self, CHANNELS, Clock, Source};

/// How many samples of a clip's sound make one of the phrase's.
const FACTOR: usize = AUDIO_SAMPLE_RATE as usize / RATE;
const _: () = assert!(FACTOR * RATE == AUDIO_SAMPLE_RATE as usize);

/// The default microphone, as `nvr_core::voice::Microphone` describes it.
/// Windows says at once when there is none, so this never waits for one.
pub fn capture(stop: Arc<AtomicBool>, mut sound: Sound, _trouble: Trouble) -> Result<(), String> {
    let device = {
        let _apartment = Apartment::enter()?;
        wasapi::microphone()?.ok_or("none is connected")?
    };
    // The sound comes as the microphone track of a clip gets it.
    let mut mono = Downsample::new(CHANNELS, FACTOR);
    wasapi::record(&Source::Microphone { device }, Clock::new(Instant::now()), &stop, &mut |_, block| sound(&mono.push(&block)))
}
