//! The microphone for the phrase that saves a clip.
//!
//! The phrase itself is in `nvr_core::voice`, with the threads that use this:
//! one of the daemon, which listens for the phrase while it records, and one
//! of the settings panel, which records the phrase.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use pipewire as pw;
use pw::spa;
use pw::stream::{StreamFlags, StreamState};

use nvr_core::voice::{RATE, Sound, Trouble};

/// How often `capture` looks at its stop flag.
const TICK: Duration = Duration::from_millis(50);

/// Serialized format request: 32 bit float, mono, at the rate of the phrase.
/// PipeWire converts what the microphone gives.
fn format_pod() -> Vec<u8> {
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::F32LE);
    info.set_rate(RATE as u32);
    info.set_channels(1);
    let mut position = [0; spa::param::audio::MAX_CHANNELS];
    position[0] = spa::sys::SPA_AUDIO_CHANNEL_MONO;
    info.set_position(position);
    let object = spa::pod::Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    };
    spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &spa::pod::Value::Object(object))
        .expect("a fixed audio format always serializes")
        .0
        .into_inner()
}

/// What PipeWire's session manager answers while no microphone is connected.
/// The stream then waits for one.
const NO_MICROPHONE: &str = "no target node available";

/// The default microphone, as `nvr_core::voice::Microphone` describes it.
/// Without a microphone it waits for one, and `trouble` hears of that. It
/// returns early when PipeWire cannot be used or its server goes away.
pub fn capture(stop: Arc<AtomicBool>, mut sound: Sound, mut trouble: Trouble) -> Result<(), String> {
    let pipewire = |error: pw::Error| format!("PipeWire: {error}");
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(pipewire)?;
    let context = pw::context::ContextRc::new(&mainloop, None).map_err(pipewire)?;
    let core = context.connect_rc(None).map_err(|error| format!("cannot connect to PipeWire: {error}"))?;
    let lost: Rc<RefCell<Option<String>>> = Rc::default();
    let _core_listener = core
        .add_listener_local()
        .error({
            let (lost, mainloop) = (lost.clone(), mainloop.downgrade());
            move |id, _, _, message| {
                if id == pw::core::PW_ID_CORE {
                    *lost.borrow_mut() = Some(format!("lost the connection to PipeWire: {message}"));
                    if let Some(mainloop) = mainloop.upgrade() {
                        mainloop.quit();
                    }
                }
            }
        })
        .register();

    let properties = pw::properties::properties! {
        *pw::keys::MEDIA_TYPE => "Audio",
        *pw::keys::MEDIA_CATEGORY => "Capture",
        *pw::keys::MEDIA_ROLE => "Production",
        *pw::keys::APP_NAME => "nvr",
        *pw::keys::NODE_NAME => "nvr-phrase",
        *pw::keys::NODE_DESCRIPTION => "nvr: the phrase that saves a clip",
    };
    let stream = pw::stream::StreamBox::new(&core, "nvr", properties).map_err(pipewire)?;
    let _listener = stream
        .add_local_listener_with_user_data(())
        .state_changed(move |_, _, _, state| match state {
            StreamState::Error(message) if message == NO_MICROPHONE => trouble("none is connected".to_string()),
            StreamState::Error(message) => trouble(format!("PipeWire: {message}")),
            _ => {}
        })
        .process({
            // Kept between calls: this runs for every block of sound.
            let mut samples: Vec<f32> = Vec::new();
            move |stream, _| {
                while let Some(mut buffer) = stream.dequeue_buffer() {
                    let Some(data) = buffer.datas_mut().first_mut() else {
                        continue;
                    };
                    let (offset, size) = (data.chunk().offset() as usize, data.chunk().size() as usize);
                    // The server chooses offset and size, so check them.
                    let Some(bytes) = data.data().and_then(|bytes| bytes.get(offset..offset.checked_add(size)?)) else {
                        continue;
                    };
                    samples.clear();
                    samples.extend(bytes.chunks_exact(4).map(|sample| f32::from_le_bytes(sample.try_into().unwrap())));
                    sound(&samples);
                }
            }
        })
        .register()
        .map_err(pipewire)?;
    let format = format_pod();
    let mut params = [spa::pod::Pod::from_bytes(&format).expect("a serialized pod is a pod")];
    // The session manager links the stream to the default microphone.
    stream.connect(spa::utils::Direction::Input, None, StreamFlags::MAP_BUFFERS | StreamFlags::AUTOCONNECT, &mut params).map_err(pipewire)?;

    let timer = mainloop.loop_().add_timer({
        let mainloop = mainloop.downgrade();
        move |_| {
            if stop.load(Ordering::Relaxed)
                && let Some(mainloop) = mainloop.upgrade()
            {
                mainloop.quit();
            }
        }
    });
    timer.update_timer(Some(TICK), Some(TICK)).into_result().map_err(|error| format!("PipeWire: {error}"))?;
    mainloop.run();
    lost.take().map_or(Ok(()), Err)
}
