//! The audio thread: one PipeWire capture stream per audio track, each encoded
//! to AAC and pushed into the replay buffer.
//!
//! The game, background and Discord tracks get their sound through links that
//! this module creates from every application's playback ports to the capture
//! stream of the track. Applications keep playing to the speakers as before.
//! The microphone track is linked to the default input by the session manager.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

use pipewire as pw;
use pw::spa;
use pw::stream::{StreamFlags, StreamState};
use pw::types::ObjectType;

use crate::config::Track;
use crate::detect;
use crate::ffi::{self, check};
use crate::mux::{CodecParams, AUDIO_SAMPLE_RATE};
use crate::recorder::Shared;
use crate::ring::Packet;
use crate::window::Picked;

const RATE: i64 = AUDIO_SAMPLE_RATE as i64;
const CHANNELS: usize = 2;
const BIT_RATE: i64 = 160_000;
/// How far a track may drift from the clock before it is corrected, in sample
/// frames (100 ms).
const TOLERANCE: i64 = RATE / 10;
/// How often idle tracks are topped up with silence.
const TICK: Duration = Duration::from_millis(50);

/// Where a block of captured sound goes on the timeline of a track.
#[derive(Debug, PartialEq)]
enum Placement {
    /// Directly after the sound that is already there.
    Append,
    /// After this many sample frames of silence, because the track was idle.
    AfterSilence(i64),
    /// Nowhere, because the track is ahead of the clock.
    Drop,
}

/// Places a block of `frames` sample frames, captured up to clock position
/// `now`, on a track that is filled up to `position`. Once a block was dropped,
/// `catching_up` keeps dropping until the track is back on the clock.
fn place(position: i64, now: i64, frames: i64, catching_up: bool) -> Placement {
    let gap = now - frames - position;
    if gap > TOLERANCE {
        Placement::AfterSilence(gap)
    } else if gap < -TOLERANCE || (catching_up && gap < 0) {
        Placement::Drop
    } else {
        Placement::Append
    }
}

/// Sample frames of silence that a track at `position` needs at clock position
/// `now` so that it never falls far behind while nothing plays.
fn idle_fill(position: i64, now: i64) -> i64 {
    if now - position > 2 * TOLERANCE {
        now - TOLERANCE - position
    } else {
        0
    }
}

/// Clock position in sample frames since the recording started.
fn clock_position(shared: &Shared) -> i64 {
    shared.start.elapsed().as_micros() as i64 * RATE / 1_000_000
}

struct Encoder {
    context: *mut ffi::AVCodecContext,
    frame: *mut ffi::AVFrame,
    packet: *mut ffi::AVPacket,
    /// Sample frames per encoded packet.
    frame_size: usize,
}

impl Encoder {
    fn new() -> Result<Self, String> {
        // SAFETY: FFmpeg objects are created, configured and checked in the
        // order its API requires. `encoder` frees whatever exists on error.
        unsafe {
            // By name, because only FFmpeg's own AAC encoder takes float input.
            let codec = ffi::avcodec_find_encoder_by_name(c"aac".as_ptr());
            if codec.is_null() {
                return Err("this FFmpeg build has no AAC encoder".to_string());
            }
            let mut encoder = Self { context: ffi::avcodec_alloc_context3(codec), frame: ptr::null_mut(), packet: ptr::null_mut(), frame_size: 0 };
            let context = encoder.context;
            if context.is_null() {
                return Err("out of memory".to_string());
            }
            (*context).sample_fmt = ffi::AV_SAMPLE_FMT_FLTP;
            (*context).sample_rate = RATE as i32;
            ffi::av_channel_layout_default(&mut (*context).ch_layout, CHANNELS as i32);
            (*context).bit_rate = BIT_RATE;
            (*context).time_base = ffi::AVRational { num: 1, den: RATE as i32 };
            // MP4 needs the stream headers up front, not inside the packets.
            (*context).flags |= ffi::AV_CODEC_FLAG_GLOBAL_HEADER as i32;
            check(ffi::avcodec_open2(context, codec, ptr::null_mut()), "cannot start the AAC encoder")?;
            encoder.frame_size = (*context).frame_size as usize;

            encoder.frame = ffi::av_frame_alloc();
            let frame = encoder.frame;
            if frame.is_null() {
                return Err("out of memory".to_string());
            }
            (*frame).format = ffi::AV_SAMPLE_FMT_FLTP as i32;
            (*frame).sample_rate = RATE as i32;
            (*frame).nb_samples = encoder.frame_size as i32;
            check(ffi::av_channel_layout_copy(&mut (*frame).ch_layout, &(*context).ch_layout), "cannot set up audio frame")?;
            check(ffi::av_frame_get_buffer(frame, 0), "cannot allocate audio frame")?;
            encoder.packet = ffi::av_packet_alloc();
            Ok(encoder)
        }
    }

    /// Encodes exactly one frame of interleaved samples that starts at timeline
    /// position `pts`. Hands the position, duration and bytes of every
    /// finished packet to `sink`.
    fn encode(&mut self, interleaved: &[f32], pts: i64, mut sink: impl FnMut(i64, i64, &[u8])) -> Result<(), String> {
        assert_eq!(interleaved.len(), self.frame_size * CHANNELS);
        // SAFETY: the frame holds `frame_size` float samples per channel plane,
        // and is made private to this encoder before it is written.
        unsafe {
            check(ffi::av_frame_make_writable(self.frame), "cannot reuse audio frame")?;
            for channel in 0..CHANNELS {
                let plane = std::slice::from_raw_parts_mut((*self.frame).data[channel] as *mut f32, self.frame_size);
                for (out, samples) in plane.iter_mut().zip(interleaved.chunks_exact(CHANNELS)) {
                    *out = samples[channel];
                }
            }
            (*self.frame).pts = pts;
            check(ffi::avcodec_send_frame(self.context, self.frame), "audio encoder rejected a frame")?;
            ffi::drain(self.context, self.packet, "audio encoder failed", |packet, data| sink(packet.pts, packet.duration, data))
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: each pointer is either null or owned by this struct.
        unsafe {
            ffi::av_packet_free(&mut self.packet);
            ffi::av_frame_free(&mut self.frame);
            ffi::avcodec_free_context(&mut self.context);
        }
    }
}

/// One audio track: a gapless timeline of samples that follows the clock.
struct TrackState {
    index: usize,
    encoder: Encoder,
    /// Interleaved samples that wait for a full encoder frame.
    pending: Vec<f32>,
    /// Timeline position of the end of `pending`, in sample frames since the
    /// recording started.
    position: i64,
    catching_up: bool,
    shared: Arc<Shared>,
}

impl TrackState {
    fn new(index: usize, shared: Arc<Shared>) -> Result<Self, String> {
        let position = clock_position(&shared);
        Ok(Self { index, encoder: Encoder::new()?, pending: Vec::new(), position, catching_up: false, shared })
    }

    fn append(&mut self, samples: &[f32]) -> Result<(), String> {
        self.pending.extend_from_slice(samples);
        self.position += (samples.len() / CHANNELS) as i64;
        let frame_len = self.encoder.frame_size * CHANNELS;
        let mut used = 0;
        while self.pending.len() - used >= frame_len {
            let pts = self.position - ((self.pending.len() - used) / CHANNELS) as i64;
            let (index, shared) = (self.index, &self.shared);
            self.encoder.encode(&self.pending[used..used + frame_len], pts, |pts, duration, data| {
                let packet = Packet { time_us: pts * 1_000_000 / RATE, pts, duration, key: true, data: Arc::from(data) };
                shared.ring.lock().unwrap().push_audio(index, packet);
            })?;
            used += frame_len;
        }
        self.pending.drain(..used);
        Ok(())
    }

    fn append_silence(&mut self, frames: i64) -> Result<(), String> {
        static SILENCE: [f32; 4096 * CHANNELS] = [0.0; 4096 * CHANNELS];
        let mut left = frames.max(0) as usize;
        while left > 0 {
            let count = left.min(4096);
            self.append(&SILENCE[..count * CHANNELS])?;
            left -= count;
        }
        Ok(())
    }

    /// Takes a block of interleaved samples captured up to clock position `now`.
    fn on_samples(&mut self, now: i64, samples: &[f32]) -> Result<(), String> {
        let placement = place(self.position, now, (samples.len() / CHANNELS) as i64, self.catching_up);
        self.catching_up = placement == Placement::Drop;
        match placement {
            Placement::Append => self.append(samples),
            Placement::AfterSilence(frames) => {
                self.append_silence(frames)?;
                self.append(samples)
            }
            Placement::Drop => Ok(()),
        }
    }

    fn on_tick(&mut self, now: i64) -> Result<(), String> {
        self.append_silence(idle_fill(self.position, now))
    }
}

struct Port {
    node: u32,
    input: bool,
    channel: String,
}

/// The owner of a playback node.
struct App {
    /// The process ids it is known by.
    pids: Vec<u32>,
    game: bool,
    discord: bool,
}

impl App {
    /// The track that takes its sound. While the user has picked a window,
    /// the sound of that window's program is the game sound and no other is.
    fn track(&self, picked: Option<Picked>) -> Track {
        let game = match picked {
            Some(picked) => self.pids.iter().any(|pid| detect::descends_from(*pid, picked.pid)),
            None => self.game,
        };
        track_of(game, self.discord)
    }
}

/// What this module knows about the PipeWire graph.
#[derive(Default)]
struct Graph {
    /// Application playback nodes: node id and the track the node's sound
    /// belongs to.
    apps: HashMap<u32, Track>,
    /// Who owns those nodes.
    owners: HashMap<u32, App>,
    /// The picked window that `apps` was sorted for.
    picked: Option<Picked>,
    /// Capture nodes of this program that take application sound: node id and
    /// the track of the node.
    captures: HashMap<u32, Track>,
    /// Audio ports by port id.
    ports: HashMap<u32, Port>,
    /// Process id of every PipeWire client, by client id.
    client_pids: HashMap<u32, u32>,
    /// Playback nodes whose owner is not known yet, kept to hear about it.
    watched: HashMap<u32, (pw::node::Node, pw::node::NodeListener)>,
    /// Links made by this program, by (output port, input port).
    links: HashMap<(u32, u32), pw::link::Link>,
}

impl Graph {
    /// Every (output port, input port) pair that must be linked: each
    /// application port to the same channel of the track that takes its sound.
    /// A mono application goes to all channels.
    fn wanted_links(&self) -> Vec<(u32, u32)> {
        // The input ports of the capture nodes, a few per track, found once:
        // the graph holds the ports of every program on the machine.
        let inputs: Vec<_> = self
            .ports
            .iter()
            .filter(|(_, port)| port.input)
            .filter_map(|(id, port)| Some((*id, port, self.captures.get(&port.node)?)))
            .collect();
        let mut pairs = Vec::new();
        for (out_id, out) in self.ports.iter().filter(|(_, port)| !port.input) {
            let Some(track) = self.apps.get(&out.node) else {
                continue;
            };
            for (in_id, input, taken) in &inputs {
                if *taken == track && (out.channel == input.channel || out.channel == "MONO") {
                    pairs.push((*out_id, *in_id));
                }
            }
        }
        pairs
    }

    /// Creates the wanted links that do not exist yet.
    fn link(&mut self, core: &pw::core::Core) {
        for (out, input) in self.wanted_links() {
            if self.links.contains_key(&(out, input)) {
                continue;
            }
            let properties = pw::properties::properties! {
                "link.output.node" => self.ports[&out].node.to_string(),
                "link.output.port" => out.to_string(),
                "link.input.node" => self.ports[&input].node.to_string(),
                "link.input.port" => input.to_string(),
                // The link goes away together with this program.
                "object.linger" => "false",
            };
            match core.create_object::<pw::link::Link>("link-factory", &properties) {
                Ok(link) => {
                    self.links.insert((out, input), link);
                }
                Err(error) => eprintln!("nvr: cannot capture an application's sound: {error}"),
            }
        }
    }

    /// Sorts the applications again when another window is picked, or none
    /// any more. A stream that changes its track is unlinked from the old one.
    fn pick(&mut self, picked: Option<Picked>) -> bool {
        if self.picked == picked {
            return false;
        }
        self.picked = picked;
        for (node, app) in &self.owners {
            let track = app.track(picked);
            if self.apps.insert(*node, track) != Some(track) {
                let ports = &self.ports;
                self.links.retain(|(out, _), _| ports.get(out).is_none_or(|port| port.node != *node));
            }
        }
        true
    }

    /// Forgets the PipeWire object `id`, which no longer exists.
    fn remove(&mut self, id: u32) {
        self.apps.remove(&id);
        self.owners.remove(&id);
        self.captures.remove(&id);
        self.client_pids.remove(&id);
        self.watched.remove(&id);
        if self.ports.remove(&id).is_some() {
            self.links.retain(|(out, input), _| *out != id && *input != id);
        }
    }
}

/// The track that the sound of an application's playback stream belongs to.
/// A game's stream is game sound whatever else its process is. A Discord
/// client is never background sound: without a Discord track in the recording
/// nothing takes its sound.
fn track_of(game: bool, discord: bool) -> Track {
    if game {
        Track::Game
    } else if discord {
        Track::Discord
    } else {
        Track::Background
    }
}

fn number(properties: &spa::utils::dict::DictRef, key: &str) -> Option<u32> {
    properties.get(key)?.parse().ok()
}

/// Serialized format request: 32 bit float, 48 kHz, stereo.
fn format_pod() -> Vec<u8> {
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::F32LE);
    info.set_rate(RATE as u32);
    info.set_channels(CHANNELS as u32);
    let mut position = [0; spa::param::audio::MAX_CHANNELS];
    position[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
    position[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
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

/// Runs until `shared.stop` is set or capture fails. Takes `ready` to report
/// the codec parameters of every track through it, once capture works.
pub fn run(tracks: &[Track], shared: &Arc<Shared>, ready: &mut Option<Sender<Result<Vec<CodecParams>, String>>>) -> Result<(), String> {
    let pipewire = |error: pw::Error| format!("PipeWire: {error}");
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(pipewire)?;
    let context = pw::context::ContextRc::new(&mainloop, None).map_err(pipewire)?;
    let core = context.connect_rc(None).map_err(|error| format!("cannot connect to PipeWire: {error}"))?;
    let registry = core.get_registry_rc().map_err(pipewire)?;
    let graph = Rc::new(RefCell::new(Graph { picked: shared.aim.lock().unwrap().picked, ..Graph::default() }));

    // Losing the PipeWire server ends the session. The daemon starts a new one.
    let _core_listener = core
        .add_listener_local()
        .error({
            let shared = shared.clone();
            move |id, _, _, message| {
                if id == pw::core::PW_ID_CORE {
                    eprintln!("nvr: lost the connection to PipeWire: {message}");
                    shared.stop.store(true, Ordering::Relaxed);
                }
            }
        })
        .register();

    let _registry_listener = registry
        .add_listener_local()
        .global({
            let (graph, core, registry) = (graph.clone(), core.clone(), registry.downgrade());
            move |global| {
                let Some(properties) = global.props else {
                    return;
                };
                match global.type_ {
                    ObjectType::Client => {
                        if let Some(pid) = number(properties, "pipewire.sec.pid") {
                            graph.borrow_mut().client_pids.insert(global.id, pid);
                        }
                    }
                    ObjectType::Port => {
                        let (Some(node), Some(direction), Some(channel)) = (number(properties, "node.id"), properties.get("port.direction"), properties.get("audio.channel")) else {
                            return;
                        };
                        let mut graph = graph.borrow_mut();
                        graph.ports.insert(global.id, Port { node, input: direction == "in", channel: channel.to_string() });
                        graph.link(&core);
                    }
                    ObjectType::Node if properties.get("media.class") == Some("Stream/Output/Audio") => {
                        // The process that owns a node is only in the node's
                        // full properties, which arrive as an info event.
                        let Some(node) = registry.upgrade().and_then(|registry| registry.bind::<pw::node::Node, _>(global).ok()) else {
                            return;
                        };
                        let (id, client) = (global.id, number(properties, "client.id"));
                        let listener = node
                            .add_listener_local()
                            .info({
                                let (graph, core) = (Rc::downgrade(&graph), core.clone());
                                move |info| {
                                    let (Some(graph), Some(properties)) = (graph.upgrade(), info.props()) else {
                                        return;
                                    };
                                    let mut graph = graph.borrow_mut();
                                    if graph.apps.contains_key(&id) {
                                        return;
                                    }
                                    // Applications report their own process id.
                                    // The connection's process id is the
                                    // fallback for those that do not.
                                    let reported = number(properties, "application.process.id");
                                    let connected = client.and_then(|client| graph.client_pids.get(&client).copied());
                                    let pids: Vec<u32> = [reported, connected].into_iter().flatten().collect();
                                    let game = pids.iter().any(|pid| detect::is_game_process(*pid));
                                    // A client in a sandbox reports a process
                                    // id that means nothing out here, so the
                                    // program name it reports counts as well.
                                    let discord = properties.get("application.process.binary").is_some_and(detect::is_discord_program)
                                        || pids.iter().any(|pid| detect::is_discord_process(*pid));
                                    let app = App { pids, game, discord };
                                    let track = app.track(graph.picked);
                                    graph.apps.insert(id, track);
                                    graph.owners.insert(id, app);
                                    graph.link(&core);
                                }
                            })
                            .register();
                        graph.borrow_mut().watched.insert(id, (node, listener));
                    }
                    _ => {}
                }
            }
        })
        .global_remove({
            let graph = graph.clone();
            move |id| graph.borrow_mut().remove(id)
        })
        .register();

    let format = format_pod();
    let mut states = Vec::new();
    let mut streams = Vec::new();
    for (index, track) in tracks.iter().enumerate() {
        let state = Rc::new(RefCell::new(TrackState::new(index, shared.clone())?));
        let properties = pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Audio",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Production",
            *pw::keys::APP_NAME => "nvr",
            *pw::keys::NODE_NAME => format!("nvr-{}", track.title().to_lowercase()),
            *pw::keys::NODE_DESCRIPTION => format!("nvr replay: {}", track.title()),
        };
        let stream = pw::stream::StreamBox::new(&core, "nvr", properties).map_err(pipewire)?;
        // Which application sound the track takes. The microphone takes none.
        let takes = (*track != Track::Mic).then_some(*track);
        let title = track.title();
        let listener = stream
            .add_local_listener_with_user_data(())
            .state_changed({
                let (graph, core) = (graph.clone(), core.clone());
                move |stream, _, _, state| match state {
                    StreamState::Paused | StreamState::Streaming => {
                        if let Some(track) = takes {
                            let mut graph = graph.borrow_mut();
                            if graph.captures.insert(stream.node_id(), track).is_none() {
                                graph.link(&core);
                            }
                        }
                    }
                    StreamState::Error(message) => eprintln!("nvr: {title} audio track failed: {message}"),
                    _ => {}
                }
            })
            .process({
                let (state, shared) = (state.clone(), shared.clone());
                // Kept between calls: this runs for every block of sound.
                let mut samples: Vec<f32> = Vec::new();
                move |stream, _| {
                    while let Some(mut buffer) = stream.dequeue_buffer() {
                        let now = clock_position(&shared);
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
                        samples.truncate(samples.len() - samples.len() % CHANNELS);
                        if let Err(error) = state.borrow_mut().on_samples(now, &samples) {
                            eprintln!("nvr: {title} audio track failed: {error}");
                            shared.stop.store(true, Ordering::Relaxed);
                        }
                    }
                }
            })
            .register()
            .map_err(pipewire)?;
        // Application tracks are linked by this module, the microphone track
        // by the session manager.
        let flags = if takes.is_some() { StreamFlags::MAP_BUFFERS } else { StreamFlags::MAP_BUFFERS | StreamFlags::AUTOCONNECT };
        let mut params = [spa::pod::Pod::from_bytes(&format).expect("a serialized pod is a pod")];
        stream.connect(spa::utils::Direction::Input, None, flags, &mut params).map_err(pipewire)?;
        states.push(state);
        streams.push((stream, listener));
    }

    let timer = mainloop.loop_().add_timer({
        let (mainloop, states, shared) = (mainloop.downgrade(), states.clone(), shared.clone());
        let (graph, core) = (graph.clone(), core.clone());
        move |_| {
            if shared.stop.load(Ordering::Relaxed) {
                if let Some(mainloop) = mainloop.upgrade() {
                    mainloop.quit();
                }
                return;
            }
            let picked = shared.aim.lock().unwrap().picked;
            let mut graph = graph.borrow_mut();
            if graph.pick(picked) {
                graph.link(&core);
            }
            drop(graph);
            let now = clock_position(&shared);
            for state in &states {
                if let Err(error) = state.borrow_mut().on_tick(now) {
                    eprintln!("nvr: audio encoding failed: {error}");
                    shared.stop.store(true, Ordering::Relaxed);
                }
            }
        }
    });
    timer.update_timer(Some(TICK), Some(TICK)).into_result().map_err(|error| format!("PipeWire: {error}"))?;

    // SAFETY: each encoder keeps its opened context until it is dropped.
    let params = states.iter().map(|state| unsafe { CodecParams::from_context(state.borrow().encoder.context) }).collect::<Result<Vec<_>, _>>()?;
    if let Some(ready) = ready.take() {
        let _ = ready.send(Ok(params));
    }
    mainloop.run();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_on_the_clock_is_appended() {
        assert_eq!(place(48_000, 49_024, 1024, false), Placement::Append);
        // A little early or late is normal scheduling jitter.
        assert_eq!(place(48_000, 49_024 + TOLERANCE, 1024, false), Placement::Append);
        assert_eq!(place(48_000, 49_024 - TOLERANCE, 1024, false), Placement::Append);
    }

    #[test]
    fn sound_after_a_pause_follows_silence_that_covers_the_pause() {
        let now = 48_000 * 60;
        assert_eq!(place(48_000, now, 1024, false), Placement::AfterSilence(now - 1024 - 48_000));
    }

    #[test]
    fn a_track_ahead_of_the_clock_drops_sound_until_it_is_back_on_it() {
        let ahead = 48_000 + TOLERANCE + 1;
        assert_eq!(place(ahead, 48_000 + 1024, 1024, false), Placement::Drop);
        assert_eq!(place(48_000 + 10, 48_000 + 1024, 1024, true), Placement::Drop);
        assert_eq!(place(48_000, 48_000 + 1024, 1024, true), Placement::Append);
        assert_eq!(place(48_000 + 10, 48_000 + 1024, 1024, false), Placement::Append);
    }

    #[test]
    fn an_idle_track_is_filled_to_just_behind_the_clock() {
        assert_eq!(idle_fill(0, 2 * TOLERANCE), 0);
        assert_eq!(idle_fill(0, 48_000), 48_000 - TOLERANCE);
    }

    fn graph(apps: &[(u32, Track)], captures: &[(u32, Track)], ports: &[(u32, u32, bool, &str)]) -> Graph {
        Graph {
            apps: apps.iter().copied().collect(),
            captures: captures.iter().copied().collect(),
            ports: ports.iter().map(|&(id, node, input, channel)| (id, Port { node, input, channel: channel.to_string() })).collect(),
            ..Graph::default()
        }
    }

    #[test]
    fn a_picked_window_takes_the_game_track_until_it_is_let_go() {
        let own = std::process::id();
        let mut graph = graph(&[(1, Track::Game), (2, Track::Background)], &[], &[]);
        graph.owners.insert(1, App { pids: vec![1], game: true, discord: false });
        graph.owners.insert(2, App { pids: vec![own], game: false, discord: false });
        let picked = Some(Picked { id: 7, pid: own });
        assert!(graph.pick(picked));
        assert_eq!((graph.apps[&1], graph.apps[&2]), (Track::Background, Track::Game));
        assert!(!graph.pick(picked), "nothing changed");
        assert!(graph.pick(None));
        assert_eq!((graph.apps[&1], graph.apps[&2]), (Track::Game, Track::Background));
    }

    fn sorted(mut pairs: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
        pairs.sort();
        pairs
    }

    #[test]
    fn game_and_other_applications_go_to_their_own_tracks() {
        // Node 1 is a game, node 2 a music player. Node 8 is the game track,
        // node 9 the background track.
        let graph = graph(
            &[(1, Track::Game), (2, Track::Background)],
            &[(8, Track::Game), (9, Track::Background)],
            &[(10, 1, false, "FL"), (11, 1, false, "FR"), (20, 2, false, "FL"), (21, 2, false, "FR"), (80, 8, true, "FL"), (81, 8, true, "FR"), (90, 9, true, "FL"), (91, 9, true, "FR")],
        );
        assert_eq!(sorted(graph.wanted_links()), [(10, 80), (11, 81), (20, 90), (21, 91)]);
    }

    #[test]
    fn mono_applications_go_to_both_channels() {
        let graph = graph(&[(1, Track::Background)], &[(9, Track::Background)], &[(10, 1, false, "MONO"), (90, 9, true, "FL"), (91, 9, true, "FR")]);
        assert_eq!(sorted(graph.wanted_links()), [(10, 90), (10, 91)]);
    }

    #[test]
    fn nothing_is_linked_without_a_track_for_it() {
        // Only a game track exists, and the only application is not a game.
        // Node 3 is a playback node whose owner is still unknown.
        let graph = graph(&[(2, Track::Background)], &[(8, Track::Game)], &[(20, 2, false, "FL"), (30, 3, false, "FL"), (80, 8, true, "FL")]);
        assert!(graph.wanted_links().is_empty());
    }

    #[test]
    fn a_discord_client_is_never_background_sound() {
        assert_eq!(track_of(false, true), Track::Discord);
        assert_eq!(track_of(false, false), Track::Background);
        // A game stays a game: the launcher's mark wins over the program name.
        assert_eq!(track_of(true, true), Track::Game);
    }

    #[test]
    fn every_stream_reaches_one_track_at_most_whatever_tracks_are_on() {
        // The capture node of a track that is on, and the port of that node.
        let capture = |track: Track| 7 + Track::ALL.iter().position(|other| *other == track).unwrap() as u32;
        let port = |track: Track| capture(track) * 10;
        let streams = [Track::Game, Track::Background, Track::Discord];
        for combination in 0..8u32 {
            let on: Vec<Track> = streams.into_iter().enumerate().filter(|(bit, _)| combination & (1 << bit) != 0).map(|(_, track)| track).collect();
            let has = |track: Track| on.contains(&track).then_some(track);
            // Node 1 is a game, node 2 a Discord client, node 3 a Discord
            // client that a game launcher started, node 4 a music player.
            let apps = [(1, true, false), (2, false, true), (3, true, true), (4, false, false)];
            let expected = [(1, has(Track::Game)), (2, has(Track::Discord)), (3, has(Track::Game)), (4, has(Track::Background))];
            let nodes: Vec<(u32, Track)> = apps.iter().map(|&(node, game, discord)| (node, track_of(game, discord))).collect();
            let captures: Vec<(u32, Track)> = on.iter().map(|&track| (capture(track), track)).collect();
            let mut ports: Vec<(u32, u32, bool, &str)> = apps.iter().map(|&(node, ..)| (node, node, false, "FL")).collect();
            ports.extend(on.iter().map(|&track| (port(track), capture(track), true, "FL")));
            let wanted: Vec<(u32, u32)> = expected.iter().filter_map(|&(node, track)| Some((node, port(track?)))).collect();
            assert_eq!(sorted(graph(&nodes, &captures, &ports).wanted_links()), wanted, "tracks {on:?}");
        }
    }
}
