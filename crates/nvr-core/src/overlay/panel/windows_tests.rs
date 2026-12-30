//! What the shared panel shows on Windows. The Linux version tests the rest.

use super::test_support::*;
use super::*;

const COMPRESS_MISSING: &str = "ffmpeg.exe or ffprobe.exe is missing";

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
        language: true,
        ..Info::default()
    }
}

fn panel(info: Info) -> Panel {
    let mut panel = Panel::new(Config::default());
    panel.resize(1920.0, 1080.0);
    panel.set_daemon(Daemon::Running(info));
    panel
}

/// A panel whose words come from `texts`.
fn panel_in(texts: &'static Texts) -> Panel {
    speaking(panel(info(true)), texts)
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

#[test]
fn every_row_is_there() {
    for panel in panels() {
        let texts = texts(&panel);
        for row in ["Record", "Buffer length", "Frame rate", "Bitrate", "Codec", "Audio tracks", "Save clip key", "Panel key", "This window", "Auto-compress", "Save clip", "Input overlay", "Short clip", "Medium clip", "Screenshot", "Short / medium", "After a clip"] {
            assert!(texts.iter().any(|text| text == row), "{row}: {texts:?}");
        }
        assert!(Track::ALL.iter().all(|track| texts.iter().any(|text| text == track_label(Texts::of(Lang::En), *track))), "{texts:?}");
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

#[test]
fn the_codes_say_in_english_what_the_lines_say() {
    let registered = || Some(KeyState::Registered);
    let key_states = [registered(), Some(KeyState::Used), registered(), Some(KeyState::Unset), Some(KeyState::Unset), registered()];
    let recording = Status::Recording { output: None, size: (1920, 1080), fps: 60, codec: None, of: 60, mib: None };
    let states = [
        (info(true).status, recording),
        (info(false).status, Status::Idle),
        ("Starting".to_string(), Status::Starting),
        ("the recording starts".to_string(), Status::Begins),
        ("Cannot record: no card".to_string(), Status::Cannot("no card".to_string())),
    ];
    for (status, state) in states {
        let lines = Info { status, ..info(matches!(state, Status::Recording { .. })) };
        let codes = Info { state: Some(state), key_states: key_states.clone(), ..lines.clone() };
        assert_eq!(texts(&panel(lines)), texts(&panel(codes)));
    }
}

#[test]
fn with_codes_nothing_of_the_daemon_is_left_in_english() {
    check_words_of_codes(coded);
}

#[test]
fn a_line_without_a_code_stays_as_the_daemon_says_it() {
    check_lines_without_codes(panel_in, coded);
}

#[test]
fn a_note_about_a_key_takes_no_more_lines_than_in_english() {
    check_key_notes_take_no_more_lines();
}

#[test]
fn a_note_after_an_action_loses_at_most_the_end_of_its_path() {
    check_notes_of_actions_lose_no_words(panel_in, quiet);
}

#[test]
fn a_note_that_fits_is_broken_only_at_its_spaces() {
    check_notes_that_fit_are_broken_as_any_text(panel_in, quiet);
}

#[test]
fn a_path_goes_on_at_the_right_edge_of_the_turned_panel() {
    check_a_path_on_two_lines_of_the_turned_panel(panel_in, quiet);
}

#[test]
fn a_refused_take_is_said_in_the_language() {
    check_a_refused_take_is_said_in_the_language(panel_in, quiet);
}

#[test]
fn a_refused_take_takes_no_more_lines_than_in_english() {
    check_refused_takes_take_no_more_lines(panel_in, quiet);
}

#[test]
fn the_two_names_of_the_daemon_are_said_in_the_language() {
    check_the_two_names_of_the_daemon(panel_in, quiet);
}

#[test]
fn a_short_note_about_a_key_leaves_the_panel_as_tall() {
    check_a_short_note_leaves_the_panel_as_tall(panel_in, quiet);
}

#[test]
fn what_the_daemon_wrote_reads_from_the_left_in_every_line() {
    check_values_read_from_the_left_in_every_line();
}

#[test]
fn a_note_that_is_known_is_said_in_the_language() {
    check_a_known_note_is_said_in_the_language(panel_in);
}

#[test]
fn a_note_that_is_not_known_stays_as_it_is() {
    check_an_unknown_note_stays_as_it_is(panel_in);
}

#[test]
fn an_english_note_is_the_line_that_came() {
    check_an_english_note_is_the_line_that_came(panel_in);
}

#[test]
fn a_note_on_the_panel_follows_a_change_of_language() {
    check_a_note_follows_the_language(running(true));
}

#[test]
fn an_entry_keeps_its_first_letter() {
    check_an_entry_keeps_its_first_letter(panel_in, coded);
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

/// As `running`, with no word that the panel does not say itself.
fn quiet(recording: bool) -> Daemon {
    let Daemon::Running(info) = running(recording) else { unreachable!() };
    without_words(info)
}

/// As `quiet`, with the English lines of `running` and the codes beside them.
fn coded(recording: bool) -> Daemon {
    let (Daemon::Running(info), Daemon::Running(said)) = (quiet(recording), running(recording)) else { unreachable!() };
    with_codes(info, &said.status, Status::Recording { output: None, size: (1920, 1080), fps: 60, codec: None, of: 60, mib: None })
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
    check_prints(walks(Texts::of(Lang::En), &Config::default(), running), &PRINTS);
}

/// The print of the two pages with the icon for the languages.
const ICON_PRINTS: [(&str, u64, u64); 2] = [("recording", 0x9f69_278e_71c0_9ecb, 0xead9_248b_21eb_47c3), ("more", 0x1a25_c7bd_cc2e_5ffc, 0x0686_0c40_cdf2_1a94)];

#[test]
fn the_icon_is_painted_as_agreed() {
    check_icon_prints(walks(Texts::of(Lang::En), &Config::default(), running), &ICON_PRINTS);
}

#[test]
fn nothing_in_the_panel_is_written_in_code() {
    check_words_of_walks(quiet);
}

#[test]
fn nothing_that_the_panel_shows_at_times_is_written_in_code() {
    check_words_beside_walks(panel_in, quiet);
}

#[test]
fn choosing_a_language_changes_the_words_and_writes_the_key() {
    check_choosing_a_language(running(true));
}

#[test]
fn the_list_names_the_system_and_every_language() {
    check_the_entries_of_the_list(running(true));
}

#[test]
fn an_older_daemon_gets_no_language_key() {
    check_an_older_daemon_and_the_language(running(true));
}

#[test]
fn nothing_opens_before_the_daemon_answers() {
    check_no_list_before_the_daemon_answers(running(true));
}

#[test]
fn changing_the_language_keeps_what_waits() {
    check_the_language_keeps_what_waits(running(true));
}

#[test]
fn the_icon_is_on_both_pages() {
    check_the_icon_is_on_both_pages(running(true));
}

#[test]
fn the_list_stays_inside_the_panel() {
    check_the_list_stays_inside_the_panel(running(true));
}

#[test]
fn a_press_beside_the_list_closes_it() {
    check_a_press_beside_the_list(running(true));
}

#[test]
fn with_no_daemon_a_language_can_be_chosen() {
    check_a_language_with_no_daemon();
}

#[test]
fn opening_the_list_ends_the_wait_for_a_key() {
    check_the_list_ends_the_wait_for_a_key(running(true));
}

#[test]
fn the_list_does_not_stop_a_phrase_that_is_recorded() {
    check_the_list_leaves_the_phrase(running(true));
}

#[test]
fn enter_on_the_icon_opens_the_list_and_down_chooses_the_next() {
    check_the_keyboard_in_the_list_of_languages(running(true));
}

#[test]
fn only_one_list_is_open_at_a_time() {
    check_only_one_list_is_open(running(true));
}

#[test]
fn every_language_fits() {
    check_every_language_fits(&Config::default(), panel_in, quiet);
}

#[test]
fn the_label_column_follows_the_language() {
    check_the_label_column_follows_the_language(quiet);
}

#[test]
fn a_long_word_widens_the_close_button_to_the_left() {
    check_a_long_word_widens_the_close_button(quiet);
}

#[test]
fn a_long_word_widens_the_save_button() {
    check_a_long_word_widens_the_save_button(quiet);
}

#[test]
fn a_long_value_between_its_buttons_is_set_smaller() {
    check_a_long_value_between_its_buttons_is_set_smaller(panel_in);
}

#[test]
fn english_keeps_the_size_of_every_value_between_its_buttons() {
    check_english_keeps_the_size_of_every_value_between_its_buttons(panel_in);
}

#[test]
fn every_value_keeps_its_distance_from_its_buttons() {
    check_every_value_keeps_its_distance_from_its_buttons(panel_in);
}

#[test]
fn the_button_of_a_key_is_as_wide_in_every_language() {
    check_a_key_is_as_wide_in_every_language(quiet);
}

#[test]
fn a_label_of_a_key_that_is_too_long_is_found() {
    check_a_long_label_of_a_key_is_found(quiet);
}

#[test]
fn a_long_key_is_whole_in_every_language() {
    check_long_keys_are_whole(panel_in, quiet);
}

#[test]
fn every_pair_of_buttons_for_a_window_is_judged() {
    check_every_pair_of_buttons_is_judged(&Config::default(), panel_in, quiet);
}

#[test]
fn the_page_with_everything_on_is_judged() {
    check_the_tallest_page_is_judged(&Config::default(), panel_in, quiet);
}

#[test]
fn a_warning_is_judged_with_the_widest_length() {
    check_the_widest_length_is_judged(&Config::default(), panel_in, quiet);
}

#[test]
fn a_note_is_judged_beside_the_wider_button() {
    check_notes_are_judged_beside_the_wider_button(&Config::default(), panel_in, quiet);
}

#[test]
fn a_panel_without_its_lines_is_a_fault() {
    check_missing_lines_are_a_fault(quiet);
}

#[test]
fn a_label_too_long_for_its_column_is_found_and_fits_a_wider_one() {
    check_a_label_that_is_too_long_is_found(quiet);
}

#[test]
fn a_text_that_is_cut_is_found() {
    check_a_text_that_is_cut_is_found(quiet);
}

#[test]
fn a_text_is_found_over_its_lines() {
    check_a_text_is_found_over_its_lines();
}

#[test]
fn dots_after_wide_lines_are_judged() {
    check_dots_after_wide_lines_are_judged();
}

#[test]
fn a_button_that_runs_into_its_neighbour_is_found() {
    check_a_button_that_meets_another_is_found(quiet);
}

#[test]
fn a_panel_that_grows_taller_is_found() {
    check_a_taller_panel_is_found(quiet);
}

#[test]
fn only_the_names_of_the_daemon_may_be_cut() {
    check_only_a_name_may_be_cut(quiet);
}

#[test]
fn a_name_that_no_font_has_still_fits() {
    check_a_name_without_glyphs_fits(quiet);
}

#[test]
fn a_change_of_language_reads_no_font_again() {
    check_a_change_of_language_reads_no_font_again(quiet);
}

#[test]
fn the_list_of_languages_reads_its_fonts_at_once() {
    check_the_list_of_languages_reads_its_fonts_at_once(quiet(true));
}

#[test]
fn nothing_waits_for_the_fonts_before_the_first_picture() {
    check_nothing_waits_for_the_fonts_before_the_first_picture(quiet(true));
}

#[test]
fn a_line_is_drawn_in_the_order_of_the_whole_text() {
    check_a_line_is_drawn_in_the_order_of_the_whole_text(quiet(true));
}

#[test]
fn a_name_that_is_cut_keeps_its_fonts() {
    check_a_name_that_is_cut_keeps_its_fonts(quiet(true));
}

#[test]
fn the_panel_from_the_right_is_the_panel_turned_round() {
    check_the_turned_panel(&Config::default(), quiet);
}

#[test]
fn a_click_on_a_turned_control_does_what_it_did() {
    check_a_click_on_a_turned_control(panel_in);
}

#[test]
fn the_slider_runs_from_the_right() {
    check_the_slider_from_the_right(panel_in);
}

#[test]
fn a_movement_that_changes_nothing_builds_nothing() {
    check_a_movement_that_changes_nothing_builds_nothing(panel_in);
}

#[test]
fn the_scene_follows_the_pointer() {
    check_the_scene_follows_the_pointer(panel_in);
}

#[test]
fn the_arrows_go_where_they_point_in_a_panel_from_the_right() {
    check_the_arrows_from_the_right(panel_in);
}

#[test]
fn the_arrows_go_where_they_point_on_a_row_of_colours_that_is_not_turned() {
    check_the_arrows_on_a_row_of_colours(panel_in);
}

#[test]
fn left_and_right_go_on_in_the_list_of_languages_when_the_panel_is_turned() {
    check_left_and_right_in_the_list_of_languages(running(true));
}

#[test]
fn left_and_right_go_the_same_way_in_the_list_of_displays_of_a_turned_panel() {
    check_left_and_right_in_the_list_of_displays(panel_in, quiet);
}

#[test]
fn the_sample_keys_and_the_small_screen_keep_their_inside() {
    check_what_keeps_its_inside(panel_in);
}

#[test]
fn the_name_stays_after_the_horse_in_the_turned_panel() {
    check_the_name_stays_after_the_horse(panel_in);
}

#[test]
fn a_label_ends_where_it_began() {
    check_a_label_ends_where_it_began(quiet);
}

#[test]
fn the_lines_of_a_turned_text_end_together() {
    check_the_lines_of_a_turned_text_end_together(panel_in);
}

#[test]
fn a_latin_game_name_and_a_path_fit_in_the_turned_panel() {
    check_names_and_paths_in_the_turned_panel(panel_in, quiet);
}

#[test]
fn a_long_name_is_cut_with_dots_in_the_turned_panel() {
    check_a_long_name_in_the_turned_panel(panel_in, quiet);
}

#[test]
fn the_list_of_languages_opens_inside_the_turned_panel() {
    check_the_list_of_languages_in_the_turned_panel(panel_in);
}

#[test]
fn the_letters_follow_the_language() {
    check_the_letters_follow_the_language(quiet);
}

#[test]
fn what_only_some_states_show_is_judged_too() {
    check_a_state_beside_the_walks_is_judged(&Config::default(), panel_in, quiet);
}

#[test]
fn a_character_without_a_glyph_is_named() {
    check_a_character_without_a_glyph_is_named();
}

#[test]
fn every_character_of_every_language_has_a_glyph() {
    check_every_character_has_a_glyph();
}

#[test]
fn the_pictures_are_named_by_language_and_walk() {
    check_the_pictures_are_named(|texts| walks(texts, &Config::default(), running));
}

#[test]
fn the_state_pictures_show_what_the_walks_do_not() {
    check_the_state_pictures(|texts| walks(texts, &Config::default(), running), panel_in, quiet);
}

/// Writes the pictures of the walks and of the states beside them in every
/// language, to look at them.
/// `RENVER_PICTURES_OF` with the code of a language writes that one only.
#[test]
#[ignore = "writes pictures"]
fn pictures() {
    let Some(folder) = std::env::var_os("RENVER_PICTURES") else { return };
    let only = std::env::var_os("RENVER_PICTURES_OF").map(|code| code.to_string_lossy().into_owned());
    write_pictures(std::path::Path::new(&folder), only.as_deref(), |texts| walks(texts, &Config::default(), running)).unwrap_or_else(|why| panic!("{why}"));
    write_state_pictures(std::path::Path::new(&folder), only.as_deref(), |texts| walks(texts, &Config::default(), running), panel_in, quiet).unwrap_or_else(|why| panic!("{why}"));
}
