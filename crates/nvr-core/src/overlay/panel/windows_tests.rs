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
