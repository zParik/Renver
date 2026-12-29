//! What the tests of both versions need to hold the panel to how it is painted.

use super::*;

/// The surface position of the middle of a control.
pub(super) fn middle(panel: &Panel, control: Control) -> (f32, f32) {
    let rect = panel.scene.hits.iter().find(|(other, _)| *other == control).unwrap_or_else(|| panic!("{control:?} is not shown")).1;
    let (fit, origin) = panel.placement();
    (origin.0 + (rect.x + rect.w / 2.0) * fit, origin.1 + rect.middle() * fit)
}

pub(super) fn click(panel: &mut Panel, control: Control) -> Vec<Effect> {
    let (x, y) = middle(panel, control);
    let mut effects = panel.input(Input::Press { x, y });
    effects.extend(panel.input(Input::Release { x, y }));
    effects
}

pub(super) fn texts(panel: &Panel) -> Vec<String> {
    panel.scene.items.iter().filter_map(|item| if let Item::Text { text, .. } = item { Some(text.clone()) } else { None }).collect()
}

/// `panel`, with its words taken from `texts`.
pub(super) fn speaking(mut panel: Panel, texts: &'static Texts) -> Panel {
    panel.texts = texts;
    panel.rebuild();
    panel
}

/// Paints the panel at `scale` over a stand-in for a game.
pub(super) fn painted(panel: &mut Panel, scale: f32) -> (usize, usize, Vec<u32>, Option<Damage>) {
    let (width, height) = ((panel.surface.0 * scale) as usize, (panel.surface.1 * scale) as usize);
    let mut pixels = vec![0u32; width * height];
    let damage = panel.paint(&mut Frame { pixels: &mut pixels, width, height, scale });
    (width, height, pixels, damage)
}

/// The colours of a painted frame over a stand-in for a game: a slow
/// gradient, seen through what the panel leaves.
pub(super) fn over_game(width: usize, height: usize, pixels: &[u32]) -> impl Iterator<Item = [u8; 3]> {
    pixels.iter().enumerate().map(move |(index, pixel)| {
        let (x, y) = (index % width, index / width);
        let game = [90 + 120 * x / width, 110 + 60 * y / height, 150 - 70 * x / width];
        let rest = 255 - (pixel >> 24) as usize;
        std::array::from_fn(|at| ((pixel >> [16, 8, 0][at] & 0xff) as usize + game[at] * rest / 255) as u8)
    })
}

/// A number for a frame: FNV-1a over the bytes of its pixels.
pub(super) fn print_of(pixels: &[u32]) -> u64 {
    pixels.iter().flat_map(|pixel| pixel.to_le_bytes()).fold(0xcbf2_9ce4_8422_2325, |print, byte| (print ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3))
}

/// A round icon button will stand in the top row, left of "More options".
/// Its place, a little grown, is painted black and so left out of the print.
/// Returns what was painted there.
pub(super) fn black_out_icon(panel: &Panel, scale: f32, width: usize, pixels: &mut [u32]) -> Vec<u32> {
    let more = panel.scene.hit_of(Control::More).unwrap();
    let (left, top) = (more.x - 10.0 - CONTROL - 4.0, more.y - 4.0);
    let (fit, origin) = panel.placement();
    let across = |x: f32| (origin.0 + x * fit) * scale;
    let down = |y: f32| (origin.1 + y * fit) * scale;
    let columns = across(left).floor() as usize..across(left + CONTROL + 8.0).ceil() as usize;
    let mut covered = Vec::new();
    for y in down(top).floor() as usize..down(top + CONTROL + 8.0).ceil() as usize {
        for pixel in &mut pixels[y * width..][columns.clone()] {
            covered.push(std::mem::replace(pixel, 0xff00_0000));
        }
    }
    covered
}

/// Panels in the states whose pictures are held, with the words of `texts` and
/// with `config`, over `daemon`, which says whether it records.
pub(super) fn walks(texts: &'static Texts, config: &Config, daemon: fn(bool) -> Daemon) -> Vec<(&'static str, Panel)> {
    let over = |daemon: Daemon| {
        let mut panel = speaking(Panel::new(config.clone()), texts);
        panel.resize(1920.0, 1080.0);
        panel.set_daemon(daemon);
        panel
    };
    // While it records, with something else to say.
    let says = |change: &dyn Fn(&mut Info)| {
        let Daemon::Running(mut info) = daemon(true) else { unreachable!() };
        change(&mut info);
        over(Daemon::Running(info))
    };
    let pressed = |mut panel: Panel, control: Control| {
        click(&mut panel, control);
        panel
    };
    let old = || Daemon::Running(Info::default());
    let more = || pressed(over(daemon(true)), Control::More);
    let mut phrase = pressed(more(), Control::Voice(true));
    phrase.set_phrase(Spoken::Recording(Step::Speak { take: 1 }));
    let displays = says(&|info| {
        info.record = Some("always".to_string());
        if info.displays.is_empty() {
            info.displays = [("HDMI-A-3", "LC27G5xT"), ("eDP-1", "Built-in screen")].map(|(name, label)| Display { name: name.to_string(), label: label.to_string() }).to_vec();
        }
    });
    vec![
        ("recording", over(daemon(true))),
        ("idle", over(daemon(false))),
        ("no daemon", over(Daemon::NotRunning)),
        ("old daemon", over(old())),
        ("more", more()),
        ("more old daemon", pressed(over(old()), Control::More)),
        ("staged", pressed(over(daemon(true)), Control::Codec(1))),
        ("copies", says(&|info| info.copies = 3)),
        ("key waits", pressed(over(daemon(true)), Control::Key(Action::Save))),
        ("phrase", phrase),
        ("compress", pressed(over(daemon(true)), Control::Compress(true))),
        ("film", says(&|info| info.film = Some(Some(75)))),
        ("displays", pressed(displays, Control::Displays)),
    ]
}

/// Holds each walk at a scale of 1.0 and of 1.5 to its print in `prints`.
pub(super) fn check_prints(walks: Vec<(&'static str, Panel)>, prints: &[(&str, u64, u64)]) {
    let print = |name: &str, panel: &mut Panel, scale: f32| {
        let (width, _, mut pixels, _) = painted(panel, scale);
        let covered = black_out_icon(panel, scale, width, &mut pixels);
        assert!(covered.windows(2).all(|pair| pair[0] == pair[1]), "{name}: something is drawn where the icon will stand, at {scale}");
        print_of(&pixels)
    };
    let found: Vec<(&str, u64, u64)> = walks.into_iter().map(|(name, mut panel)| (name, print(name, &mut panel, 1.0), print(name, &mut panel, 1.5))).collect();
    assert_eq!(found, prints, "{found:#x?}");
}

/// True when `text` holds a letter that no entry of the pseudo language can have put there.
fn written_in_code(text: &str) -> bool {
    let rest = ["Renver", "H.264", "HEVC", "AV1", "CPU", "GPU", "Discord", "CTRL", "ALT", "SUPER", "SHIFT"].iter().fold(text.to_string(), |rest, same| rest.replace(same, ""));
    rest.chars().any(|character| character.is_alphabetic() && !matches!(character, 'x' | 'X'))
}

/// Settings with keys that are named without a letter, but for the names that
/// stay the same in every language.
fn quiet_config() -> Config {
    Config { save_key: "ALT+1".to_string(), overlay_key: "ALT+2".to_string(), record_key: "ALT+3".to_string(), screenshot_key: "ALT+4".to_string(), ..Config::default() }
}

/// `info` as a daemon says it that adds no word of its own: no status, no key
/// that is set, and digits for every name.
pub(super) fn without_words(info: Info) -> Daemon {
    let name = || "1234".to_string();
    let displays = ["1234", "5678"].map(|name| Display { name: name.to_string(), label: name.to_string() });
    Daemon::Running(Info { game: name(), status: String::new(), keys: std::array::from_fn(|_| "1234: not set".to_string()), window: Some((7, name())), displays: displays.to_vec(), ..info })
}

/// Holds the main page in every walk to words that come from the file. `quiet`
/// is a daemon that adds none of its own.
pub(super) fn check_words_of_walks(quiet: fn(bool) -> Daemon) {
    for (name, panel) in walks(Texts::pseudo(), &quiet_config(), quiet).into_iter().filter(|(name, _)| !name.starts_with("more") && *name != "phrase") {
        for text in texts(&panel) {
            assert!(!written_in_code(&text), "{name}: {text:?}");
        }
    }
}

/// The same for the states of the main page that no walk shows. `panel` speaks
/// the pseudo language.
pub(super) fn check_words_beside_walks(panel: fn() -> Panel, quiet: fn(bool) -> Daemon) {
    let check = |name: &str, recording: bool, info: &dyn Fn(&mut Info), change: &dyn Fn(&mut Panel)| {
        let mut panel = panel();
        (panel.config, panel.applied) = (quiet_config(), quiet_config());
        let Daemon::Running(mut said) = quiet(recording) else { unreachable!() };
        info(&mut said);
        panel.set_daemon(Daemon::Running(said));
        change(&mut panel);
        panel.rebuild();
        for text in texts(&panel) {
            assert!(!written_in_code(&text), "{name}: {text:?}");
        }
    };
    let same = |_: &mut Panel| {};
    // What is recorded, and the window that can be picked.
    for source in ["window", "waiting", "screen", "no_window", "unsupported"] {
        check(source, true, &|info| info.source = Some(source.to_string()), &same);
        check(source, true, &|info| (info.source, info.picked, info.remembered) = (Some(source.to_string()), Some("1234".to_string()), Some(true)), &same);
    }
    check("nothing to pick", true, &|info| info.window = None, &same);
    check("no picking here", true, &|info| info.capture = Some(false), &same);
    check("a mode that is set", true, &|info| info.always = true, &same);
    check("a display that is gone", true, &|info| (info.record, info.monitor) = (Some("always".to_string()), Some("9".to_string())), &|panel| panel.config.monitor = Some("9".to_string()));
    // Each of the warnings, with and without the length of the buffer.
    let always = Some("always".to_string());
    for buffered in [None, Some(42), Some(60), Some(95)] {
        check("the mode stops it", true, &|info| (info.record, info.game, info.buffered) = (always.clone(), String::new(), buffered), &|panel| (panel.config.record, panel.staged) = ("games".to_string(), true));
        check("it starts over", true, &|info| info.buffered = buffered, &|panel| (panel.config.fps, panel.staged) = (30, true));
    }
    check("the mode waits", true, &|info| info.record = always.clone(), &|panel| (panel.config.record, panel.staged) = ("games".to_string(), true));
    check("nothing is lost", false, &|_| {}, &|panel| (panel.config.fps, panel.staged) = (30, true));
    // The settings that open more of them, or say something else.
    check("the overlay", true, &|_| {}, &|panel| panel.config.input_overlay = true);
    check("no key reader", true, &|info| info.inputs = Some(false), &same);
    check("a buffer that stays", true, &|_| {}, &|panel| panel.config.clip_clears_buffer = false);
    check("much memory", true, &|_| {}, &|panel| panel.config.bitrate_mbps = MAX_BITRATE);
    for copies in [1, 2] {
        check("copies while nothing runs", false, &|info| (info.copies, info.game) = (copies, String::new()), &same);
        check("copies that wait", true, &|info| info.copies = copies, &same);
    }
}

/// Writes every walk as a PNG picture into the folder named by
/// `RENVER_PICTURES`, if it is set.
pub(super) fn write_pictures(walks: Vec<(&'static str, Panel)>) {
    let Some(folder) = std::env::var_os("RENVER_PICTURES") else { return };
    std::fs::create_dir_all(&folder).unwrap();
    for (name, mut panel) in walks {
        let (width, height, pixels, _) = painted(&mut panel, 1.0);
        let pixels = over_game(width, height, &pixels).flat_map(|[red, green, blue]| [red, green, blue, 255]).collect();
        let picture = crate::png::Picture { width, height, stride: width * 4, order: crate::png::Order::Rgba, pixels };
        crate::png::write(&picture, &std::path::Path::new(&folder).join(format!("en-{name}.png"))).unwrap();
    }
}
