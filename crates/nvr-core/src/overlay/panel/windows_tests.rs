//! What the shared panel shows on Windows. The Linux version tests the rest.

use super::*;

/// As the overlay describes a session that records, or does not.
fn info(recording: bool) -> Info {
    Info {
        recording,
        game: if recording { "Hollow Knight".to_string() } else { String::new() },
        status: if recording { "1920x1080 at 60 FPS, 12 of 60 s" } else { "Not recording, no game is running" }.to_string(),
        keys: ["save key CTRL+F10: registered with Windows".to_string(), "overlay key CTRL+F9: used by another program".to_string(), "record key CTRL+F11: registered with Windows".to_string(), "short clip key: not set".to_string(), "medium clip key: not set".to_string(), "screenshot key CTRL+F8: registered with Windows".to_string()],
        clips: true,
        known_tracks: Some(Track::ALL.to_vec()),
        record: Some("games".to_string()),
        buffered: recording.then_some(12),
        capture: Some(true),
        compress: true,
        inputs: Some(true),
        colors: true,
        ..Info::default()
    }
}

fn panel(info: Info) -> Panel {
    let mut panel = Panel::new(Config::default());
    panel.resize(1920.0, 1080.0);
    panel.set_daemon(Daemon::Running(info));
    panel
}

/// Every state that a player can bring the panel into.
fn panels() -> Vec<Panel> {
    let below = |recording| Info { window: Some((7, "Paint".to_string())), remembered: Some(false), ..info(recording) };
    let picked = Info { picked: Some("A program with quite a long name of its own".to_string()), remembered: Some(true), ..info(true) };
    let mut always = Panel::new(Config { record: "always".to_string(), input_overlay: true, compress: true, ..Config::default() });
    always.resize(1920.0, 1080.0);
    let displays = [("SAM7058#5&1", "Odyssey G5"), ("LEN40A9#4&2", "Built-in screen")].map(|(name, label)| Display { name: name.to_string(), label: label.to_string() });
    always.set_daemon(Daemon::Running(Info { record: Some("always".to_string()), source: Some("screen".to_string()), displays: displays.to_vec(), ..info(true) }));
    assert!(always.shown(Stop::Display));
    let mut staged = panel(below(true));
    staged.config.fps = 30;
    staged.hold();
    let mut waiting = panel(below(false));
    waiting.wait_for_save_key();
    waiting.rebuild();
    vec![panel(info(false)), panel(info(true)), panel(below(false)), panel(below(true)), panel(picked), always, staged, waiting]
}

fn texts(panel: &Panel) -> Vec<String> {
    panel.scene.items.iter().filter_map(|item| if let Item::Text { text, .. } = item { Some(text.clone()) } else { None }).collect()
}

#[test]
fn every_row_is_there() {
    for panel in panels() {
        let texts = texts(&panel);
        for row in ["Record", "Buffer length", "Frame rate", "Bitrate", "Codec", "Audio tracks", "Save clip key", "Panel key", "This window", "Auto-compress", "Save clip", "Input overlay", "Short clip", "Medium clip", "Screenshot", "Short / medium", "After a clip"] {
            assert!(texts.iter().any(|text| text == row), "{row}: {texts:?}");
        }
        assert!(Track::ALL.iter().all(|track| texts.iter().any(|text| text == track_label(*track))), "{texts:?}");
    }
}

#[test]
fn small_copies_are_set_up_and_a_missing_program_is_said() {
    let details = ["Fit into", "Encode on", "Original"];
    let mut panel = panel(info(true));
    assert!(!texts(&panel).iter().any(|text| details.contains(&text.as_str())));
    panel.config.compress = true;
    panel.rebuild();
    assert!(details.iter().all(|row| texts(&panel).iter().any(|text| text == row)));
    panel.set_daemon(Daemon::Running(Info { compress: false, ..info(true) }));
    let texts = texts(&panel);
    assert!(texts.iter().any(|text| text == COMPRESS_MISSING) && !texts.iter().any(|text| details.contains(&text.as_str())), "{texts:?}");
}

#[test]
fn no_text_names_what_only_linux_has() {
    for panel in panels() {
        for text in texts(&panel) {
            let lower = text.to_lowercase();
            assert!(!["daemon", "hyprland", "sway", "nvr", "--always"].iter().any(|word| lower.contains(word)), "{text}");
        }
    }
}

#[test]
fn everything_stays_inside_the_panel() {
    for panel in panels() {
        for (control, rect) in &panel.scene.hits {
            assert!(rect.x >= PAD - 0.5 && rect.right() <= WIDTH - PAD + 0.5 && rect.bottom() <= panel.scene.height, "{control:?} at {rect:?}");
        }
        for item in &panel.scene.items {
            if let Item::Text { face, size, x, text, .. } = item {
                assert!(x + panel.fonts.width(*face, *size, text) <= WIDTH - PAD + 0.5, "{text}");
            }
        }
    }
}

#[test]
fn tab_stops_only_at_what_is_shown() {
    for mut panel in panels() {
        panel.capture = None;
        for _ in 0..STOPS.len() {
            panel.input(Input::Key(KeyPress { key: Key::Tab, mods: Mods::default(), name: "Tab".to_string() }));
            let stop = panel.focus.unwrap();
            assert!(panel.scene.stop(stop).is_some(), "{stop:?} is not shown");
        }
    }
}

#[test]
fn a_taken_key_is_a_problem_and_a_free_one_is_not() {
    let panel = panel(info(false));
    assert_eq!(panel.key_note(Action::Save), Some(("Registered with Windows".to_string(), false)));
    assert_eq!(panel.key_note(Action::Overlay), Some(("CTRL+F9 is used by another program".to_string(), true)));
}

/// Writes the pictures to look at into the folder `RENVER_SHOTS`, if it is set.
#[test]
fn the_panel_is_drawn_over_a_dimmed_game() {
    for (index, mut panel) in panels().into_iter().enumerate() {
        let (width, height) = (1920, 1080);
        let mut pixels = vec![0u32; width * height];
        assert_eq!(panel.paint(&mut Frame { pixels: &mut pixels, width, height, scale: 1.0 }), None);
        assert_eq!(pixels[5 * width + 5], 0x9903_0303, "the game is dimmed, not hidden");
        assert_eq!(pixels[height / 2 * width + width / 2] >> 24, 0xff);
        if let Some(dir) = std::env::var_os("RENVER_SHOTS") {
            let rgb = pixels.iter().flat_map(|pixel| [(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8]);
            let file: Vec<u8> = format!("P6 {width} {height} 255\n").into_bytes().into_iter().chain(rgb).collect();
            std::fs::write(std::path::Path::new(&dir).join(format!("panel-{index}.ppm")), file).unwrap();
        }
    }
}

#[test]
fn the_input_overlay_is_offered_and_says_what_is_wrong() {
    let mut panel = panel(Info { input_problem: Some("cannot read the keys".to_string()), ..info(true) });
    let has = |panel: &Panel, wanted: &str| texts(panel).iter().any(|text| text == wanted);
    assert!(!panel.config.input_overlay && !has(&panel, "Overlay theme") && !has(&panel, "Cannot read the keys"));
    panel.config.input_overlay = true;
    panel.rebuild();
    assert!(has(&panel, "Overlay theme") && has(&panel, "Cannot read the keys"), "{:?}", texts(&panel));
    // The middle of the small screen.
    let screen = panel.scene.stop(Stop::Position).unwrap();
    assert!(panel.set_position_at(screen.x + screen.w / 2.0, screen.y + screen.h / 2.0));
    assert_eq!(panel.config.input_overlay_position, [50, 50]);
}

/// As `info`, with what else the overlay always says on Windows, and a
/// window in front that could be picked.
fn running(recording: bool) -> Daemon {
    Daemon::Running(Info { film: Some(None), voice: true, window: Some((7, "Paint".to_string())), remembered: Some(false), ..info(recording) })
}

fn hit_of(panel: &Panel, control: Control) -> Rect {
    panel.scene.hits.iter().find(|(other, _)| *other == control).unwrap_or_else(|| panic!("{control:?} is not shown")).1
}

fn click(panel: &mut Panel, control: Control) {
    let rect = hit_of(panel, control);
    let (fit, origin) = panel.placement();
    let (x, y) = (origin.0 + (rect.x + rect.w / 2.0) * fit, origin.1 + rect.middle() * fit);
    panel.input(Input::Press { x, y });
    panel.input(Input::Release { x, y });
}

fn painted(panel: &mut Panel, scale: f32) -> (usize, usize, Vec<u32>, Option<Damage>) {
    let (width, height) = ((panel.surface.0 * scale) as usize, (panel.surface.1 * scale) as usize);
    let mut pixels = vec![0u32; width * height];
    let damage = panel.paint(&mut Frame { pixels: &mut pixels, width, height, scale });
    (width, height, pixels, damage)
}

/// The colours of a painted frame over a stand-in for a game: a slow
/// gradient, seen through what the panel leaves.
fn over_game(width: usize, height: usize, pixels: &[u32]) -> impl Iterator<Item = [u8; 3]> {
    pixels.iter().enumerate().map(move |(index, pixel)| {
        let (x, y) = (index % width, index / width);
        let game = [90 + 120 * x / width, 110 + 60 * y / height, 150 - 70 * x / width];
        let rest = 255 - (pixel >> 24) as usize;
        std::array::from_fn(|at| ((pixel >> [16, 8, 0][at] & 0xff) as usize + game[at] * rest / 255) as u8)
    })
}

/// A number for a frame: FNV-1a over the bytes of its pixels.
fn print_of(pixels: &[u32]) -> u64 {
    pixels.iter().flat_map(|pixel| pixel.to_le_bytes()).fold(0xcbf2_9ce4_8422_2325, |print, byte| (print ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3))
}

/// A round icon button will stand in the top row, left of "More options".
/// Its place, a little grown, is painted black and so left out of the print.
/// Returns what was painted there.
fn black_out_icon(panel: &Panel, scale: f32, width: usize, pixels: &mut [u32]) -> Vec<u32> {
    let more = hit_of(panel, Control::More);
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

/// Panels in the states whose pictures are held, over `daemon`, which says
/// whether it records.
fn walks(daemon: fn(bool) -> Daemon) -> Vec<(&'static str, Panel)> {
    let over = |daemon: Daemon| {
        let mut panel = Panel::new(Config::default());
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
        info.displays = [("HDMI-A-3", "LC27G5xT"), ("eDP-1", "Built-in screen")].map(|(name, label)| Display { name: name.to_string(), label: label.to_string() }).to_vec();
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

/// The print of each walk at a scale of 1.0 and of 1.5.
const PRINTS: [(&str, u64, u64); 13] = [
    ("recording", 0xd941_7be7_9bad_deb6, 0xeae9_5122_b71f_ebb9),
    ("idle", 0x6322_9a2a_2375_d516, 0x158c_47c2_78f2_5402),
    ("no daemon", 0x0728_3a6c_ff2d_521f, 0xf845_7f21_2b6d_0761),
    ("old daemon", 0xb841_7dc2_d5ef_9d52, 0x821c_7152_4181_08ac),
    ("more", 0x319a_6230_82fb_7509, 0xfa20_6e4a_c9fd_7315),
    ("more old daemon", 0x3710_86a5_eb86_c140, 0xeccb_ca36_33ab_4bcb),
    ("staged", 0xa4d4_b55c_f208_9b3d, 0x983e_b9c2_41d4_a9fd),
    ("copies", 0x0933_ee8b_45d6_398d, 0xc96b_8075_1b91_f9c4),
    ("key waits", 0x31fd_2f6f_d932_18a3, 0x838f_8990_0ff1_81b1),
    ("phrase", 0xca74_5d89_147e_952a, 0x119a_d4e6_7cd0_b6e4),
    ("compress", 0xa7d5_14f7_b105_9f1a, 0x6327_4298_114e_6f3d),
    ("film", 0xc7f8_9ec6_be04_701f, 0x01ee_dcca_daa3_9d70),
    ("displays", 0x8003_ae3f_edc4_e40c, 0xc75f_3d47_cb33_c93f),
];

#[test]
fn the_english_panel_is_painted_as_before() {
    let print = |name: &str, panel: &mut Panel, scale: f32| {
        let (width, _, mut pixels, _) = painted(panel, scale);
        let covered = black_out_icon(panel, scale, width, &mut pixels);
        assert!(covered.windows(2).all(|pair| pair[0] == pair[1]), "{name}: something is drawn where the icon will stand, at {scale}");
        print_of(&pixels)
    };
    let found: Vec<(&str, u64, u64)> = walks(running).into_iter().map(|(name, mut panel)| (name, print(name, &mut panel, 1.0), print(name, &mut panel, 1.5))).collect();
    assert_eq!(found, PRINTS, "{found:#x?}");
}

/// Writes every walk as a PNG picture into the folder named by
/// `RENVER_PICTURES`.
#[test]
#[ignore = "writes pictures"]
fn pictures() {
    let Some(folder) = std::env::var_os("RENVER_PICTURES") else { return };
    std::fs::create_dir_all(&folder).unwrap();
    for (name, mut panel) in walks(running) {
        let (width, height, pixels, _) = painted(&mut panel, 1.0);
        let pixels = over_game(width, height, &pixels).flat_map(|[red, green, blue]| [red, green, blue, 255]).collect();
        let picture = crate::png::Picture { width, height, stride: width * 4, order: crate::png::Order::Rgba, pixels };
        crate::png::write(&picture, &std::path::Path::new(&folder).join(format!("en-{name}.png"))).unwrap();
    }
}
