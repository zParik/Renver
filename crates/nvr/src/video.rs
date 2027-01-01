//! The video thread: grab the game's window or the screen, composite it,
//! encode it and push the packets into the replay buffer.

use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use nvr_kms_helper::{Plane, PlaneMeta};

use crate::card::Card;
use crate::config::Config;
use crate::encoder::Encoder;
use crate::gbm::Buffer;
use crate::gl::{Compositor, Reading};
use crate::inputs;
use crate::kms::Capture;
use crate::mux::CodecParams;
use crate::recorder::{Shared, Wanted};
use crate::ring::Packet;
use crate::size::video_size;
use crate::toplevel::WindowCapture;
use crate::window::alone::Alone;
use crate::window::{self, Tracker, Watcher};
use nvr_core::log;
use nvr_core::png::Picture;
use nvr_core::still::Still;

/// What the video thread reports once it is recording.
pub struct VideoInfo {
    pub params: CodecParams,
    pub fps: u32,
    /// The name it has in the config.
    pub codec: String,
    /// The connector of the monitor whose size the frame has.
    pub output: String,
    pub size: (u32, u32),
}

/// How long the graphics card may take to copy a picture of the screen. A
/// game that keeps the card busy lets the copy wait behind its own pictures,
/// for about as long as one of them takes. The frame is late then, which
/// costs the game nothing. Giving up does: the window's pictures come through
/// Hyprland, which draws each of them once more.
const COPIED_WITHIN: Duration = Duration::from_millis(100);
/// Why the screen stands in no longer when the copy took longer.
const COPY_TOO_LATE: &str = "the graphics card took too long to copy the screen";

/// Where the picture of the whole screen comes from.
enum Screen {
    Kms(Capture),
    TestPattern,
}

/// The window picture in `buffer` as a plane that fills as much of a frame
/// of `width` by `height` pixels as its shape allows.
fn plane(buffer: &Buffer, width: u32, height: u32) -> Result<Plane, String> {
    let (x, y, fitted_width, fitted_height) = window::fit((buffer.width, buffer.height), (width, height));
    let meta = PlaneMeta {
        objects: 1,
        width: buffer.width,
        height: buffer.height,
        fourcc: buffer.fourcc,
        modifier: buffer.modifier,
        pitches: [buffer.stride, 0, 0, 0],
        offsets: [buffer.offset, 0, 0, 0],
        crtc_x: x,
        crtc_y: y,
        crtc_w: fitted_width,
        crtc_h: fitted_height,
        src_x: 0,
        src_y: 0,
        src_w: buffer.width,
        src_h: buffer.height,
    };
    let fd = buffer.fd().try_clone().map_err(|e| format!("cannot share the window's buffer: {e}"))?;
    Ok(Plane { meta, fds: vec![fd] })
}

/// Parses the `NVR_TEST_PATTERN` developer setting: `<drm card>:<width>x<height>`.
fn test_pattern() -> Option<(String, u32, u32)> {
    let value = std::env::var("NVR_TEST_PATTERN").ok()?;
    let (card, size) = value.rsplit_once(':')?;
    let (width, height) = size.split_once('x')?;
    Some((card.to_string(), width.parse().ok()?, height.parse().ok()?))
}

/// Gives `picture` to everybody who waits for it. Somebody who has given up
/// does not mind.
fn hand_out(wanted: &[Wanted], picture: Result<Picture, String>) {
    let picture = picture.map(Arc::new);
    wanted.iter().for_each(|one| drop(one.send(picture.clone())));
}

/// Runs until `shared.stop` is set or capture fails. Takes `ready` to report
/// through it, as soon as recording works.
pub fn run(config: &Config, shared: &Arc<Shared>, ready: &mut Option<Sender<Result<VideoInfo, String>>>) -> Result<(), String> {
    // What recording one window needs, or why it cannot be done here.
    let (mut windows, mut desktop, mut broken) = match window::open() {
        Ok((capture, desktop)) => (Some(capture), Some(desktop), None),
        Err(reason) => (None, None, Some(Arc::<str>::from(reason))),
    };
    let (mut screen, card, width, height, refresh, name) = match test_pattern() {
        Some((card, width, height)) => (Screen::TestPattern, card, width, height, config.fps, "test pattern".to_string()),
        None => {
            // The frame takes the size of the monitor the game's window is
            // on now, and keeps it: a new size would start the encoder over
            // and empty the buffer.
            let aim = *shared.aim.lock().unwrap();
            let on = match &mut desktop {
                // `monitor` is about the whole screen.
                Some(desktop) if aim.one_window => {
                    desktop.windows().ok().and_then(|windows| desktop.monitor(window::target(&windows, aim.picked)?))
                }
                _ => None,
            };
            let capture = match on {
                Some(monitor) => Capture::start(Some(&monitor)).or_else(|_| Capture::start(config.monitor.as_deref()))?,
                None => Capture::start(config.monitor.as_deref())?,
            };
            let hello = capture.hello.clone();
            (Screen::Kms(capture), hello.card, hello.width, hello.height, hello.refresh, hello.connector)
        }
    };
    let mut watcher = desktop.map(|desktop| {
        let shared = shared.clone();
        Watcher::start(desktop, move || *shared.aim.lock().unwrap())
    });
    let fps = config.fps.min(refresh.max(1));

    let known = Card::new(&card);
    let size = video_size((width, height), known.is_integrated());
    // The order matters: the encoder goes before the OpenGL context does.
    let mut compositor = Compositor::new(&card, (width, height), size)?;
    let mut encoder = Encoder::new(config, &known, &mut compositor, fps)?;

    let info = VideoInfo {
        params: encoder.params()?,
        fps,
        codec: config.codec.clone(),
        output: name.clone(),
        size,
    };
    if let Some(ready) = ready.take() {
        let _ = ready.send(Ok(info));
    }

    let frame_time = Duration::from_secs_f64(1.0 / fps as f64);
    let (mut tracker, wait) = (Tracker::default(), window::wait());
    // What the frame before this one held. `Shared::source` starts the same.
    let mut recorded = window::Source::Screen;
    let mut last_tick = -1i64;
    let mut inputs = nvr_core::inputs::Overlay::new(size.0, size.1);
    let mut still = Still::new(fps, false);
    // Hyprland can tell when the game's window is all that a monitor shows.
    let alone = match &screen {
        Screen::Kms(_) if config.fullscreen_from_screen => Alone::watch(name),
        _ => None,
    };
    // The screen stands in for the game's window at the moment, and the
    // window has shown no new picture since it last did.
    let (mut from_screen, mut stale) = (false, false);
    // The window that the picture of the frame before is to show alone, and
    // when the screen was read for it. The encoder holds that picture back
    // until Hyprland has said so.
    let mut unchecked: Option<(u64, Instant)> = None;
    // Screenshots that the card still copies, and who waits for them.
    let mut readings: Vec<(Reading, Vec<Wanted>)> = Vec::new();
    let mut result = Ok(());
    while !shared.stop.load(Ordering::Relaxed) {
        // Frame numbers follow the clock, so a late frame leaves a gap in the
        // timestamps and the video stays in sync with real time.
        let elapsed = shared.start.elapsed();
        let tick = (elapsed.as_secs_f64() * fps as f64) as i64;
        if tick <= last_tick {
            let next = frame_time * (last_tick + 1) as u32;
            std::thread::sleep(next.saturating_sub(elapsed));
            continue;
        }
        last_tick = tick;

        readings.retain(|(reading, wanted)| {
            let Some(picture) = reading.done() else { return true };
            hand_out(wanted, picture);
            false
        });

        result = (|| {
            // A frame that repeats the one before holds the input overlay
            // already, so a screenshot needs one that is drawn anew.
            let asked = !shared.wanted.lock().unwrap().is_empty();
            let window::Aim { one_window, picked, notifications } = *shared.aim.lock().unwrap();
            // A picked window that shows no picture stays black: the user
            // asked for that window, not for what else is on the screen.
            let wait = if picked.is_some() { Duration::MAX } else { wait };
            // The capture is asked on every frame, also for no window: that
            // is what reads the compositor's messages.
            let target = watcher.as_ref().filter(|_| one_window).and_then(Watcher::target);
            let lone = alone.as_ref().zip(target);
            if let Some(alone) = &alone {
                alone.allow_notifications(notifications);
            }
            let stood_in = from_screen;
            from_screen = lone.is_some_and(|(alone, window)| {
                from_screen || {
                    alone.ask();
                    alone.settled(window)
                }
            });
            if from_screen != stood_in {
                log!("the game's picture comes from {}", if from_screen { "the screen, which shows nothing else" } else { "its window again" });
            }
            let picture = match windows.as_mut().map(|capture| capture.frame(target, !from_screen).and_then(|buffer| buffer.map(|buffer| plane(buffer, width, height)).transpose())) {
                Some(Ok(picture)) => picture,
                Some(Err(reason)) => {
                    (windows, watcher, broken) = (None, None, Some(reason.into()));
                    None
                }
                None => None,
            };
            // Where in the frame the window is. There may be black beside it.
            let part = picture.as_ref().filter(|_| !from_screen).map_or((0, 0, width, height), |plane| (plane.meta.crtc_x, plane.meta.crtc_y, plane.meta.crtc_w, plane.meta.crtc_h));
            let mut source = tracker.source(elapsed, one_window, broken.as_ref(), picture.is_some(), wait);
            let overlay = shared.input_overlay.lock().unwrap().clone();
            let problem = inputs.follow(overlay.as_ref(), inputs::Reader::start);
            // The picture of a window is from a moment ago, and the overlay
            // shows what was held then.
            let taken = windows.as_ref().filter(|_| source == window::Source::Window && !from_screen).and_then(|capture| capture.taken());
            let mut shown = overlay.as_ref().filter(|_| source != window::Source::Waiting).and_then(|_| inputs.shown(taken));
            // Only a window says when it has a new picture. A buffer of the
            // screen can hold one without a sign: a game that takes turns with
            // two shows the same one in every second frame of its own.
            let mut spared = match source {
                window::Source::Window => {
                    let news = overlay.as_ref().is_some_and(|overlay| !overlay.own_track && inputs.is_news(shown, overlay.colors));
                    let new = windows.as_ref().is_some_and(WindowCapture::is_new);
                    // The window's last picture is from before the screen
                    // stood in. It is not shown again.
                    stale &= !new && !from_screen;
                    stale || still.spares(tick, from_screen || new || news || asked || source != recorded)
                }
                window::Source::Waiting => still.spares(tick, source != recorded),
                _ => false,
            };
            // Hyprland is only asked once the card has copied the screen: it
            // draws into the buffer of the screen again soon. Waiting for the
            // copy costs the game frame rate, so the picture of the frame
            // before is asked about here, one frame later, when the copy is
            // done anyway.
            let mut whole = Ok(());
            if let Some((window, read)) = unchecked.take() {
                match lone {
                    Some((alone, now)) if from_screen && now == window => {
                        whole = if encoder.held_back_is_drawn(COPIED_WITHIN) { alone.held(window, read) } else { Err(COPY_TOO_LATE) };
                        if whole.is_err() {
                            encoder.forget_held_back(&compositor);
                        }
                    }
                    // The screen stands in no longer, so nobody can say
                    // what that picture showed.
                    _ => encoder.forget_held_back(&compositor),
                }
            }
            // For the picture of this frame, if it is held back.
            let mut check = None;
            if whole.is_ok()
                && let (window::Source::Window, true, Screen::Kms(capture)) = (&source, from_screen, &mut screen)
            {
                let read = Instant::now();
                let planes = capture.frame()?;
                whole = match lone {
                    _ if planes.is_empty() => Err("the screen shows nothing"),
                    Some((alone, window)) => {
                        compositor.draw(planes)?;
                        if asked || !encoder.holds_back() {
                            // A screenshot is read at once, and so does an
                            // encoder that holds nothing back.
                            if compositor.drawn(COPIED_WITHIN) { alone.held(window, read) } else { Err(COPY_TOO_LATE) }
                        } else {
                            check = Some((window, read));
                            Ok(())
                        }
                    }
                    None => Err("the window is gone"),
                };
            } else if whole.is_ok()
                && let (window::Source::Window, Some(plane), false) = (&source, picture, spared)
                && let Err(error) = compositor.draw(vec![plane])
            {
                (windows, watcher, broken) = (None, None, Some(format!("the graphics driver cannot read the window's buffer: {error}").into()));
                source = tracker.source(elapsed, one_window, broken.as_ref(), false, wait);
            }
            if let Err(reason) = whole {
                // What was drawn may show more than the window, so it is
                // not encoded. The video keeps the picture before it
                // until the window has a new one.
                (from_screen, stale, spared) = (false, true, true);
                log!("the game's picture comes from its window again: {reason}");
            }
            // Whether this frame has a new picture. The overlay is not laid
            // over a repeated one, which holds it already.
            let mut drawn = true;
            match (&source, &mut screen) {
                (window::Source::Window, _) => {}
                (window::Source::Waiting, _) => {
                    if !spared {
                        compositor.draw(Vec::new())?;
                    }
                    drawn = false;
                }
                (_, Screen::Kms(capture)) => {
                    let planes = capture.frame()?;
                    // Nothing on screen (monitor asleep): repeat the last picture.
                    drawn = !planes.is_empty();
                    spared = still.spares(tick, drawn || source != recorded);
                    if drawn {
                        compositor.draw(planes)?;
                    }
                }
                (_, Screen::TestPattern) => compositor.draw_test_pattern(tick as u64),
            }
            if asked {
                // Without a new picture from the game the next frame may have
                // one. A window without any, or a screen that is off, has none.
                let reading = match (&source, drawn, spared) {
                    (window::Source::Waiting, ..) => Some(Err("the game shows no picture yet".to_string())),
                    (_, false, _) => Some(Err("the screen is off".to_string())),
                    (_, true, true) => None,
                    (window::Source::Window, true, false) => Some(compositor.read(part)),
                    (_, true, false) => Some(compositor.read((0, 0, width, height))),
                };
                match reading {
                    Some(Ok(reading)) => readings.push((reading, std::mem::take(&mut *shared.wanted.lock().unwrap()))),
                    Some(Err(why)) => hand_out(&std::mem::take(&mut *shared.wanted.lock().unwrap()), Err(why)),
                    None => {}
                }
            }
            if let Some(overlay) = overlay.as_ref().filter(|overlay| !overlay.own_track) {
                if drawn && !spared {
                    inputs.lay(&mut compositor, overlay.position, overlay.colors, shown);
                }
                shown = None;
            }
            // A frame without a new picture shows what the last one did.
            if drawn || overlay.is_none() {
                shared.ring.lock().unwrap().push_inputs(tick * 1_000_000 / fps as i64, shown);
            }
            let mut told = shared.input_problem.lock().unwrap();
            if *told != problem {
                if let Some(problem) = &problem {
                    log!("no input overlay: {problem}");
                }
                *told = problem;
            }
            drop(told);
            if source != recorded {
                log!("recording {}", source.words());
                *shared.source.lock().unwrap() = source.clone();
                recorded = source;
            }
            encoder.encode((!spared).then_some(&mut compositor), tick, |pts, key, data| {
                let packet = Packet { time_us: pts * 1_000_000 / fps as i64, pts, duration: 1, key, data: Arc::from(data) };
                shared.ring.lock().unwrap().push_video(packet);
            })?;
            unchecked = check.filter(|_| !spared);
            Ok(())
        })();
        if result.is_err() {
            break;
        }
    }
    result
}
