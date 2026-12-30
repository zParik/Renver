//! What the tests of both versions need to hold the panel to how it is painted.

use super::super::canvas::{Family, may_end_a_line, may_part, steers};
use super::*;
use crate::said::tests::samples;
use crate::said::{Original, Rest};
use crate::voice::EVEN;
use std::collections::HashSet;
use std::ops::Range;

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
    panel.speak(texts);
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

/// Paints the place of the icon for the languages black, a little grown. The
/// prints of the walks are from before it, and so leave it out.
fn black_out_icon(panel: &Panel, scale: f32, width: usize, pixels: &mut [u32]) {
    let more = panel.scene.hit_of(Control::More).unwrap();
    let (left, top) = (more.x - 10.0 - CONTROL - 4.0, more.y - 4.0);
    let (fit, origin) = panel.placement();
    let across = |x: f32| (origin.0 + x * fit) * scale;
    let down = |y: f32| (origin.1 + y * fit) * scale;
    let columns = across(left).floor() as usize..across(left + CONTROL + 8.0).ceil() as usize;
    for y in down(top).floor() as usize..down(top + CONTROL + 8.0).ceil() as usize {
        pixels[y * width..][columns.clone()].fill(0xff00_0000);
    }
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
        ("languages", pressed(over(daemon(true)), Control::Languages)),
    ]
}

/// The print of each walk at a scale of 1.0 and of 1.5, as `print` makes it.
fn prints_of(walks: Vec<(&'static str, Panel)>, print: impl Fn(&mut Panel, f32) -> u64) -> Vec<(&'static str, u64, u64)> {
    walks.into_iter().map(|(name, mut panel)| (name, print(&mut panel, 1.0), print(&mut panel, 1.5))).collect()
}

/// Holds each walk at a scale of 1.0 and of 1.5 to its print in `prints`, but
/// for the icon for the languages and its list.
pub(super) fn check_prints(mut walks: Vec<(&'static str, Panel)>, prints: &[(&str, u64, u64)]) {
    walks.retain(|(name, _)| *name != "languages");
    let found = prints_of(walks, |panel, scale| {
        let (width, _, mut pixels, _) = painted(panel, scale);
        black_out_icon(panel, scale, width, &mut pixels);
        print_of(&pixels)
    });
    assert_eq!(found, prints, "{found:#x?}");
}

/// Holds the walks that `prints` names to their prints with the icon.
pub(super) fn check_icon_prints(mut walks: Vec<(&'static str, Panel)>, prints: &[(&str, u64, u64)]) {
    walks.retain(|(name, _)| prints.iter().any(|(held, ..)| held == name));
    let found = prints_of(walks, |panel, scale| print_of(&painted(panel, scale).2));
    assert_eq!(found, prints, "{found:#x?}");
}

/// True when `text` holds a letter that no entry of the pseudo language can have put there.
/// The open list of languages names each one in its own words: `own_names`.
fn written_in_code(text: &str, own_names: bool) -> bool {
    // The keys of the sample carry their letters in every language.
    if ["Q", "W", "E"].contains(&text) {
        return false;
    }
    let same = WIDEST_KEYS.into_iter().chain(["Renver", "H.264", "HEVC", "AV1", "CPU", "GPU", "Discord", "CTRL", "ALT", "SUPER", "SHIFT", "F1", "F2", "F3", "F4", "F5", "F6"]);
    let said = CODECS.into_iter().chain([LONG_OUTPUT, LONG_DESKTOP, "bindsym", "exec", "nvr", "save-medium", "Ctrl", "Mod1", "Shift", "Mod4"]);
    // A long name or path stands on two lines, so each part is by itself.
    let said = said.chain([LONG_PATH, LONG_COPY, ONE_WORD, LONG_FILE, LONG_NAME].into_iter().flat_map(|name| name.split([' ', '/', '\\'])));
    let names = said.chain(Lang::ALL.iter().filter(|_| own_names).map(|lang| lang.own_name()));
    let rest = same.chain(names).fold(text.to_string(), |rest, same| rest.replace(same, ""));
    rest.chars().any(|character| character.is_alphabetic() && !matches!(character, 'x' | 'X'))
}

/// Settings with keys and colours that are named without a letter, but for the
/// names that stay the same in every language.
fn quiet_config() -> Config {
    Config {
        save_key: "ALT+1".to_string(),
        overlay_key: "ALT+2".to_string(),
        record_key: "ALT+3".to_string(),
        screenshot_key: "ALT+4".to_string(),
        input_overlay_color_held: Color(0x111111),
        input_overlay_color_held_letter: Color(0x222222),
        input_overlay_color_idle: Color(0x333333),
        input_overlay_color_letter: Color(0x444444),
        input_overlay_color_mouse: Color(0x555555),
        ..Config::default()
    }
}

/// `info` as a daemon says it that adds no word of its own: no status, no key
/// that is set, and digits for every name.
pub(super) fn without_words(info: Info) -> Daemon {
    let name = || "1234".to_string();
    let displays = ["1234", "5678"].map(|name| Display { name: name.to_string(), label: name.to_string() });
    Daemon::Running(Info { game: name(), status: String::new(), keys: std::array::from_fn(|_| "1234: not set".to_string()), window: Some((7, name())), displays: displays.to_vec(), ..info })
}

/// Holds the panel in every walk to words that come from the file. `quiet` is a
/// daemon that adds none of its own.
pub(super) fn check_words_of_walks(quiet: fn(bool) -> Daemon) {
    for (name, panel) in walks(Texts::pseudo(), &quiet_config(), quiet) {
        for text in texts(&panel) {
            assert!(!written_in_code(&text, name == "languages"), "{name}: {text:?}");
        }
    }
}

/// Each state of a key, as the line of a daemon and as its code, with digits for
/// every name.
fn key_states() -> [(&'static str, KeyState); 7] {
    let named = |text: &str| text.to_string();
    [
        ("1 key: not set", KeyState::Unset),
        ("1 key ALT+2: registered with 1234", KeyState::Registered),
        ("1 key ALT+3: not registered, your 1234 config already binds ALT+3", KeyState::Taken(named("1234"))),
        ("1 key ALT+4: not registered, 1234 answered: 56 78", KeyState::Refused(named("1234"), named("56 78"))),
        ("1 key ALT+5: not registered, add to your Sway config: 12+34 56", KeyState::Sway(named("12+34 56"))),
        ("1 key ALT+6: not registered, bind ALT+6 to this command in your desktop's shortcut settings: 12 34", KeyState::Manual(named("12 34"))),
        ("1 key ALT+7: used by another program", KeyState::Used),
    ]
}

/// `info` as a daemon says it that sends the codes beside its English lines. It
/// records as `recording` says, for which `line` is the status in English, or it
/// is idle. Each key is in a state of its own, and the last state is on none.
pub(super) fn with_codes(info: Info, line: &str, recording: Status) -> Daemon {
    let (status, state, buffered) = if info.recording { (line, recording, Some(42)) } else { ("not recording, no game is running", Status::Idle, None) };
    let states = key_states();
    let keys = std::array::from_fn(|key| states[key].0.to_string());
    let key_states = std::array::from_fn(|key| Some(states[key].1.clone()));
    Daemon::Running(Info { status: status.to_string(), state: Some(state), buffered, keys, key_states, ..info })
}

/// `daemon` with the state on the save key that is on no key in `with_codes`.
fn with_the_last_state(daemon: Daemon) -> Daemon {
    let Daemon::Running(mut info) = daemon else { return daemon };
    let [.., (line, state)] = key_states();
    (info.keys[0], info.key_states[0]) = (line.to_string(), Some(state));
    Daemon::Running(info)
}

/// Holds the panel in every walk to words that come from the file, over a daemon
/// that says everything in English and in codes.
pub(super) fn check_words_of_codes(coded: fn(bool) -> Daemon) {
    for last in [false, true] {
        for (name, mut panel) in walks(Texts::pseudo(), &quiet_config(), coded) {
            if last && matches!(&panel.daemon, Daemon::Running(info) if info.state.is_some()) {
                panel.set_daemon(with_the_last_state(panel.daemon.clone()));
            }
            for text in texts(&panel) {
                assert!(!written_in_code(&text, name == "languages"), "{name}: {text:?}");
            }
        }
    }
}

/// The lines of a daemon from before the codes stay whole, in any language.
pub(super) fn check_lines_without_codes(panel_in: fn(&'static Texts) -> Panel, coded: fn(bool) -> Daemon) {
    let shown = |texts: &'static Texts, codes: bool| {
        let Daemon::Running(info) = with_the_last_state(coded(false)) else { unreachable!() };
        let mut panel = panel_in(texts);
        panel.set_daemon(Daemon::Running(if codes { info } else { Info { state: None, key_states: Default::default(), ..info } }));
        (panel.status().2, Action::ALL.map(|action| panel.key_note(action).filter(|(_, problem)| *problem)))
    };
    let (english, german) = (Texts::of(Lang::En), Texts::of(Lang::De));
    assert_eq!(shown(german, false), shown(english, false));
    assert_eq!(shown(english, true), shown(english, false));
    let (said, translated) = (shown(english, true), shown(german, true));
    assert_ne!(said.0, translated.0);
    for (english, german) in said.1.iter().zip(&translated.1).filter(|(english, _)| english.is_some()) {
        assert!(german.is_some() && english != german, "{english:?}");
    }
}

/// Every key that Windows can register, by the names in `keys.rs`: the letters,
/// the digits, F1 to F24 and those with a name.
const COMMON_KEYS: &str = "a b c d e f g h i j k l m n o p q r s t u v w x y z 0 1 2 3 4 5 6 7 8 9 \
    F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12 F13 F14 F15 F16 F17 F18 F19 F20 F21 F22 F23 F24 \
    space Return Tab Escape BackSpace Insert Delete Home End Prior Next Left Up Right Down Print Pause Scroll_Lock \
    minus equal bracketleft bracketright backslash semicolon apostrophe grave comma period slash \
    XF86AudioPlay XF86AudioStop XF86AudioPrev XF86AudioNext XF86AudioMute XF86AudioLowerVolume XF86AudioRaiseVolume";

/// The keys `name` with each set of modifiers.
fn with_all_mods(name: &str) -> impl Iterator<Item = Combo> {
    let mods = (0..16).map(|held| Mods { ctrl: held & 1 != 0, alt: held & 2 != 0, shift: held & 4 != 0, logo: held & 8 != 0 });
    mods.filter_map(move |mods| Combo::new(mods, name).ok())
}

/// What a daemon can say about the keys `combo`: that each desktop has them
/// taken, the line for Sway and the command for each action, and reasons to
/// refuse them. The reasons are those that Renver writes itself, with the
/// longest file and the longest error of the system that are likely, and one of
/// `gsettings`. Others are free text from a desktop.
fn all_problems_of(combo: &Combo) -> Vec<KeyState> {
    let named = |text: &str| text.to_string();
    let key = combo.key();
    let refused = [
        ("Hyprland", named("the bind is missing from its bind list")),
        ("Hyprland", named("its bind list is unreadable: expected value at line 1 column 1")),
        ("GNOME", named("cannot run gsettings: No such file or directory (os error 2)")),
        ("GNOME", named("No such schema “org.gnome.settings-daemon.plugins.media-keys”")),
        ("Cinnamon", named("cannot run gsettings: No such file or directory (os error 2)")),
        ("KDE", named("it did not take the key")),
        ("KDE", format!("KDE has no key {key}")),
        ("KDE", format!("no SHIFT together with {key}")),
        ("KDE", named("cannot run busctl: No such file or directory (os error 2)")),
        ("KDE", named("cannot write renver-save-medium.desktop: No such file or directory (os error 2)")),
    ];
    let taken = ["Hyprland", "GNOME", "Cinnamon", "KDE"].map(|desktop| KeyState::Taken(named(desktop)));
    let commands = Action::ALL.map(|action| format!("nvr {}", action.subcommand()));
    let to_do = commands.into_iter().flat_map(|command| [KeyState::Sway(format!("bindsym {} exec {command}", combo.sway())), KeyState::Manual(command)]);
    taken.into_iter().chain(refused.map(|(desktop, reason)| KeyState::Refused(named(desktop), reason))).chain(to_do).collect()
}

/// The panel is as tall as the English one while something is wrong with a key,
/// so no language may need a line more for that. This goes through every key of
/// `COMMON_KEYS` and `WIDEST_KEYS` with every set of modifiers, and for each
/// through `all_problems_of`. `Used` comes only from Windows, so it is held to
/// the keys that Windows has. Linux knows more names of keys than these, and a
/// desktop can give a reason that is not here: neither is held to anything.
pub(super) fn check_key_notes_take_no_more_lines() {
    #[cfg(windows)]
    for name in (0..=255).filter_map(Combo::name_of) {
        assert!(COMMON_KEYS.split_whitespace().any(|key| key == name), "{name}");
    }
    let common: Vec<Combo> = COMMON_KEYS.split_whitespace().flat_map(with_all_mods).collect();
    let used = common.iter().map(|combo| (combo.to_string(), KeyState::Used));
    let widest = WIDEST_KEYS.into_iter().flat_map(with_all_mods).collect::<Vec<_>>();
    let others = common.iter().chain(&widest).flat_map(|combo| all_problems_of(combo).into_iter().map(|state| (combo.to_string(), state)));
    let states: Vec<(String, KeyState)> = used.chain(others).collect();
    let look = |states: &[(String, KeyState)]| -> Vec<String> {
        let lines = |lang: Lang| -> Vec<usize> {
            let (fonts, texts) = (Fonts::for_lang(lang), Texts::of(lang));
            states.iter().map(|(combo, state)| fonts.wrap(Face::Regular, 13.0, &state.problem(texts, combo).unwrap(), SIDE, 9).len()).collect()
        };
        let english = lines(Lang::En);
        assert!(english.iter().all(|lines| *lines <= 3), "a note has no more lines");
        let longer = |lang: &Lang| lines(*lang).into_iter().zip(&english).zip(states).filter(|((theirs, english), _)| theirs > english).map(|(_, state)| format!("{} {state:?}", lang.code())).collect::<Vec<_>>();
        Lang::ALL.iter().flat_map(longer).collect()
    };
    // Arabic is slow to measure, so every processor takes a part.
    let part = states.len().div_ceil(std::thread::available_parallelism().map_or(4, usize::from));
    let longer: Vec<String> = std::thread::scope(|scope| {
        let looks: Vec<_> = states.chunks(part).map(|states| scope.spawn(move || look(states))).collect();
        looks.into_iter().flat_map(|look| look.join().unwrap()).collect()
    });
    assert!(longer.is_empty(), "{} of {} need a line more:\n{}", longer.len(), states.len(), longer.join("\n"));
}

/// A note that is shorter than the English one leaves its lines free.
pub(super) fn check_a_short_note_leaves_the_panel_as_tall(panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    let combo = widest_combo();
    let height = |texts: &'static Texts, state: Option<KeyState>| {
        let Daemon::Running(mut info) = quiet(true) else { unreachable!() };
        (info.keys[0], info.key_states[0]) = (format!("1 key {combo}: 1"), state);
        let mut panel = panel_in(texts);
        panel.set_daemon(Daemon::Running(info));
        panel.scene.height
    };
    let taken = || Some(KeyState::Taken(LONG_DESKTOP.to_string()));
    let short = made_up("", &["key_taken = \"{combo}\""]);
    let english = height(Texts::of(Lang::En), taken());
    assert_eq!(height(short, taken()), english);
    assert!(english > height(short, Some(KeyState::Registered)), "a key that works needs no room");
}

/// What the daemon wrote reads from the left also in a line that runs from the
/// right, and the size of the picture has its width first.
pub(super) fn check_values_read_from_the_left_in_every_line() {
    let combo = widest_combo();
    for &lang in Lang::ALL.iter().filter(|lang| lang.rtl()) {
        let (fonts, texts) = (Fonts::for_lang(lang), Texts::of(lang));
        let has = |text: String, values: &[&str]| {
            let seen: String = fonts.row(Face::Regular, 13.0, &text).glyphs.iter().filter_map(|glyph| text[glyph.at..].chars().next()).collect();
            for value in values {
                assert!(seen.contains(value), "{}: {value} in {seen}", lang.code());
            }
        };
        let recording = |full: bool| {
            let said = |text: &str| full.then(|| text.to_string());
            let state = Status::Recording { output: said(LONG_OUTPUT), size: (2560, 1440), fps: 60, codec: said("h264"), of: 300, mib: full.then_some(96) };
            state.sentence(texts, Some(42)).unwrap()
        };
        has(recording(true), &[LONG_OUTPUT, "2560x1440", "60", "h264", "42", "300", "96"]);
        has(recording(false), &["2560x1440", "60", "42", "300"]);
        let why = "no such device (os error 19)";
        has(Status::Cannot(why.to_string()).sentence(texts, None).unwrap(), &[why]);
        let keys = combo.to_string();
        let line = format!("bindsym {} exec {LONG_COMMAND}", combo.sway());
        let values: [&[&str]; 5] = [&[&keys, LONG_DESKTOP], &[&keys, LONG_DESKTOP, "1234 5678 9012"], &[&line], &[&keys, LONG_COMMAND], &[&keys]];
        for (state, values) in problems_of(&combo, LONG_DESKTOP, LONG_COMMAND).into_iter().zip(values) {
            has(state.problem(texts, &keys).unwrap(), values);
        }
        for said in widest_said(&fonts, texts) {
            has(said.sentence(texts), &[value_of(&said)]);
        }
        for refusal in widest_refusals(&fonts, texts) {
            let numbers: Vec<String> = numbers_of(&refusal).into_iter().map(|secs| texts.number(secs, 1)).collect();
            has(refused_take(texts, &refusal), &numbers.iter().map(String::as_str).collect::<Vec<_>>());
        }
        has(shown_name(texts, &format!("{BUILT_IN_SCREEN} (eDP-1)")).into_owned(), &["eDP-1"]);
    }
}

/// The note in the words that the panel shows.
pub(super) fn note_words(panel: &Panel) -> Option<String> {
    panel.note.as_ref().map(|(note, _)| note.words(panel.texts))
}

/// The value in a line that takes one, or nothing.
fn value_of(said: &Said) -> &str {
    match said {
        Said::Saved(value) | Said::SavedStill(value) | Said::FilmTo(value) | Said::Capturing(value) | Said::Released(value) | Said::Remembered(value) | Said::Forgotten(value) => value,
        Said::SmallCopy { path, .. } => path,
        _ => "",
    }
}

pub(super) fn check_a_known_note_is_said_in_the_language(panel_in: fn(&'static Texts) -> Panel) {
    for said in samples() {
        let mut panel = panel_in(Texts::pseudo());
        panel.set_note(&said.english(), false);
        let (note, value) = (note_words(&panel).unwrap(), value_of(&said));
        assert!(note.contains(value) && !written_in_code(&note.replace(value, ""), false), "{note:?}");
        // It is what the panel shows, too.
        let start = note.split(' ').next().unwrap();
        assert!(texts(&panel).iter().any(|text| text.starts_with(start) && note.starts_with(text.trim_end_matches('…').trim_end())), "{note:?}: {:?}", texts(&panel));
    }
}

pub(super) fn check_an_unknown_note_stays_as_it_is(panel_in: fn(&'static Texts) -> Panel) {
    for (line, shown) in [
        ("the daemon answered: no", "The daemon answered: no"),
        ("settings applied, but recording did not start again: no card", "Settings applied, but recording did not start again: no card"),
        ("Small copy saved: /a/b.mp4 (9.8 MB). The original could not be deleted: no", "Small copy saved: /a/b.mp4 (9.8 MB). The original could not be deleted: no"),
    ] {
        for texts in [Texts::of(Lang::En), Texts::of(Lang::De), Texts::of(Lang::Tr), Texts::pseudo()] {
            let mut panel = panel_in(texts);
            panel.set_note(line, true);
            assert_eq!(note_words(&panel).as_deref(), Some(shown));
        }
    }
}

/// English says each line as it came, with a capital: Linux ends the ones about
/// the small copies without a full stop, and Windows with one.
pub(super) fn check_an_english_note_is_the_line_that_came(panel_in: fn(&'static Texts) -> Panel) {
    let mut panel = panel_in(Texts::of(Lang::En));
    for line in samples().iter().map(Said::english) {
        for line in [line.clone(), format!("{line}."), format!("{}.", capitalized(&line))] {
            panel.set_note(&line, false);
            assert_eq!(note_words(&panel), Some(capitalized(&line)));
        }
    }
}

/// A note that stands there while the player picks another language.
pub(super) fn check_a_note_follows_the_language(daemon: Daemon) {
    let mut panel = over(daemon, Lang::De);
    let pick = |panel: &mut Panel, row: usize| {
        click(panel, Control::Languages);
        click(panel, Control::Language(row));
        note_words(panel).unwrap()
    };
    let german = Texts::of(Lang::De);
    for (line, english, translated) in [
        ("saved /a/b.mp4", "Saved /a/b.mp4", german.fill(Text::SaidSaved, &[("path", "/a/b.mp4")])),
        ("Cancelled 3 small copies, the clips are kept.", "Cancelled 3 small copies, the clips are kept.", german.count(Text::SaidCopiesCancelled, 3, &[])),
        ("the daemon answered: no", "The daemon answered: no", "The daemon answered: no".to_string()),
    ] {
        panel.set_note(line, false);
        assert_eq!(note_words(&panel).unwrap(), translated);
        assert_eq!(pick(&mut panel, 1), english);
        assert!(shows(&texts(&panel), english));
        assert_eq!(pick(&mut panel, 0), translated);
        assert!(shows(&texts(&panel), &translated));
    }
    // What the panel says itself of a key.
    let combo = widest_combo();
    panel.config.set_key(Action::Overlay, Some(&combo));
    click(&mut panel, Control::Key(Action::Save));
    panel.input(Input::Key(KeyPress { key: Key::Other, mods: combo.mods, name: combo.key() }));
    let taken = |texts: &Texts| texts.fill(Text::KeyIsOverlay, &[("combo", &combo.to_string())]);
    assert_eq!(note_words(&panel), Some(taken(german)));
    assert_eq!(pick(&mut panel, 1), taken(Texts::of(Lang::En)));
}

/// Notes after an action, for games with and without a space in their name, in
/// the default folder of either system and in one with a longer name before it.
/// The last folder is so long that no language has room for the whole path.
/// Linux never says a copy in the panel and Windows no whole path of a clip, but
/// both are here, as they need no other room.
fn swept_notes() -> Vec<Said> {
    const LONGEST: &str = "The Elder Scrolls V Skyrim Special Edition";
    let games = ["Dota 2", "Cyberpunk 2077", "Counter-Strike 2", "Hollow Knight Silksong", "VALORANT", "Overwatch", "PUBG BATTLEGROUNDS", LONGEST];
    let folders = |game: &str| [format!("/home/someone/Videos/clips/{game}/"), format!("C:\\Users\\someone\\Videos\\clips\\{game}\\"), format!("C:\\Users\\christopher\\Videos\\Renver\\{game}\\")];
    let too_long = format!("D:\\Games and recordings\\Everything that we played together this year\\Clips of the evenings\\{LONGEST}\\");
    let mut every = widest_said(&Fonts::new(), Texts::of(Lang::En));
    for path in games.into_iter().flat_map(folders).chain([too_long]) {
        every.extend([Said::Saved(format!("{path}Replay_2026-12-22_18-04-59.mp4")), Said::FilmTo(format!("{path}Recording_2026-12-22_18-04-59.mp4"))]);
        let copy = |original| Said::SmallCopy { path: format!("{path}Replay_2026-12-22_18-04-59_10MB.mp4"), megabytes: "10.0".to_string(), original };
        every.extend([Original::Unsaid, Original::Kept, Original::Deleted].map(copy));
    }
    every
}

/// The room of a note beside the wider of the two buttons for a recording.
fn note_room(texts: &'static Texts, panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) -> (Panel, f32) {
    let mut panel = panel_in(texts);
    let Daemon::Running(mut info) = quiet(true) else { unreachable!() };
    info.film = Some(widest_film(&panel.fonts, texts));
    panel.set_daemon(Daemon::Running(info));
    let film = panel.scene.stop(Stop::Film).unwrap();
    // The note is on the side where the buttons end.
    let room = (film.x - PAD).max(WIDTH - PAD - film.right()) - 18.0;
    (panel, room)
}

/// What `lines` leave out of `text`, but for the spaces that they end at. Three
/// dots at the end of a line are not of the text.
fn left_out(text: &str, lines: &[Line]) -> Vec<Range<usize>> {
    let mut gaps = Vec::new();
    let mut at = 0;
    for line in lines {
        let shown = line.text.trim_end_matches('…');
        let start = at + text[at..].find(shown).expect("a line is a part of the text");
        gaps.push(at..start);
        at = start + shown.len();
    }
    gaps.push(at..text.len());
    gaps.retain(|gap| !text[gap.clone()].trim().is_empty());
    gaps
}

/// Where the values stand in `sentence`: the name or the path, and after the
/// path of a copy also its size with the unit and the brackets.
fn place_of_value(said: &Said, sentence: &str) -> Range<usize> {
    let value = value_of(said);
    if value.is_empty() {
        return 0..0;
    }
    let start = sentence.find(value).unwrap();
    let end = start + value.len();
    let bracket = |(at, bracket): (usize, char)| end + at + bracket.len_utf8();
    let size = matches!(said, Said::SmallCopy { .. }).then(|| sentence[end..].char_indices().find(|(_, letter)| matches!(letter, ')' | '）')).map(bracket).unwrap());
    start..size.unwrap_or(end)
}

/// Whether `text` could stand on two lines, the first of which ends where any
/// line may or after a part of a path.
fn fits_on_two(fonts: &Fonts, text: &str, room: f32) -> bool {
    let fits = |part: &str| fonts.width(Face::Regular, 13.0, part) <= room;
    let ends = text.char_indices().zip(text.char_indices().skip(1)).filter(|((_, before), (_, after))| matches!(before, ' ' | '/' | '\\') || may_part(*before, *after));
    ends.into_iter().any(|(_, (at, _))| fits(text[..at].trim_end()) && fits(&text[at..]))
}

/// A note after an action has two lines beside the widest button. There
/// - no word of a translation is ever lost, whatever its path,
/// - a note without a path takes no more lines than in English, and
/// - one with a path is whole wherever two lines can hold it, and loses only the
///   end of the path or the size where they cannot.
///
/// English puts what became of the original after the path, as the daemon does,
/// and loses words of that with a long one. No other language may.
pub(super) fn check_notes_of_actions_lose_no_words(panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    let every = swept_notes();
    let pathless = |said: &Said| !matches!(said, Said::Saved(_) | Said::FilmTo(_) | Said::SmallCopy { .. });
    let mut english: Vec<usize> = Vec::new();
    let (mut faults, mut lost_in_english) = (Vec::new(), 0);
    for &lang in Lang::ALL.iter().filter(|lang| **lang == Lang::En).chain(Lang::ALL.iter().filter(|lang| **lang != Lang::En)) {
        let texts = Texts::of(lang);
        let (panel, room) = note_room(texts, panel_in, quiet);
        for (index, said) in every.iter().enumerate() {
            let sentence = said.sentence(texts);
            let lines = note_lines(&panel.fonts, &sentence, room);
            if lang == Lang::En {
                english.push(lines.len());
            }
            let mut fault = |what: &str| faults.push(format!("{} {what}: {:?}", lang.code(), lines.iter().map(|line| &line.text).collect::<Vec<_>>()));
            if pathless(said) && lines.len() > english[index] {
                fault("needs a line more");
            }
            let gaps = left_out(&sentence, &lines);
            let Some(gap) = gaps.first() else { continue };
            let value = place_of_value(said, &sentence);
            if gaps.len() > 1 || gap.start < value.start || gap.end > value.end && !sentence[value.end..].chars().all(steers) {
                if lang == Lang::En && matches!(said, Said::SmallCopy { original: Original::Kept | Original::Deleted, .. }) {
                    lost_in_english += 1;
                } else {
                    fault("loses words");
                }
            } else if fits_on_two(&panel.fonts, &sentence, room) {
                fault("would fit");
            }
        }
    }
    assert!(faults.is_empty(), "{} notes are not whole:\n{}", faults.len(), faults.join("\n"));
    assert!(lost_in_english > 0, "English keeps its words now, so it needs no exception");
}

/// Only a note that is too long for its lines is broken inside a path.
pub(super) fn check_notes_that_fit_are_broken_as_any_text(panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    let every = swept_notes();
    for &lang in Lang::ALL {
        let texts = Texts::of(lang);
        let (panel, room) = note_room(texts, panel_in, quiet);
        let mut fitting = 0;
        for sentence in every.iter().map(|said| said.sentence(texts)) {
            let plain = panel.fonts.wrap(Face::Regular, 13.0, &sentence, room, 2);
            if left_out(&sentence, &plain).is_empty() {
                fitting += 1;
                assert_eq!(note_lines(&panel.fonts, &sentence, room), plain, "{}", lang.code());
            }
        }
        assert!(fitting > 23, "{}: {fitting}", lang.code());
    }
}

/// The path of a note reads from the left on both of its lines, and both start
/// at the right.
pub(super) fn check_a_path_on_two_lines_of_the_turned_panel(panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    let texts = Texts::of(Lang::Ar);
    let path = ONE_WORD;
    let said = Said::SmallCopy { path: path.to_string(), megabytes: "10.0".to_string(), original: Original::Deleted };
    let (mut panel, room) = note_room(texts, panel_in, quiet);
    let lines = note_lines(&panel.fonts, &said.sentence(texts), room);
    assert_eq!(lines.len(), 2, "{lines:?}");
    // What each line shows of it, from the left.
    let seen = lines.iter().map(|line| panel.fonts.row(Face::Regular, 13.0, line).glyphs.iter().filter_map(|glyph| line.text[glyph.at..].chars().next()).collect::<String>()).collect::<Vec<_>>();
    let cut = path.match_indices('\\').map(|(at, _)| path.split_at(at + 1)).find(|(before, after)| seen[0].contains(before) && seen[1].contains(after));
    assert!(cut.is_some_and(|(before, _)| lines[0].text.ends_with(before)), "{seen:?}");
    panel.set_note(&said.english(), false);
    let edge = panel.scene.stop(Stop::Film).unwrap().x - 18.0;
    for line in &lines {
        let place = placed_texts(&panel).into_iter().find(|(text, _)| *text == line.text).unwrap().1;
        assert_near(place.right(), edge, &line.text);
    }
}

/// Every reason that a take does not count for, with the numbers that need the
/// most room. The takes that are measured against each other are phrases, which
/// last from 0.3 to 2 seconds.
fn widest_refusals(fonts: &Fonts, texts: &Texts) -> [Refusal; 8] {
    let secs = |tenths: u32| tenths as f32 / 10.0;
    let length = widest(fonts, Face::Regular, 13.0, 1..=30, |tenths| texts.number(secs(tenths), 1));
    let uneven = (3..=20).flat_map(|short| (3..=20).map(move |long| (short, long))).filter(|(short, long)| secs(*long) > secs(*short) * EVEN);
    let (short, long) = widest(fonts, Face::Regular, 13.0, uneven, |(short, long)| format!("{} {}", texts.number(secs(short), 1), texts.number(secs(long), 1)));
    let (short, long) = (secs(short), secs(long));
    [
        Refusal::Short,
        Refusal::Quiet,
        Refusal::Length { secs: secs(length), least: 0.3, most: 2.0 },
        Refusal::Unlike { secs: long, first: short },
        Refusal::UnlikeAgain { secs: long, first: short },
        Refusal::Few,
        Refusal::Uneven { shortest: short, longest: long },
        Refusal::Twice,
    ]
}

/// The numbers in a reason, but for the longest that a phrase may be, which has
/// no parts.
fn numbers_of(refusal: &Refusal) -> Vec<f32> {
    match *refusal {
        Refusal::Length { secs, least, .. } => vec![secs, least],
        Refusal::Unlike { secs, first } | Refusal::UnlikeAgain { secs, first } => vec![secs, first],
        Refusal::Uneven { shortest, longest } => vec![shortest, longest],
        Refusal::Short | Refusal::Quiet | Refusal::Few | Refusal::Twice | Refusal::Other(_) => Vec::new(),
    }
}

/// `panel_in` with the page of the phrase open, after a take that was refused.
fn after_refusal(texts: &'static Texts, panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon, refusal: &Refusal) -> Panel {
    let mut panel = panel_in(texts);
    (panel.config, panel.applied) = (quiet_config(), quiet_config());
    (panel.more, panel.config.voice_clip) = (true, true);
    panel.set_daemon(quiet(true));
    panel.set_phrase(Spoken::Recording(Step::Ready { take: 1, refused: Some(refusal.clone()) }));
    panel
}

pub(super) fn check_a_refused_take_is_said_in_the_language(panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    let (english, german, pseudo) = (Texts::of(Lang::En), Texts::of(Lang::De), Texts::pseudo());
    for refusal in widest_refusals(&Fonts::new(), english) {
        // What English said before there were codes.
        let said = format!("The last take did not count: {}.", refusal.english());
        assert_eq!(refused_take(english, &refusal), said);
        assert!(shows(&texts(&after_refusal(english, panel_in, quiet, &refusal)), &said), "{said}");

        let shown = texts(&after_refusal(pseudo, panel_in, quiet, &refusal));
        assert!(shows(&shown, &refused_take(pseudo, &refusal)), "{refusal:?}: {shown:?}");
        for text in &shown {
            assert!(!written_in_code(text, false), "{refusal:?}: {text:?}");
        }
        let numbers: Vec<String> = numbers_of(&refusal).into_iter().map(|secs| german.number(secs, 1)).collect();
        let sentence = refused_take(german, &refusal);
        assert!(numbers.iter().all(|number| number.contains(',') && sentence.contains(number)), "{sentence}");
    }
    // A reason without a code stays in its English.
    let other = Refusal::Other("the sound is gone".to_string());
    let shown = texts(&after_refusal(german, panel_in, quiet, &other));
    assert!(shows(&shown, &german.fill(Text::TakeRefused, &[("why", "the sound is gone")])), "{shown:?}");
}

/// Beside the button that cancels, where a refusal has the line that the English
/// one takes.
pub(super) fn check_refused_takes_take_no_more_lines(panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    let refusals = widest_refusals(&Fonts::new(), Texts::of(Lang::En));
    let lines = |lang: Lang| -> Vec<usize> {
        let texts = Texts::of(lang);
        let panel = after_refusal(texts, panel_in, quiet, &Refusal::Short);
        let button = panel.scene.stop(Stop::Phrase).unwrap();
        // The light stands between the button and the text.
        let room = (button.x - PAD).max(WIDTH - PAD - button.right()) - 36.0;
        refusals.iter().map(|refusal| panel.fonts.wrap(Face::Regular, 13.0, &refused_take(texts, refusal), room, 9).len()).collect()
    };
    let english = lines(Lang::En);
    let longer = |lang: &Lang| lines(*lang).into_iter().zip(&english).zip(&refusals).filter(|((theirs, english), _)| theirs > english).map(|(_, refusal)| format!("{} {refusal:?}", lang.code())).collect::<Vec<_>>();
    let longer: Vec<String> = Lang::ALL.iter().flat_map(longer).collect();
    assert!(longer.is_empty(), "these need a line more:\n{}", longer.join("\n"));
}

/// Both daemons send the two names in English, and the panel says them in its
/// language wherever a name stands.
pub(super) fn check_the_two_names_of_the_daemon(panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    let over = |texts: &'static Texts, change: &dyn Fn(&mut Info)| {
        let mut panel = panel_in(texts);
        let Daemon::Running(mut info) = quiet(true) else { unreachable!() };
        change(&mut info);
        panel.set_daemon(Daemon::Running(info));
        panel
    };
    let window = || "Unnamed window".to_string();
    for words in [Texts::of(Lang::En), Texts::of(Lang::De), Texts::pseudo()] {
        let (unnamed, built_in) = (words.get(Text::UnnamedWindow), format!("{} (left)", words.get(Text::BuiltInScreen)));
        let count = |panel: &Panel, wanted: &str| texts(panel).iter().filter(|text| *text == wanted).count();

        let below = over(words, &|info| info.window = Some((7, window())));
        assert_eq!(count(&below, unnamed), 1, "{:?}", texts(&below));
        // The daemon calls the game what it calls the window that it captures.
        let mut picked = over(words, &|info| (info.game, info.picked) = (window(), Some(window())));
        assert_eq!(count(&picked, unnamed), 2, "{:?}", texts(&picked));
        for said in [Said::Capturing, Said::Released] {
            picked.set_note(&said(window()).english(), false);
            let sentence = said(unnamed.to_string()).sentence(words);
            assert_eq!(note_words(&picked), Some(sentence));
        }

        let mut displays = over(words, &|info| {
            info.record = Some("always".to_string());
            info.displays = ["left", "right"].map(|place| Display { name: place.to_string(), label: format!("Built-in screen ({place})") }).to_vec();
        });
        displays.config.record = "always".to_string();
        displays.rebuild();
        assert_eq!(count(&displays, &built_in), 1, "{:?}", texts(&displays));
        click(&mut displays, Control::Displays);
        assert_eq!(count(&displays, &built_in), 2, "{:?}", texts(&displays));
        click(&mut displays, Control::Display(1));
        assert_eq!(displays.config.monitor.as_deref(), Some("right"));
    }
    // Any other name is the one that it is.
    let german = Texts::of(Lang::De);
    for name in ["mpv", "Unnamed windows", "My Unnamed window", "Built-in screen 2", "Built-in screen (left", ""] {
        assert_eq!(shown_name(german, name), name);
    }
    // What is sent back is what came.
    let named = over(german, &|info| (info.window, info.remembered) = (Some((7, window())), Some(false)));
    assert_eq!(named.next_offer(), Some(Effect::Remember(window())));
}

/// The first letter of an entry is as its translator wrote it.
pub(super) fn check_an_entry_keeps_its_first_letter(panel_in: fn(&'static Texts) -> Panel, coded: fn(bool) -> Daemon) {
    let entries = "status_idle = \"ilk\"\nkey_used = \"için {combo}\"\nkey_sway = \"iki {line}\"";
    let mut panel = panel_in(Texts::made_up(Lang::Tr, &format!("decimal = \",\"\n[text]\n{entries}\n")));
    panel.set_daemon(with_the_last_state(coded(false)));
    assert_eq!(panel.status().2, "ilk");
    assert_eq!(panel.key_note(Action::Save), Some(("için ALT+7".to_string(), true)));
    assert_eq!(panel.key_note(Action::SaveMedium), Some(("iki 12+34 56".to_string(), true)));
}

/// No text of the panel has more lines than this.
const MOST_LINES: usize = 5;

/// Every text that `wrap` can have made `lines` of. The space that a line ended
/// at is gone. Chinese and Japanese also part between characters, where there
/// was none. The lines do not say which of the two it was, so where it can be
/// either, both texts are given. Everywhere else there was a space.
fn put_together(lines: &[impl AsRef<str>]) -> Vec<String> {
    let mut whole: Vec<String> = lines.iter().take(1).map(|line| line.as_ref().to_string()).collect();
    for pair in lines.windows(2) {
        let (before, after) = (pair[0].as_ref(), pair[1].as_ref());
        let parted = before.chars().last().zip(after.chars().next()).is_some_and(|(before, after)| may_part(before, after) || matches!(before, '/' | '\\'));
        let gaps: &[&str] = if parted { &[" ", ""] } else { &[" "] };
        whole = whole.iter().flat_map(|start| gaps.iter().map(move |gap| format!("{start}{gap}{after}"))).collect();
    }
    whole
}

/// True when `wanted` is among the texts that are `shown`, whole on one line or
/// over several.
fn shows(shown: &[impl AsRef<str>], wanted: &str) -> bool {
    (0..shown.len()).any(|first| (first + 1..=shown.len().min(first + MOST_LINES)).any(|end| put_together(&shown[first..end]).iter().any(|text| text == wanted)))
}

/// What a state has to show, in the words of the texts that it is given.
type Shown<'a> = &'a dyn Fn(&'static Texts) -> Vec<String>;

/// Makes the panel of a state, in the words of the texts that it is given.
type Made<'a> = &'a dyn Fn(&'static Texts) -> Panel;

/// Holds what no walk shows to words that come from the file, too. `panel_in`
/// makes a panel with the words of the texts that it is given.
pub(super) fn check_words_beside_walks(panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    // Each state names what it is about, in `shown`. A panel that does not show
    // that never came into the state, and would prove nothing. The English one
    // is asked too, because many short words are the same in x.
    beside_walks(panel_in, quiet, &mut |name, made, shown| {
        for words in [Texts::of(Lang::En), Texts::pseudo()] {
            let texts = texts(&made(words));
            for wanted in shown(words) {
                assert!(shows(&texts, &wanted), "{name}: {wanted:?} is not shown: {texts:?}");
            }
            if std::ptr::eq(words, Texts::pseudo()) {
                for text in &texts {
                    assert!(!written_in_code(text, false), "{name}: {text:?}");
                }
            }
        }
    });
}

/// The one of `values` whose text takes the most room. Digits differ in width,
/// so that the largest number is not always the one.
fn widest<T: Copy>(fonts: &Fonts, face: Face, size: f32, values: impl IntoIterator<Item = T>, text: impl Fn(T) -> String) -> T {
    let measured = values.into_iter().map(|value| (fonts.width(face, size, &text(value)), value));
    measured.max_by(|(one, _), (other, _)| one.total_cmp(other)).unwrap().1
}

/// The seconds in the buffer that a warning needs the most room for.
fn widest_buffer(fonts: &Fonts, texts: &Texts) -> u32 {
    widest(fonts, Face::Regular, 14.0, 0..=MAX_SECS, |secs| length_text(texts, secs))
}

/// The length and the bitrate whose row, the length and the memory beside it,
/// is the widest one of those that tell the memory in gigabytes, or not.
fn widest_memory(fonts: &Fonts, texts: &Texts, gigabytes: bool) -> (u32, u32) {
    // Many of them take the same memory.
    let mut known = std::collections::HashMap::new();
    let mut config = Config::default();
    let mut most = (0.0, (0, 0));
    for secs in MIN_SECS..=MAX_SECS {
        let length = fonts.width(Face::SemiBold, 15.0, &length_text(texts, secs));
        for bitrate in 1..=MAX_BITRATE {
            let megabytes = (bitrate * secs).div_ceil(8);
            if (megabytes >= 1000) != gigabytes {
                continue;
            }
            let memory = known.entry(megabytes).or_insert_with(|| {
                (config.duration_secs, config.bitrate_mbps) = (secs, bitrate);
                fonts.width(Face::Regular, 13.0, &memory_text(texts, &config))
            });
            if length + *memory > most.0 {
                most = (length + *memory, (secs, bitrate));
            }
        }
    }
    most.1
}

/// The number of small copies that needs the most room, in any of the forms of
/// the language. There is no end to them; more than three digits are not looked at.
fn widest_copies(fonts: &Fonts, texts: &Texts, text: Text) -> usize {
    widest(fonts, Face::Regular, 13.0, 1..=999, |copies| texts.count(text, copies as u64, &[]))
}

/// The seconds of a recording that need the most room in its button, for one
/// of less than a hundred hours.
fn widest_recording(fonts: &Fonts) -> u32 {
    // The hours, the minutes and the seconds have two digits each, whatever the
    // others are, so that each is measured by itself. The hours start at ten.
    let part = |most: u32, unit: u32| unit * widest(fonts, Face::SemiBold, 15.0, 0..=most, |value| clock(36_000 + value * unit));
    part(89, 3600) + 36_000 + part(59, 60) + part(59, 1)
}

/// The recording that makes the button for it widest, which leaves the note
/// beside it the least room: none while the button starts one, or the widest time.
fn widest_film(fonts: &Fonts, texts: &Texts) -> Option<u32> {
    let width = |label: &str| fonts.width(Face::SemiBold, 15.0, label);
    // The button has the width of this time, whatever the time is.
    let stop = width(&texts.fill(Text::StopRecording, &[("time", "0:00:00")]));
    (stop > width(texts.get(Text::StartRecording))).then(|| widest_recording(fonts))
}

/// What the button for a recording says at `film`.
fn film_label(texts: &Texts, film: Option<u32>) -> String {
    film.map_or_else(|| texts.get(Text::StartRecording).to_string(), |secs| texts.fill(Text::StopRecording, &[("time", &clock(secs))]))
}

/// The names of keys that need the most room, the widest first. An older system
/// lacks the first, and Windows has only the last.
const WIDEST_KEYS: [&str; 3] = ["XF86ElectronicPrivacyScreenOn", "Hangul_SunkyeongeumMieum", "XF86AudioLowerVolume"];

/// The widest combination that a player can set here.
fn widest_combo() -> Combo {
    let every = Mods { ctrl: true, alt: true, shift: true, logo: true };
    WIDEST_KEYS.into_iter().find_map(|name| Combo::new(every, name).ok()).unwrap()
}

/// The longest of what a daemon puts into its codes, but for the keys: a
/// display, a desktop that takes keys, and a command.
const LONG_OUTPUT: &str = "HEADLESS-10";
const LONG_DESKTOP: &str = "Cinnamon";
const LONG_COMMAND: &str = "nvr save-medium";

/// The longest of what a note after an action names, but for the numbers: a file
/// as Linux says it, a copy as Windows does, and a file without its folder. The
/// game of the first is one with a long name, and so is the window. The path of
/// the copy is about the longest that English can say whole when the original is
/// kept, also with an x for each letter. `swept_notes` has the longer ones.
const LONG_PATH: &str = "/home/someone/Videos/clips/Microsoft Flight Simulator 2024/Recording_2026-12-22_18-04-59.mp4";
const LONG_COPY: &str = "C:\\Users\\user\\Videos\\clips\\Elden Ring\\Replay_2026-12-22_18-04-59_500MB.mp4";
const LONG_FILE: &str = "Screenshot_2026-12-22_18-04-59.png";
const LONG_NAME: &str = "Microsoft Flight Simulator 2024";
/// A path with nothing in it that a line could end at.
const ONE_WORD: &str = "C:\\Users\\someone\\Videos\\clips\\VALORANT\\Replay_2026-12-22_18-04-59_10MB.mp4";

/// What can be said after an action, each with the values that need the most
/// room. The lines that count are there with one copy and with many.
fn widest_said(fonts: &Fonts, texts: &Texts) -> Vec<Said> {
    let most = COMPRESS_SIZES.into_iter().max().unwrap() * 10;
    let megabytes = widest(fonts, Face::Regular, 13.0, 1..=most, |tenths| texts.number(tenths as f32 / 10.0, 1));
    let copy = |original| Said::SmallCopy { path: LONG_COPY.to_string(), megabytes: format!("{:.1}", megabytes as f32 / 10.0), original };
    let copies = widest_copies(fonts, texts, Text::SaidCopiesCancelled) as u32;
    let name = || LONG_NAME.to_string();
    let whole = [Said::Saving, Said::NoWindow, Said::CopiesNone, Said::CopiesCancelled(1), Said::CopiesCancelled(copies), Said::FilmStopped, Said::FilmStarted];
    let rests = [Rest::All, Rest::ExceptRestart, Rest::Restarted, Rest::Stopped, Rest::ExceptRestartOrStop, Rest::ExceptStop];
    let of_name = [Said::Capturing(name()), Said::Released(name()), Said::Remembered(name()), Said::Forgotten(name())];
    let of_file = [Said::Saved(LONG_PATH.to_string()), Said::SavedStill(LONG_FILE.to_string()), Said::FilmTo(LONG_PATH.to_string())];
    whole.into_iter().chain(rests.map(Said::Applied)).chain(of_name).chain(of_file).chain([Original::Unsaid, Original::Kept, Original::Deleted].map(copy)).collect()
}

/// The recording whose numbers need the most room, and the seconds in its
/// buffer, as Linux says it if `full`, and else as Windows does.
fn widest_status(fonts: &Fonts, full: bool) -> (Status, u32) {
    let number = |most: u32| widest(fonts, Face::Regular, 13.0, 1..=most, |number| number.to_string());
    let codec = widest(fonts, Face::Regular, 13.0, CODECS, str::to_string);
    // No card encodes a larger picture, and no frame rate is above 240.
    let (side, secs) = (number(8192), number(MAX_SECS));
    let most = u64::from(MAX_BITRATE * MAX_SECS) * 1_000_000 / 8 / (1 << 20);
    let said = |text: &str| full.then(|| text.to_string());
    // The shorter line can afford two numbers that differ, which shows whether
    // the width comes first in a language that is read from the right.
    let height = if full { side } else { 1440 };
    (Status::Recording { output: said(LONG_OUTPUT), size: (side, height), fps: number(240), codec: said(codec), of: secs, mib: full.then(|| number(most as u32)) }, secs)
}

/// Each state of the keys `combo` that the panel has something to say about.
fn problems_of(combo: &Combo, desktop: &str, command: &str) -> [KeyState; 5] {
    [
        KeyState::Taken(desktop.to_string()),
        // A reason of usual length. `all_problems_of` has the long ones.
        KeyState::Refused(desktop.to_string(), "1234 5678 9012 3456 7890 1234 5678".to_string()),
        KeyState::Sway(format!("bindsym {} exec {command}", combo.sway())),
        KeyState::Manual(command.to_string()),
        KeyState::Used,
    ]
}

/// Goes through the states that no walk shows, and has `see` look at each: its
/// name, how it is made with the words of some texts, and what it has to show.
fn beside_walks(panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon, see: &mut dyn FnMut(&str, Made, Shown)) {
    let mut check = |name: &str, recording: bool, info: &dyn Fn(&mut Info), change: &dyn Fn(&mut Panel), shown: Shown| {
        let made = |words: &'static Texts| {
            let mut panel = panel_in(words);
            (panel.config, panel.applied) = (quiet_config(), quiet_config());
            let Daemon::Running(mut said) = quiet(recording) else { unreachable!() };
            info(&mut said);
            panel.set_daemon(Daemon::Running(said));
            change(&mut panel);
            panel.rebuild();
            panel
        };
        see(name, &made, shown);
    };
    let same = |_: &mut Panel| {};
    let says = |entries: &'static [Text]| move |texts: &'static Texts| entries.iter().map(|text| texts.get(*text).to_string()).collect::<Vec<_>>();

    // What is recorded, and the window that can be picked.
    let sources: [(&str, &[Text], &[Text]); 5] = [
        ("window", &[Text::RecordsWindow], &[Text::RecordsPickedWindow, Text::StopCapturing, Text::StopDetecting]),
        ("waiting", &[Text::RecordsBlackUntilWindow], &[Text::RecordsBlackUntilPicture]),
        ("screen", &[Text::RecordsScreen], &[Text::RecordsScreen, Text::StopCapturing]),
        ("no_window", &[Text::ScreenAsNoWindow], &[Text::ScreenAsNoWindow, Text::StopCapturing]),
        ("unsupported", &[Text::ScreenAsUnsupported], &[Text::ScreenAsUnsupported, Text::StopCapturing]),
    ];
    for (source, alone, picked) in sources {
        check(source, true, &|info| info.source = Some(source.to_string()), &same, &says(alone));
        check(source, true, &|info| (info.source, info.picked, info.remembered) = (Some(source.to_string()), Some("1234".to_string()), Some(true)), &same, &says(picked));
    }
    // The two buttons for a window change each by itself.
    check("a picked window that is new", true, &|info| (info.picked, info.remembered) = (Some("1234".to_string()), Some(false)), &same, &says(&[Text::StopCapturing, Text::DetectNextTime]));
    check("a window that is known", true, &|info| info.remembered = Some(true), &same, &says(&[Text::CaptureUntilItCloses, Text::StopDetecting]));
    check("nothing to pick", true, &|info| info.window = None, &same, &says(&[Text::NoWindowToCapture]));
    check("no picking here", true, &|info| info.capture = Some(false), &same, &says(&[Text::HyprlandOnly]));
    check("a mode that is set", true, &|info| info.always = true, &same, &says(&[Text::AllTheTime, Text::SetByAlways]));
    check("a daemon from before the mode", true, &|info| info.record = None, &same, &says(&[Text::RestartDaemonToChange]));
    // The names that the daemon makes up itself.
    let unnamed = || UNNAMED_WINDOW.to_string();
    check("a window without a name", true, &|info| info.window = Some((7, unnamed())), &same, &says(&[Text::UnnamedWindow]));
    check("a picked window without a name", true, &|info| (info.game, info.picked, info.remembered) = (unnamed(), Some(unnamed()), None), &same, &says(&[Text::UnnamedWindow, Text::StopCapturing]));
    for (name, open) in [("a built-in screen", false), ("a built-in screen in the list", true)] {
        let built_in = |info: &mut Info| {
            info.record = Some("always".to_string());
            info.displays = ["1234", "5678"].map(|place| Display { name: place.to_string(), label: format!("{BUILT_IN_SCREEN} ({place})") }).to_vec();
        };
        check(name, true, &built_in, &|panel| panel.listing = open, &|texts| ["1234", "5678"][..if open { 2 } else { 1 }].iter().map(|place| texts.placed(Text::BuiltInScreen, place)).collect());
    }
    check("a display that is gone", true, &|info| (info.record, info.monitor) = (Some("always".to_string()), Some("9".to_string())), &|panel| panel.config.monitor = Some("9".to_string()), &says(&[Text::ChooseADisplay]));

    // Where a text takes a value, it is the one that needs the most room in the
    // words of the panel. The fonts for the texts measure it again for what has
    // to be shown.
    let fonts = |texts: &Texts| Fonts::for_lang(texts.lang());
    /// What the daemon said to the panel, to change it.
    fn told(panel: &mut Panel) -> &mut Info {
        let Daemon::Running(info) = &mut panel.daemon else { unreachable!() };
        info
    }

    // Each of the warnings, with and without the length of the buffer.
    let always = Some("always".to_string());
    let bitrate = |fonts: &Fonts, texts: &Texts| widest(fonts, Face::SemiBold, 14.0, 1..=MAX_BITRATE, |n| texts.fill(Text::Bitrate, &[("n", &n.to_string())]));
    let bitrate_now = |fonts: &Fonts, texts: &Texts| widest(fonts, Face::Regular, 13.0, 1..=MAX_BITRATE, |n| texts.fill(Text::BitrateNow, &[("n", &n.to_string())]));
    for (known, stops, restarts) in [(false, "the mode stops it", "it starts over"), (true, "the mode stops it, with the widest length", "it starts over, with the widest length")] {
        let fill_buffer = |panel: &mut Panel| {
            let buffered = known.then(|| widest_buffer(&panel.fonts, panel.texts));
            told(panel).buffered = buffered;
        };
        let warns = |with_length: Text, without: Text| {
            move |texts: &'static Texts| {
                let warning = if known { texts.fill(with_length, &[("length", &length_text(texts, widest_buffer(&fonts(texts), texts)))]) } else { texts.get(without).to_string() };
                vec![warning, texts.get(Text::ApplyAndClearBuffer).to_string()]
            }
        };
        let stop = |panel: &mut Panel| {
            fill_buffer(panel);
            (panel.config.record, panel.staged) = ("games".to_string(), true);
        };
        check(stops, true, &|info| (info.record, info.game) = (always.clone(), String::new()), &stop, &warns(Text::WarnStopsLength, Text::WarnStops));
        let restart = |panel: &mut Panel| {
            fill_buffer(panel);
            (panel.config.bitrate_mbps, panel.staged) = (bitrate(&panel.fonts, panel.texts), true);
        };
        let shown = |texts: &'static Texts| [warns(Text::WarnRestartsLength, Text::WarnRestarts)(texts), vec![texts.fill(Text::Bitrate, &[("n", &bitrate(&fonts(texts), texts).to_string())])]].concat();
        check(restarts, true, &|_| {}, &restart, &shown);
    }
    check("the mode waits", true, &|info| info.record = always.clone(), &|panel| (panel.config.record, panel.staged) = ("games".to_string(), true), &says(&[Text::WarnModeWaits, Text::Apply]));
    check("nothing is lost", false, &|_| {}, &|panel| (panel.config.fps, panel.staged) = (30, true), &says(&[Text::WarnIdle, Text::Apply]));

    // The settings that open more of them, or say something else.
    check("the overlay", true, &|_| {}, &|panel| panel.config.input_overlay = true, &says(&[Text::DragToMove, Text::OverlayTheme]));
    check("a clip that empties the buffer", true, &|_| {}, &same, &says(&[Text::NextClipStartsAfterThis]));
    check("a buffer that stays", true, &|_| {}, &|panel| panel.config.clip_clears_buffer = false, &says(&[Text::ClipsCanOverlap]));
    // The page has no room to spare then. The warning about a size is longer
    // for the larger one.
    for (clears, size, name, note) in [(true, 50, "everything on, and a clip that empties the buffer", Text::NextClipStartsAfterThis), (false, 10, "everything on, and a buffer that stays", Text::ClipsCanOverlap)] {
        let change = |panel: &mut Panel| (panel.config.input_overlay, panel.config.compress, panel.config.clip_clears_buffer, panel.config.compress_size_mb) = (true, true, clears, size);
        let warning = |texts: &'static Texts| texts.fill(Text::SizeWarning, &[("secs", &good_secs(size).unwrap().to_string()), ("size", &size.to_string())]);
        check(name, true, &|_| {}, &change, &|texts| vec![texts.get(note).to_string(), texts.get(Text::OverlayTheme).to_string(), warning(texts), texts.get(Text::Original).to_string()]);
    }
    let long_keys = |panel: &mut Panel| {
        for (action, combo) in Action::ALL.into_iter().zip(LONG_KEYS) {
            panel.config.set_key(action, Combo::parse(combo).unwrap().as_ref());
        }
    };
    check("the longest keys", true, &|_| {}, &long_keys, &|_| LONG_KEYS.map(str::to_string).to_vec());
    let lengths = |fonts: &Fonts, texts: &Texts| widest(fonts, Face::SemiBold, 14.0, MIN_SECS..=MAX_SECS, |secs| length_text(texts, secs));
    for (gigabytes, name) in [(false, "the widest megabytes of memory"), (true, "the widest gigabytes of memory")] {
        let change = |panel: &mut Panel| {
            (panel.config.duration_secs, panel.config.bitrate_mbps) = widest_memory(&panel.fonts, panel.texts, gigabytes);
            let clip = lengths(&panel.fonts, panel.texts);
            (panel.config.short_clip_secs, panel.config.medium_clip_secs) = (clip, clip);
        };
        check(name, true, &|_| {}, &change, &|texts| {
            let (duration_secs, bitrate_mbps) = widest_memory(&fonts(texts), texts, gigabytes);
            vec![length_text(texts, lengths(&fonts(texts), texts)), length_text(texts, duration_secs), memory_text(texts, &Config { duration_secs, bitrate_mbps, ..Config::default() })]
        });
    }
    check("the widest time of a recording", true, &|_| {}, &|panel| told(panel).film = Some(Some(widest_recording(&panel.fonts))), &|texts| vec![film_label(texts, Some(widest_recording(&fonts(texts))))]);
    // One, and the number that is widest in any form. The walk shows 3.
    for many in [false, true] {
        let copies = |fonts: &Fonts, texts: &Texts, text: Text| if many { widest_copies(fonts, texts, text) } else { 1 };
        let counts = |text: Text| move |texts: &'static Texts| vec![texts.count(text, copies(&fonts(texts), texts, text) as u64, &[]), texts.get(Text::CancelCompressing).to_string()];
        let [left, wait] = [Text::CopiesLeft, Text::CopiesWait].map(|text| move |panel: &mut Panel| told(panel).copies = copies(&panel.fonts, panel.texts, text));
        check("copies while nothing runs", false, &|info| info.game = String::new(), &left, &counts(Text::CopiesLeft));
        check("copies that wait", true, &|_| {}, &wait, &counts(Text::CopiesWait));
    }

    // Why a setting cannot be used.
    check("a daemon from before the overlay", true, &|info| info.inputs = None, &same, &says(&[Text::RestartDaemonToUse]));
    check("no key reader", true, &|info| info.inputs = Some(false), &same, &says(&[Text::KeyReaderMissing]));
    check("no small copies", true, &|info| info.compress = false, &same, &says(if cfg!(windows) { &[Text::FfmpegMissing] } else { &[Text::RestartDaemonToUse] }));
    check("a daemon from before the languages", true, &|info| info.language = false, &|panel| panel.languages = true, &says(&[Text::RestartDaemonToUse]));
    let more = |panel: &mut Panel| panel.more = true;
    check("a daemon from before the colours", true, &|info| info.colors = false, &more, &says(&[Text::RestartDaemonToUse]));
    check("no key reader for the colours", true, &|info| info.inputs = Some(false), &more, &says(&[Text::KeyReaderMissing]));
    check("a daemon from before the phrase", true, &|info| info.voice = false, &more, &says(&[Text::RestartDaemonToUse]));

    // The page with more options.
    for (on, about) in [(false, &[Text::NotificationsKeptOut]), (true, &[Text::NotificationsLetIn])] {
        check(&format!("notifications, let in: {on}"), true, &|info| info.notifications = true, &|panel| (panel.more, panel.config.notifications_in_clips) = (true, on), &says(about));
    }
    check("no phrase is listened for", true, &|info| info.voice_problem = Some("1234".to_string()), &|panel| (panel.more, panel.config.voice_clip) = (true, true), &|texts| vec![texts.get(Text::Experimental).to_string(), "1234.".to_string()]);
    // A phrase lasts from 0.3 to 2 seconds, and is told to be short below 0.6.
    let secs = |texts: &Texts, text: Text, secs: f32| texts.fill(text, &[("secs", &texts.number(secs, 1))]);
    let short = |fonts: &Fonts, texts: &Texts| widest(fonts, Face::Regular, 13.0, [0.3, 0.4, 0.5, 0.59], |length| secs(texts, Text::PhraseKeptShort, length));
    let long = |fonts: &Fonts, texts: &Texts| widest(fonts, Face::Regular, 13.0, (6..=20).map(|tenths| tenths as f32 / 10.0), |length| secs(texts, Text::PhraseKept, length));
    let take = |texts: &Texts, text: Text, take: usize| texts.fill(text, &[("take", &take.to_string()), ("takes", &TAKES.to_string())]);
    let takes = |fonts: &Fonts, texts: &Texts, text: Text| widest(fonts, Face::Regular, 13.0, 1..=TAKES, |number| take(texts, text, number));
    let ready = |fonts: &Fonts, texts: &Texts, refused: Option<Refusal>| Spoken::Recording(Step::Ready { take: takes(fonts, texts, Text::TakeReady), refused });
    let get_ready = |texts: &Texts| take(texts, Text::TakeReady, takes(&fonts(texts), texts, Text::TakeReady));
    type Phrased<'a> = &'a dyn Fn(&Fonts, &'static Texts) -> Spoken;
    let phrases: [(&str, Phrased, Text, Shown); 8] = [
        ("missing", &|_, _| Spoken::Missing, Text::RecordPhrase, &says(&[Text::RecordAPhraseToUse])),
        ("short", &|fonts, texts| Spoken::Kept(short(fonts, texts)), Text::RecordAgain, &|texts| vec![secs(texts, Text::PhraseKeptShort, short(&fonts(texts), texts))]),
        ("kept", &|fonts, texts| Spoken::Kept(long(fonts, texts)), Text::RecordAgain, &|texts| vec![secs(texts, Text::PhraseKept, long(&fonts(texts), texts))]),
        ("a take comes", &|fonts, texts| ready(fonts, texts, None), Text::Cancel, &|texts| vec![get_ready(texts)]),
        ("a take was refused", &|fonts, texts| ready(fonts, texts, Some(Refusal::Other("1234".to_string()))), Text::Cancel, &|texts| vec![get_ready(texts), texts.fill(Text::TakeRefused, &[("why", "1234")])]),
        ("a take runs", &|fonts, texts| Spoken::Recording(Step::Speak { take: takes(fonts, texts, Text::TakeSpeak) }), Text::Cancel, &|texts| vec![take(texts, Text::TakeSpeak, takes(&fonts(texts), texts, Text::TakeSpeak))]),
        ("every take is kept", &|_, _| Spoken::Recording(Step::Done), Text::Cancel, &says(&[Text::PhraseRecorded])),
        ("failed", &|_, _| Spoken::Failed("1234".to_string()), Text::RecordPhrase, &|_| vec!["1234.".to_string()]),
    ];
    for (name, phrase, button, lines) in phrases {
        let shown = |texts: &'static Texts| [vec![texts.get(button).to_string()], lines(texts)].concat();
        check(&format!("the phrase, {name}"), true, &|_| {}, &|panel| (panel.more, panel.config.voice_clip, panel.phrase) = (true, true, phrase(&panel.fonts, panel.texts)), &shown);
    }

    // Each reason that a take does not count for. The number of them is the same
    // in every language.
    for (index, sample) in widest_refusals(&Fonts::new(), Texts::of(Lang::En)).iter().enumerate() {
        let refusal = |fonts: &Fonts, texts: &Texts| widest_refusals(fonts, texts)[index].clone();
        let name = format!("{sample:?}").split(' ').next().unwrap().to_string();
        let change = |panel: &mut Panel| {
            (panel.more, panel.config.voice_clip) = (true, true);
            panel.phrase = ready(&panel.fonts, panel.texts, Some(refusal(&panel.fonts, panel.texts)));
        };
        check(&format!("the phrase, a take was refused, {name}"), true, &|_| {}, &change, &|texts| vec![get_ready(texts), refused_take(texts, &refusal(&fonts(texts), texts))]);
    }

    // What stands beside the button that saves a clip.
    check("nothing to say", true, &|_| {}, &same, &says(&[Text::EscCloses]));
    // Every other note, beside the wider of the two buttons for a recording.
    let film = |panel: &mut Panel| told(panel).film = Some(widest_film(&panel.fonts, panel.texts));
    let with_film = |entries: &'static [Text]| move |texts: &'static Texts| [says(entries)(texts), vec![film_label(texts, widest_film(&fonts(texts), texts))]].concat();
    let drop = |panel: &mut Panel| {
        film(panel);
        (panel.applied.bitrate_mbps, panel.staged) = (bitrate_now(&panel.fonts, panel.texts), true);
    };
    check("changes to drop", true, &|_| {}, &drop, &|texts| vec![film_label(texts, widest_film(&fonts(texts), texts)), texts.get(Text::EscDropsChanges).to_string(), texts.fill(Text::BitrateNow, &[("n", &bitrate_now(&fonts(texts), texts).to_string())])]);
    for action in Action::ALL {
        let wait = |panel: &mut Panel| {
            film(panel);
            panel.capture = Some(action);
        };
        check(&format!("a key that waits: {action:?}"), true, &|_| {}, &wait, &with_film(&[Text::EscCancelsKey, Text::PressKeys]));
    }
    let press = |panel: &mut Panel, action: Action, mods: Mods, name: &str| {
        film(panel);
        panel.capture = Some(action);
        panel.input(Input::Key(KeyPress { key: Key::Other, mods, name: name.to_string() }));
    };
    check("no key at all", true, &|_| {}, &|panel| press(panel, Action::Save, Mods::default(), "?"), &with_film(&[Text::KeyCannotBeUsed]));
    check("a key for typing", true, &|_| {}, &|panel| press(panel, Action::Save, Mods::default(), "7"), &with_film(&[Text::KeyNeedsAModifier]));
    let taken = [
        (Action::Save, Text::KeyIsSave),
        (Action::Overlay, Text::KeyIsOverlay),
        (Action::Record, Text::KeyIsRecord),
        (Action::SaveShort, Text::KeyIsShort),
        (Action::SaveMedium, Text::KeyIsMedium),
        (Action::Screenshot, Text::KeyIsScreenshot),
    ];
    let combo = widest_combo();
    for (action, text) in taken {
        let change = |panel: &mut Panel| {
            panel.config.set_key(action, Some(&combo));
            press(panel, if action == Action::Save { Action::Overlay } else { Action::Save }, combo.mods, &combo.key());
            // Its own button has no room for the whole of it in any language.
            // This is about the note, which stays.
            panel.config.set_key(action, None);
        };
        check(&format!("a key that is taken: {action:?}"), true, &|_| {}, &change, &|texts| vec![texts.fill(text, &[("combo", &combo.to_string())]), film_label(texts, widest_film(&fonts(texts), texts))]);
    }

    // What came of an action. The number of them is the same in every language.
    for (index, sample) in widest_said(&Fonts::new(), Texts::of(Lang::En)).iter().enumerate() {
        let said = |fonts: &Fonts, texts: &Texts| widest_said(fonts, texts).swap_remove(index);
        let change = |panel: &mut Panel| {
            film(panel);
            panel.set_note(&said(&panel.fonts, panel.texts).english(), false);
        };
        let name = match sample {
            Said::CopiesCancelled(1) => "one copy".to_string(),
            Said::SmallCopy { original, .. } => format!("a small copy, the original {original:?}"),
            // Without the values, which the picture shows.
            said => format!("{said:?}").split("(\"").next().unwrap().replace(['(', ')'], " ").trim().to_string(),
        };
        check(&format!("said, {name}"), true, &|_| {}, &change, &|texts| vec![said(&fonts(texts), texts).sentence(texts), film_label(texts, widest_film(&fonts(texts), texts))]);
    }

    // A path without a space, which goes on after one of its folders.
    let one_word = || Said::SmallCopy { path: ONE_WORD.to_string(), megabytes: "10.0".to_string(), original: Original::Deleted };
    let change = |panel: &mut Panel| {
        film(panel);
        panel.set_note(&one_word().english(), false);
    };
    check("said, a path without a space", true, &|_| {}, &change, &|texts| vec![one_word().sentence(texts), film_label(texts, widest_film(&fonts(texts), texts))]);

    // What the daemon says in codes.
    for (name, full) in [("the widest status", true), ("the widest status of Windows", false)] {
        let change = |panel: &mut Panel| {
            let (state, secs) = widest_status(&panel.fonts, full);
            (told(panel).state, told(panel).buffered) = (Some(state), Some(secs));
        };
        check(name, true, &|_| {}, &change, &|texts| {
            let (state, secs) = widest_status(&fonts(texts), full);
            vec![state.sentence(texts, Some(secs)).unwrap()]
        });
    }
    let why = "1234 5678 ".repeat(16);
    for (name, state) in [("no game runs", Status::Idle), ("it starts", Status::Starting), ("a recording begins", Status::Begins), ("it cannot record", Status::Cannot(why.trim().to_string()))] {
        check(name, false, &|info| info.state = Some(state.clone()), &same, &|texts| vec![state.sentence(texts, None).unwrap()]);
    }
    // The widest keys on one button, and usual ones on all of them, which is what
    // a desktop that takes no keys from a program leads to.
    let states = ["taken", "refused", "for the config of Sway", "for the settings of the desktop", "used"];
    for (index, state) in states.into_iter().enumerate() {
        let usual = Action::ALL.into_iter().zip(1..).map(|(action, number)| (action, Combo::parse(&format!("ALT+F{number}")).unwrap().unwrap())).collect();
        for (name, keys) in [("the widest keys", vec![(Action::Save, combo.clone())]), ("every key", usual)] {
            let problem = |combo: &Combo| problems_of(combo, LONG_DESKTOP, LONG_COMMAND)[index].clone();
            let say = |info: &mut Info| {
                for (action, combo) in &keys {
                    info.keys[*action as usize] = format!("1 key {combo}: 1");
                    info.key_states[*action as usize] = Some(problem(combo));
                }
            };
            check(&format!("{name}, {state}"), true, &say, &same, &|texts| keys.iter().map(|(_, combo)| problem(combo).problem(texts, &combo.to_string()).unwrap()).collect());
        }
    }
}

/// A panel over `daemon` on a system that speaks `system`.
fn over(daemon: Daemon, system: Lang) -> Panel {
    let mut panel = Panel::with_system(Config::default(), system);
    panel.resize(1920.0, 1080.0);
    panel.set_daemon(daemon);
    panel
}

/// Presses a key that no other key is held with.
fn strike(panel: &mut Panel, key: Key) -> Vec<Effect> {
    panel.input(Input::Key(KeyPress { key, mods: Mods::default(), name: String::new() }))
}

/// Clicks the middle of a stop: the button of an open list, which shares its
/// control with the edge of that list.
fn click_stop(panel: &mut Panel, stop: Stop) -> Vec<Effect> {
    let rect = panel.scene.stop(stop).unwrap();
    let (fit, origin) = panel.placement();
    let (x, y) = (origin.0 + (rect.x + rect.w / 2.0) * fit, origin.1 + rect.middle() * fit);
    let mut effects = panel.input(Input::Press { x, y });
    effects.extend(panel.input(Input::Release { x, y }));
    effects
}

/// Whether the open list of languages has something to choose.
fn lists_languages(panel: &Panel) -> bool {
    panel.scene.hit_of(Control::Language(0)).is_some()
}

/// The row of the open list that is filled, as the one that is chosen.
fn marked_language(panel: &Panel) -> Option<usize> {
    let rect_of = |row: usize| panel.scene.hit_of(Control::Language(row)).unwrap();
    (0..=Lang::ALL.len()).find(|row| panel.scene.items.contains(&Item::Pill { rect: rect_of(*row), color: PINK }))
}

pub(super) fn check_choosing_a_language(daemon: Daemon) {
    let mut panel = over(daemon, Lang::De);
    assert_eq!(panel.lang(), Lang::De);
    assert_eq!(click(&mut panel, Control::Languages), []);
    assert_eq!(marked_language(&panel), Some(0));
    assert_eq!(click(&mut panel, Control::Language(1)), [Effect::Apply(Scope::InPlace)]);
    assert_eq!((panel.config.language.as_str(), panel.lang()), (Lang::ALL[0].code(), Lang::ALL[0]));
    assert_eq!(panel.to_write(Scope::InPlace).language, Lang::ALL[0].code());
    assert!(!lists_languages(&panel), "the list closed");
    // The same one again changes nothing, and closes the list too.
    click(&mut panel, Control::Languages);
    assert_eq!(marked_language(&panel), Some(1));
    assert_eq!(click(&mut panel, Control::Language(1)), []);
    assert!(!lists_languages(&panel));
    // Back to the language of the system.
    click(&mut panel, Control::Languages);
    assert_eq!(click(&mut panel, Control::Language(0)), [Effect::Apply(Scope::InPlace)]);
    assert_eq!((panel.config.language.as_str(), panel.lang()), ("system", Lang::De));
}

pub(super) fn check_the_entries_of_the_list(daemon: Daemon) {
    let mut panel = over(daemon, Lang::En);
    let before = texts(&panel);
    click(&mut panel, Control::Languages);
    let listed: Vec<String> = texts(&panel)[before.len()..].to_vec();
    let expected: Vec<&str> = std::iter::once("System language").chain(Lang::ALL.iter().map(|lang| lang.own_name())).collect();
    assert_eq!(listed, expected);
}

/// A daemon from before the choice is not given one, and the list says why.
pub(super) fn check_an_older_daemon_and_the_language(daemon: Daemon) {
    let Daemon::Running(info) = daemon else { unreachable!() };
    let mut panel = over(Daemon::Running(Info { language: false, ..info }), Lang::En);
    let before = texts(&panel);
    click(&mut panel, Control::Languages);
    assert!(!lists_languages(&panel));
    assert_eq!(texts(&panel)[before.len()..], ["Restart the daemon to use this"], "and nothing else");
    for key in [Key::Down, Key::Up, Key::Right, Key::Left] {
        assert_eq!(strike(&mut panel, key), []);
    }
    assert_eq!(panel.config.language, "system");
    // A press on the text closes it like one beside it.
    let list = panel.scene.hits[0];
    assert_eq!(list.0, Control::Languages);
    let (fit, origin) = panel.placement();
    let (x, y) = (origin.0 + (list.1.x + 8.0) * fit, origin.1 + list.1.middle() * fit);
    assert_eq!(panel.input(Input::Press { x, y }), []);
    assert_eq!(texts(&panel), before);
}

/// Until the daemon has said what it knows, there is nothing to open.
pub(super) fn check_no_list_before_the_daemon_answers(daemon: Daemon) {
    let mut panel = over(Daemon::Unknown, Lang::En);
    assert_eq!(click(&mut panel, Control::Languages), []);
    assert!(!panel.languages && panel.focus.is_none());
    assert!(!panel.scene.items.iter().any(|item| matches!(item, Item::List { .. })));
    panel.focus = Some(Stop::Language);
    assert_eq!(strike(&mut panel, Key::Right), []);
    assert_eq!(panel.config.language, "system");
    panel.set_daemon(daemon);
    assert!(!lists_languages(&panel), "it does not open by itself");
}

pub(super) fn check_the_language_keeps_what_waits(daemon: Daemon) {
    // A German system, so that choosing English changes the texts.
    let mut panel = over(daemon, Lang::De);
    click(&mut panel, Control::Codec(1));
    assert!(panel.staged, "a recording runs");
    click(&mut panel, Control::Languages);
    assert_eq!(click(&mut panel, Control::Language(1)), [Effect::Apply(Scope::InPlace)]);
    assert_eq!(panel.lang(), Lang::ALL[0]);
    assert!(panel.staged && panel.config.codec != panel.applied.codec);
    let written = panel.to_write(Scope::InPlace);
    assert_eq!((written.language.as_str(), &written.codec), (Lang::ALL[0].code(), &panel.applied.codec), "the staged codec is not written with it");
    // Dropping the staged settings leaves the language.
    click(&mut panel, Control::Discard);
    assert_eq!(panel.config.language, Lang::ALL[0].code());
}

pub(super) fn check_the_icon_is_on_both_pages(daemon: Daemon) {
    let mut panel = over(daemon, Lang::En);
    for _ in 0..2 {
        let [icon, more, close] = [Control::Languages, Control::More, Control::Close].map(|control| panel.scene.hit_of(control).unwrap());
        assert_eq!(icon, Rect::new(more.x - 10.0 - CONTROL, close.y, CONTROL, CONTROL));
        assert_eq!(panel.scene.stop(Stop::Language), Some(icon));
        assert!(panel.scene.items.contains(&Item::Translate { rect: icon.grown(-7.0) }));
        assert_eq!(click(&mut panel, Control::Languages), []);
        assert!(lists_languages(&panel));
        // The first press closes the list, the second one changes the page.
        click(&mut panel, Control::More);
        assert!(!lists_languages(&panel));
        click(&mut panel, Control::More);
    }
}

pub(super) fn check_the_list_stays_inside_the_panel(daemon: Daemon) {
    let Daemon::Running(info) = daemon else { unreachable!() };
    // With the languages to choose, and with the word why there are none.
    for language in [true, false] {
        let mut panel = over(Daemon::Running(Info { language, ..info.clone() }), Lang::En);
        let (height, icon) = (panel.scene.height, panel.scene.hit_of(Control::Languages).unwrap());
        click(&mut panel, Control::Languages);
        assert_eq!(panel.scene.height, height, "nothing moves");
        let list = panel.scene.items.iter().find_map(|item| if let Item::List { rect } = item { Some(*rect) } else { None }).unwrap();
        assert_eq!(list.y, icon.bottom() + 6.0);
        // Both edges on whole units, so that they are sharp.
        assert_eq!((list.x.fract(), list.right().fract()), (0.0, 0.0), "{list:?}");
        assert!((list.right() - icon.right()).abs() <= 1.0, "{list:?} under {icon:?}");
        assert!(list.x >= PAD && list.bottom() <= height - PAD, "{list:?}");
        for row in (0..=Lang::ALL.len()).filter(|_| language) {
            let rect = panel.scene.hit_of(Control::Language(row)).unwrap();
            assert!(rect.x >= list.x && rect.right() <= list.right() && rect.y >= list.y && rect.bottom() <= list.bottom(), "{row}: {rect:?}");
        }
    }
}

pub(super) fn check_a_press_beside_the_list(daemon: Daemon) {
    let mut panel = over(daemon, Lang::En);
    let before = panel.config.clone();
    for beside in [Stop::Save, Stop::Close, Stop::Language] {
        click(&mut panel, Control::Languages);
        assert!(lists_languages(&panel));
        assert_eq!(click_stop(&mut panel, beside), []);
        assert!(!lists_languages(&panel) && panel.config == before, "{beside:?}");
    }
    // Around the panel too, where a press closes the panel otherwise.
    click(&mut panel, Control::Languages);
    assert_eq!(panel.input(Input::Press { x: 1.0, y: 1.0 }), []);
    assert_eq!(panel.input(Input::Press { x: 1.0, y: 1.0 }), [Effect::Close]);
}

pub(super) fn check_a_language_with_no_daemon() {
    let mut panel = over(Daemon::NotRunning, Lang::En);
    click(&mut panel, Control::Languages);
    assert_eq!(click(&mut panel, Control::Language(1)), [Effect::Apply(Scope::InPlace)]);
    assert_eq!(panel.config.language, Lang::ALL[0].code());
}

pub(super) fn check_the_list_ends_the_wait_for_a_key(daemon: Daemon) {
    let mut panel = over(daemon, Lang::En);
    let before = panel.config.clone();
    click(&mut panel, Control::Key(Action::Save));
    assert!(panel.captures_keys());
    assert_eq!(click(&mut panel, Control::Languages), []);
    assert!(!panel.captures_keys() && lists_languages(&panel));
    assert_eq!(panel.config, before, "the key stays as it was");
    // Esc closes the list now, and is no answer to the wait.
    assert_eq!(strike(&mut panel, Key::Escape), []);
    assert!(!lists_languages(&panel) && panel.config == before);
    // A language chosen after the wait changes that and no key.
    click(&mut panel, Control::Languages);
    assert_eq!(click(&mut panel, Control::Language(1)), [Effect::Apply(Scope::InPlace)]);
    assert!(!panel.captures_keys());
    assert_eq!(panel.config, Config { language: Lang::ALL[0].code().to_string(), ..before });
}

pub(super) fn check_the_list_leaves_the_phrase(daemon: Daemon) {
    let mut panel = over(daemon, Lang::De);
    click(&mut panel, Control::More);
    click(&mut panel, Control::Voice(true));
    let phrase = Spoken::Recording(Step::Speak { take: 1 });
    panel.set_phrase(phrase.clone());
    assert_eq!(click(&mut panel, Control::Languages), []);
    assert_eq!(click(&mut panel, Control::Language(1)), [Effect::Apply(Scope::InPlace)], "and no word to stop");
    assert_eq!(panel.lang(), Lang::ALL[0]);
    assert!(panel.more && panel.phrase == phrase);
}

pub(super) fn check_the_keyboard_in_the_list_of_languages(daemon: Daemon) {
    let mut panel = over(daemon, Lang::En);
    panel.focus = Some(Stop::Language);
    assert_eq!(strike(&mut panel, Key::Enter), []);
    assert!(lists_languages(&panel));
    assert_eq!(strike(&mut panel, Key::Up), [], "nothing is above the first");
    assert_eq!(strike(&mut panel, Key::Down), [Effect::Apply(Scope::InPlace)]);
    assert_eq!(panel.config.language, Lang::ALL[0].code());
    assert!(lists_languages(&panel) && panel.focus == Some(Stop::Language), "it stays open");
    assert_eq!(strike(&mut panel, Key::Up), [Effect::Apply(Scope::InPlace)]);
    assert_eq!(panel.config.language, "system");
    assert_eq!(strike(&mut panel, Key::Escape), [], "closes the list, not the panel");
    assert!(!lists_languages(&panel));
    assert_eq!(strike(&mut panel, Key::Escape), [Effect::Close]);
}

pub(super) fn check_only_one_list_is_open(daemon: Daemon) {
    let Daemon::Running(mut info) = daemon else { unreachable!() };
    info.record = Some("always".to_string());
    info.displays = ["1234", "5678"].map(|name| Display { name: name.to_string(), label: name.to_string() }).to_vec();
    let mut panel = over(Daemon::Running(info), Lang::En);
    let open = |panel: &Panel| (panel.scene.hit_of(Control::Display(0)).is_some(), lists_languages(panel));
    // The button of the other list changes over to it at once.
    for (button, expected) in [(Stop::Display, (true, false)), (Stop::Language, (false, true)), (Stop::Display, (true, false)), (Stop::Display, (false, false))] {
        assert_eq!(click_stop(&mut panel, button), []);
        assert_eq!(open(&panel), expected, "{button:?}");
    }
}

/// Least space between two things that stand beside each other. The least in
/// English is 4.0, between two choices.
const APART: f32 = 4.0;

/// Keys in the order of `Action::ALL` that are nearly as wide as the button of
/// a key has room for: 105.8 of 106.0 units.
const LONG_KEYS: [&str; Action::COUNT] = ["SHIFT+SUPER+F1", "SHIFT+SUPER+F2", "SHIFT+SUPER+F3", "SHIFT+SUPER+F4", "SHIFT+SUPER+F5", "SHIFT+SUPER+F6"];

/// What the sum of many widths may be off by.
const SLACK: f32 = 0.1;

/// The texts of the panel, each with the place that its letters take, from the
/// accents to the tails.
fn placed_texts(panel: &Panel) -> Vec<(&str, Rect)> {
    let placed = |item| match item {
        &Item::Text { face, size, x, baseline, ref text, kana, ref levels, .. } => {
            let width = panel.fonts.width(face, size, Piece { text, kana, levels: levels.as_deref() });
            Some((text.as_str(), Rect::new(x, baseline - 0.9 * size, width, 1.15 * size)))
        }
        _ => None,
    };
    panel.scene.items.iter().filter_map(placed).collect()
}

/// Whether `text` is `entry` with something in each of its places.
fn fills(entry: &str, text: &str) -> bool {
    let place = entry.split_once('{').and_then(|(before, rest)| Some((before, rest.split_once('}')?.1)));
    match place {
        Some((before, after)) => text.strip_prefix(before).is_some_and(|rest| rest.char_indices().skip(1).any(|(at, _)| fills(after, &rest[at..]))),
        None => entry == text,
    }
}

/// Whether the last of `lines` was cut to fit. It was not when it ends a text
/// that is written with dots, by itself or with some of the lines before it.
fn is_cut(texts: &Texts, lines: &[&str]) -> bool {
    let whole = |first: usize| {
        let shown = put_together(&lines[first..]);
        Text::ALL.iter().flat_map(|entry| texts.forms(*entry)).any(|entry| entry.ends_with('…') && shown.iter().any(|text| fills(entry, text)))
    };
    lines.last().is_some_and(|text| text.ends_with('…')) && !(lines.len().saturating_sub(MOST_LINES)..lines.len()).any(whole)
}

/// Whether `text` is the beginning of a name that the daemon gives.
fn begins_a_name(panel: &Panel, text: &str) -> bool {
    let Daemon::Running(info) = &panel.daemon else { return false };
    let names = std::iter::once(&info.game).chain(&info.picked).chain(info.window.as_ref().map(|(_, name)| name)).chain(info.displays.iter().map(|display| &display.label));
    let kept = text.trim_end_matches('…').trim_end();
    // As `wrap` sets a name in either weight.
    let words = |name: &str| name.split(may_end_a_line).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ");
    let set = |name: &str, face: Face| panel.fonts.with_held_spaces(face, &words(name));
    !kept.is_empty() && names.into_iter().any(|name| [Face::Regular, Face::SemiBold].into_iter().any(|face| set(name, face).starts_with(kept)))
}

/// What of the panel does not fit as it does in English, one line for each.
/// With `names_are_long`, a name that the daemon gives may be cut.
fn misfits(panel: &Panel, english: &Panel, names_are_long: bool) -> Vec<String> {
    let mut faults = Vec::new();
    let height = panel.scene.height;
    if height != english.scene.height {
        faults.push(format!("the panel is {height} units tall, and the English one {}", english.scene.height));
    }
    let texts = placed_texts(panel);
    let shown: Vec<&str> = texts.iter().map(|(text, _)| *text).collect();
    for (index, text) in shown.iter().enumerate() {
        if text.is_empty() {
            faults.push("a text is empty".to_string());
        }
        if is_cut(panel.texts, &shown[..=index]) && !(names_are_long && begins_a_name(panel, text)) {
            faults.push(format!("{text:?} is cut"));
        }
    }

    // An open list covers what is below it.
    let covered = panel.scene.items.iter().any(|item| matches!(item, Item::List { .. }));
    // What stands in the panel by itself: each control with the text in it,
    // and each text that is in none.
    let inside = |rect: &Rect, control: &Rect| rect.x >= control.x + APART && rect.right() <= control.right() - APART && rect.y >= control.y && rect.bottom() <= control.bottom();
    let free = texts.iter().filter(|(_, rect)| !panel.scene.hits.iter().any(|(_, control)| inside(rect, control)));
    let mut things: Vec<(String, Rect)> = free.map(|(text, rect)| (format!("{text:?}"), *rect)).collect();
    for (control, rect) in &panel.scene.hits {
        let own: Vec<&str> = texts.iter().filter(|(_, text)| inside(text, rect)).map(|(text, _)| *text).collect();
        let name = own.iter().fold(format!("{control:?}"), |name, text| format!("{name} {text:?}"));
        if own.len() > 1 && !covered {
            faults.push(format!("{name} holds more than one text"));
        }
        things.push((name, *rect));
    }
    for (name, rect) in &things {
        if rect.x < PAD - SLACK || rect.right() > WIDTH - PAD + SLACK || rect.y < 0.0 || rect.bottom() > height {
            faults.push(format!("{name} leaves the panel: it spans {:.1} to {:.1}, and the margins are at {PAD} and {}", rect.x, rect.right(), WIDTH - PAD));
        }
    }
    if covered {
        return faults;
    }

    for (index, (name, rect)) in things.iter().enumerate() {
        for (other, there) in &things[index + 1..] {
            let level = rect.y < there.bottom() && there.y < rect.bottom();
            let between = (there.x - rect.right()).max(rect.x - there.right());
            if level && between < 0.0 {
                faults.push(format!("{name} runs into {other} by {:.1} units", -between));
            } else if level && between < APART - SLACK {
                faults.push(format!("{name} stands only {between:.1} units from {other}"));
            }
        }
    }
    // Between the two lines across the panel the settings are split over two
    // sides. A row may reach into the space between them, but not as far as
    // to be taken for one of the other side.
    let lines: Vec<f32> = panel.scene.items.iter().filter_map(|item| if let Item::Pill { rect, .. } = item { (rect.w == WIDTH - 2.0 * PAD).then_some(rect.y) } else { None }).collect();
    let [top, bottom] = lines[..] else {
        faults.push(format!("the lines across the panel are not two: {lines:?}"));
        return faults;
    };
    for (name, rect) in things.iter().filter(|(_, rect)| !panel.more && rect.y > top && rect.bottom() < bottom) {
        if rect.x < WIDTH / 2.0 && rect.right() > WIDTH / 2.0 {
            faults.push(format!("{name} crosses the middle between the two sides, which is at {}: it spans {:.1} to {:.1}", WIDTH / 2.0, rect.x, rect.right()));
        }
    }
    faults
}

/// Holds the panel to the room that the English one takes in the same state.
/// With `names_are_long`, a name that the daemon gives may be cut.
pub(super) fn fits_like_english(name: &str, panel: &Panel, english: &Panel, names_are_long: bool) {
    let faults = misfits(panel, english, names_are_long);
    assert!(faults.is_empty(), "{}", faults.iter().map(|fault| format!("\n{name}: {fault}")).collect::<String>());
}

/// What does not fit in the words of `texts`, in every walk and every state
/// beside them. A fault that shows in many of them is one line.
fn misfits_everywhere(texts: &'static Texts, config: &Config, panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) -> Vec<String> {
    let mut found: Vec<(String, Vec<String>)> = Vec::new();
    let mut look = |name: &str, panel: &Panel, english: &Panel| {
        for fault in misfits(panel, english, false) {
            match found.iter_mut().find(|(other, _)| *other == fault) {
                Some((_, names)) => names.push(name.to_string()),
                None => found.push((fault, vec![name.to_string()])),
            }
        }
    };
    for ((name, panel), (_, english)) in walks(texts, config, quiet).iter().zip(&walks(Texts::of(Lang::En), config, quiet)) {
        look(name, panel, english);
    }
    beside_walks(panel_in, quiet, &mut |name, made, _| look(name, &made(texts), &made(Texts::of(Lang::En))));
    let others = |names: &[String]| if names.len() > 1 { format!(" and {} more", names.len() - 1) } else { String::new() };
    found.iter().map(|(fault, names)| format!("{} {}{}: {fault}", texts.lang().code(), names[0], others(names))).collect()
}

/// Holds every language to the room of the English panel, and says of all of
/// them at once what does not fit.
pub(super) fn check_every_language_fits(config: &Config, panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    let found: Vec<String> = std::thread::scope(|scope| {
        let looks: Vec<_> = Lang::ALL.iter().map(|lang| scope.spawn(|| misfits_everywhere(Texts::of(*lang), config, panel_in, quiet))).collect();
        looks.into_iter().flat_map(|look| look.join().unwrap()).collect()
    });
    assert!(found.is_empty(), "\n{}", found.join("\n"));
}

/// The texts of a made-up file: `top` stands above the entries, each of `entries`
/// is a line, and the rest is English.
fn made_up(top: &str, entries: &[&str]) -> &'static Texts {
    Texts::made_up(Lang::De, &format!("decimal = \",\"\n{top}\n[text]\n{}\n", entries.join("\n")))
}

/// The panel in one of the walks.
fn walk(wanted: &str, texts: &'static Texts, quiet: fn(bool) -> Daemon) -> Panel {
    walks(texts, &quiet_config(), quiet).into_iter().find(|(name, _)| *name == wanted).unwrap().1
}

/// What `fits_like_english` says about a walk with the words of `texts`, or
/// nothing when it fits.
fn complaint(wanted: &str, texts: &'static Texts, quiet: fn(bool) -> Daemon) -> String {
    let (panel, english) = (walk(wanted, texts, quiet), walk(wanted, Texts::of(Lang::En), quiet));
    let held = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fits_like_english(&format!("made up {wanted}"), &panel, &english, false)));
    held.err().map_or(String::new(), |why| *why.downcast::<String>().unwrap())
}

pub(super) fn check_the_label_column_follows_the_language(quiet: fn(bool) -> Daemon) {
    let narrow = made_up("labels = 120", &[]);
    // The first control of each row, on both pages and both sides, and a line
    // below one.
    let rows = |panel: &Panel| -> Vec<(Stop, f32)> {
        let own = [Stop::Length, Stop::Language, Stop::More, Stop::Report, Stop::Close, Stop::Save, Stop::Film];
        panel.scene.stops.iter().filter(|(stop, rect)| !own.contains(stop) && !matches!(stop, Stop::Key(_)) && [PAD, RIGHT_SIDE].iter().any(|side| (rect.x - side - panel.texts.labels()).abs() < 5.0)).map(|(stop, rect)| (*stop, rect.x)).collect()
    };
    for name in ["recording", "more", "phrase", "compress", "displays"] {
        let (panel, english) = (walk(name, narrow, quiet), walk(name, Texts::of(Lang::En), quiet));
        let (moved, before) = (rows(&panel), rows(&english));
        assert!(before.len() >= 4, "{name}: {before:?}");
        assert_eq!(moved, before.iter().map(|(stop, x)| (*stop, x - 28.0)).collect::<Vec<_>>(), "{name}");
        for stop in [Stop::Close, Stop::Save] {
            assert_eq!(panel.scene.stop(stop), english.scene.stop(stop), "{name}");
        }
    }
    let note = |panel: &Panel| placed_texts(panel).iter().find(|(text, _)| text.starts_with("The next clip starts")).unwrap().1.x;
    assert_eq!(note(&walk("recording", narrow, quiet)), RIGHT_SIDE + 120.0);
}

pub(super) fn check_a_long_word_widens_the_close_button(quiet: fn(bool) -> Daemon) {
    let long = made_up("", &["close = \"Fenster schließen\""]);
    for name in ["recording", "more"] {
        let (panel, english) = (walk(name, long, quiet), walk(name, Texts::of(Lang::En), quiet));
        let [close, before] = [&panel, &english].map(|panel| panel.scene.stop(Stop::Close).unwrap());
        assert_eq!((before.right(), before.w), (WIDTH - PAD, 72.0));
        assert_eq!(close.right(), before.right());
        assert!((close.w - panel.fonts.width(Face::SemiBold, 14.0, "Fenster schließen") - 28.0).abs() < SLACK && close.w > 100.0, "{close:?}");
        // What is left of it moves along.
        for stop in [Stop::Report, Stop::More, Stop::Language] {
            let [now, before] = [&panel, &english].map(|panel| panel.scene.stop(stop).unwrap());
            assert!((before.x - now.x - (close.w - 72.0)).abs() < SLACK && now.w == before.w, "{stop:?}: {now:?}");
        }
        assert_eq!(complaint(name, long, quiet), "");
    }
    // A short word leaves it as wide as it is.
    assert_eq!(walk("recording", made_up("", &["close = \"Zu\""]), quiet).scene.stop(Stop::Close).unwrap().w, 72.0);
}

pub(super) fn check_a_long_word_widens_the_save_button(quiet: fn(bool) -> Daemon) {
    let long = made_up("", &["save_clip = \"Clip jetzt speichern\""]);
    let save = |texts: &'static Texts| walk("recording", texts, quiet).scene.stop(Stop::Save).unwrap();
    let panel = walk("recording", long, quiet);
    let wide = panel.scene.stop(Stop::Save).unwrap();
    assert_eq!(wide, Rect::new(PAD, wide.y, panel.fonts.width(Face::SemiBold, 15.0, "Clip jetzt speichern") + 58.0, 44.0));
    assert!(wide.w > 150.0);
    assert_eq!((save(Texts::of(Lang::En)).w, save(made_up("", &["save_clip = \"Los\""])).w), (128.0, 128.0));
    assert_eq!(complaint("recording", long, quiet), "");
}

pub(super) fn check_a_key_is_as_wide_in_every_language(quiet: fn(bool) -> Daemon) {
    let entries = ["save_clip_key", "short_clip", "panel_key", "medium_clip", "record_key", "screenshot"].map(|name| format!("{name} = \"Taste für Aufnahmen\""));
    let long = made_up("", &entries.each_ref().map(String::as_str));
    let [panel, english] = [long, Texts::of(Lang::En)].map(|texts| walk("recording", texts, quiet));
    for action in Action::ALL {
        let key = panel.scene.stop(Stop::Key(action)).unwrap();
        assert_eq!((key.w, Some(key)), (122.0, english.scene.stop(Stop::Key(action))), "{action:?}");
    }
    // The labels of English leave the space that they are meant to.
    for (_, label) in KEYS.into_iter().flatten() {
        let width = english.fonts.width(Face::SemiBold, 15.0, english.texts.get(label));
        assert!(width <= KEY_HALF - KEY_BUTTON - KEY_GAP, "{label:?}: {width}");
    }
}

pub(super) fn check_a_long_label_of_a_key_is_found(quiet: fn(bool) -> Daemon) {
    let fonts = Fonts::new();
    let width = |label: &str| fonts.width(Face::SemiBold, 15.0, label);
    let said = |label: &str| complaint("recording", made_up("", &[&format!("save_clip_key = \"{label}\"")]), quiet);
    // The half of a row leaves 102 units beside the button.
    for (label, room, fault) in [("Clips sichern", 88.0..92.0, None), ("Clip-Taste hier", 101.0..102.0, Some("stands only 0.3 units from")), ("Clip abspeichern", 110.0..118.0, Some("runs into"))] {
        assert!(room.contains(&width(label)), "{label}: {}", width(label));
        let said = said(label);
        match fault {
            Some(fault) => assert!(said.contains(&format!("\"{label}\" {fault} Key(Save) \"ALT + 1\"")), "{said}"),
            None => assert_eq!(said, ""),
        }
    }

    // What a key says is written smaller when it is long, and not left out.
    let words = |press: &str| made_up("", &[&format!("press_keys = \"{press}\"")]);
    let size = |press: &str| walk("key waits", words(press), quiet).scene.items.iter().find_map(|item| match item {
        Item::Text { size, text, .. } if text == press => Some(*size),
        _ => None,
    });
    assert_eq!((size("Drücken"), size("Tasten drücken")), (Some(14.0), Some(14.0)));
    assert_eq!(size("Taste nun drücken"), Some(12.0));
    assert_eq!(complaint("key waits", words("Taste nun drücken"), quiet), "");
    let said = complaint("key waits", words("Jetzt die neuen Tasten drücken"), quiet);
    assert!(said.contains("…\" is cut"), "{said}");
}

/// The longest keys that English shows whole are whole in every language, and
/// one that is not is found.
pub(super) fn check_long_keys_are_whole(panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    let mut seen = 0;
    beside_walks(panel_in, quiet, &mut |name, made, _| {
        if name != "the longest keys" {
            return;
        }
        seen += 1;
        let english = made(Texts::of(Lang::En));
        for texts in std::iter::once(Texts::of(Lang::En)).chain([made_up("labels = 160", &["save_clip_key = \"Taste für Aufnahmen\""])]) {
            let mut panel = made(texts);
            for (action, combo) in Action::ALL.into_iter().zip(LONG_KEYS) {
                let key = panel.scene.stop(Stop::Key(action)).unwrap();
                let shown = panel.scene.items.iter().find_map(|item| if let Item::Text { size, text, .. } = item { (text == combo).then_some(*size) } else { None });
                assert_eq!(shown, Some(12.0), "{combo}");
                // Hardly any room is left, so that a narrower button would cut it.
                let left = key.w - 16.0 - panel.fonts.width(Face::SemiBold, 12.0, combo);
                assert!((0.0..1.0).contains(&left), "{combo}: {left}");
            }
            for item in &mut panel.scene.items {
                if let Item::Text { text, .. } = item && text == LONG_KEYS[1] {
                    *text = "SHIFT+SUPER…".to_string();
                }
            }
            let faults = misfits(&panel, &english, false);
            assert!(faults.contains(&"\"SHIFT+SUPER…\" is cut".to_string()), "{faults:?}");
        }
    });
    assert_eq!(seen, 1);
}

pub(super) fn check_a_label_that_is_too_long_is_found(quiet: fn(bool) -> Daemon) {
    let label = "frame_rate = \"Bilder in der Sekunde\"";
    let said = complaint("recording", made_up("", &[label]), quiet);
    assert!(said.starts_with("\nmade up recording: ") && said.contains("\"Bilder in der Sekunde\"") && said.contains("Fps(30) \"30\""), "{said}");
    assert_eq!(said.lines().count(), 2, "and nothing else: {said}");
    assert_eq!(complaint("recording", made_up("labels = 160", &[label]), quiet), "");
    // One that only comes close is too long as well.
    let said = complaint("recording", made_up("labels = 152", &[label]), quiet);
    assert!(said.contains("\"Bilder in der Sekunde\" stands only "), "{said}");
}

pub(super) fn check_a_text_that_is_cut_is_found(quiet: fn(bool) -> Daemon) {
    let long = "Sag deinen Satz und Renver speichert einen Clip davon. ".repeat(6);
    let said = complaint("more", made_up("", &[&format!("say_your_phrase = \"{}\"", long.trim())]), quiet);
    assert!(said.contains("\nmade up more: \"") && said.contains("…\" is cut"), "{said}");
    // A text that is written with dots is not cut, on one line or on two.
    let dots = ["cancel = \"Abbrechen…\"", "say_your_phrase = \"Sag deinen Satz, und Renver speichert einen Clip. Dafür hört Renver auf das Mikrofon, solange die Aufnahme läuft…\""];
    let texts = made_up("", &dots);
    assert!(placed_texts(&walk("phrase", texts, quiet)).iter().any(|(text, _)| text.ends_with('…') && !dots[1].contains(&format!("\"{text}"))));
    assert_eq!(complaint("phrase", texts, quiet), "");
    // A no-break space in it changes nothing about that.
    let held = dots[1].replace("einen Clip", "einen\u{a0}Clip");
    assert_eq!(complaint("phrase", made_up("", &[dots[0], &held]), quiet), "");
    // Nor is one whose places are filled in, but it can be cut all the same.
    let sentence = "Sag deinen Satz jetzt bitte laut und deutlich in das Mikrofon, damit Renver ihn sich merken kann und später";
    for (speak, cut) in [("Runde {take} von {takes}…".to_string(), false), (format!("{sentence} erkennt, Runde {{take}} von {{takes}}…"), false), (format!("{sentence} {sentence} {sentence} {{take}} von {{takes}}…"), true)] {
        let texts = made_up("", &[&format!("take_speak = \"{speak}\"")]);
        let shown = walk("phrase", texts, quiet);
        assert!(placed_texts(&shown).iter().any(|(text, _)| text.ends_with('…')), "{speak}");
        assert_eq!(complaint("phrase", texts, quiet).contains("…\" is cut"), cut, "{speak}");
    }
}

/// The lines of a text are found as that text, and as no other.
pub(super) fn check_a_text_is_found_over_its_lines() {
    // Parted between characters, at a space, and both in one text.
    assert!(shows(&["下一个剪辑从", "这里开始。"], "下一个剪辑从这里开始。"));
    assert!(shows(&["Next clip starts", "here."], "Next clip starts here."));
    assert!(shows(&["保", "存", "好"], "保存 好"));
    // As `wrap` gives them.
    let fonts = Fonts::for_lang(Lang::ZhHans);
    let wrapped = |text: &str, held: &str| fonts.wrap(Face::Regular, 13.0, text, fonts.width(Face::Regular, 13.0, held) + 0.5, MOST_LINES);
    for (text, held, lines) in [("按 CTRL+F10 保存", "按 CTRL+F1", vec!["按", "CTRL+F10", "保存"]), ("按CTRL+F10 保存好", "CTRL+F10", vec!["按", "CTRL+F10", "保存好"])] {
        assert_eq!(wrapped(text, held), lines);
        assert!(shows(&lines, text), "{text}");
    }
    // Words that a space was between are not one word, and a space that is
    // inside a line counts.
    for (lines, other) in [(["ab", "c"], "a bc"), (["ab", "c"], "abc"), (["保存 好", "的"], "保存好的"), (["保存好", "的"], "保存 好的")] {
        assert!(!shows(&lines, other), "{lines:?}: {other}");
    }
    // No line starts with a full stop, unless a space was before it.
    assert_eq!(put_together(&["保存", "。"]), ["保存 。"]);
}

/// A text that is written with dots is not cut when it parts between
/// characters, and one that lost its end still is.
pub(super) fn check_dots_after_wide_lines_are_judged() {
    let texts = made_up("", &["cancel = \"下一个剪辑从 CTRL+F10 这里开始…\"", "say_your_phrase = \"第{take}次保存这个剪辑…\"", "apply = \"下一个剪辑从这里\""]);
    for whole in [vec!["下一个剪辑从 CTRL+F10 这里开始…"], vec!["下一个剪", "辑从", "CTRL+F10 这里", "开始…"], vec!["Save clip", "第12次保存", "这个剪辑…"]] {
        assert!(!is_cut(texts, &whole), "{whole:?}");
    }
    for cut in [vec!["下一个剪", "辑从", "CTRL+F10 这里", "开…"], vec!["下一个剪辑从", "这里…"], vec!["下一个剪辑从", "这里开始…"], vec!["第12次保存", "这个剪…"]] {
        assert!(is_cut(texts, &cut), "{cut:?}");
    }
}

pub(super) fn check_a_button_that_meets_another_is_found(quiet: fn(bool) -> Daemon) {
    // Both choices of the row grow to the right, up to the other side.
    let said = complaint("recording", made_up("", &["during_games = \"Nur solange eines deiner vielen Spiele im Vordergrund läuft\""]), quiet);
    assert!(said.contains("made up recording: ") && said.contains("Record(0) \"Nur solange") && said.contains("\"Short / medium\"") && said.contains(" runs into "), "{said}");
    // One that stops short of it still stands between the two sides.
    let said = complaint("recording", made_up("", &["during_games = \"Solange ein Spiel läuft, sonst nicht\""]), quiet);
    assert!(said.contains("Record(1) \"All the time\" crosses the middle between the two sides") && !said.contains("runs into"), "{said}");
    // The top row grows to the left, up to the name of the program.
    let said = complaint("recording", made_up("", &[&format!("report_a_bug = \"{}\"", "Fehler melden ".repeat(6).trim())]), quiet);
    assert!(said.contains("\"Renver\" runs into Languages"), "{said}");
    // And past it, up to the margin.
    let said = complaint("recording", made_up("", &[&format!("report_a_bug = \"{}\"", "Fehler melden ".repeat(14).trim())]), quiet);
    assert!(said.contains("Languages leaves the panel"), "{said}");
}

pub(super) fn check_a_taller_panel_is_found(quiet: fn(bool) -> Daemon) {
    // The warning takes a line more than in English. Which of the two it is
    // depends on whether the daemon says how much is in the buffer.
    let long = ["warn_restarts", "warn_restarts_length"].map(|name| format!("{name} = \"{}\"", "Damit beginnt die Aufnahme von vorn. ".repeat(6).trim()));
    let said = complaint("staged", made_up("", &[&long[0], &long[1]]), quiet);
    assert!(said.contains("made up staged: the panel is ") && said.contains(" units tall, and the English one "), "{said}");
}

pub(super) fn check_only_a_name_may_be_cut(quiet: fn(bool) -> Daemon) {
    let name = "A game with a name that is a lot longer than any row of the panel is wide, and then some more of it. ".repeat(3);
    let shown_as = |texts: &'static Texts, name: &str| {
        let mut panel = walk("copies", texts, quiet);
        let Daemon::Running(info) = panel.daemon.clone() else { unreachable!() };
        panel.set_daemon(Daemon::Running(Info { game: name.to_string(), window: Some((7, name.to_string())), ..info }));
        panel
    };
    let shown = |texts| shown_as(texts, &name);
    let english = shown(Texts::of(Lang::En));
    fits_like_english("long names", &english, &english, true);
    let faults = misfits(&english, &english, false);
    assert!(faults.len() == 2 && faults.iter().all(|fault| fault.starts_with("\"A game") && fault.ends_with("…\" is cut")), "{faults:?}");
    // A name can hold spaces that keep words together, drawn or not.
    let held = shown_as(Texts::of(Lang::En), &format!("A game at 10:30\u{202f}AM on\u{a0}{name}"));
    fits_like_english("long names", &held, &held, true);
    // The panel's own words are not a name.
    let cut = shown(made_up("", &[&format!("next_clip_starts_after_this = \"{}\"", "Der nächste Clip beginnt dort. ".repeat(12).trim())]));
    let faults = misfits(&cut, &english, true);
    assert!(faults.len() == 1 && faults.iter().all(|fault| fault.contains("Clip beginnt dort") && fault.ends_with("…\" is cut")), "{faults:?}");
}

/// The boxes for letters that no font has take room like any others.
pub(super) fn check_a_name_without_glyphs_fits(quiet: fn(bool) -> Daemon) {
    for name in ["🎮 Game", "เกม", "𠀀"] {
        for state in ["recording", "displays"] {
            let shown = |name: &str| {
                let mut panel = walk(state, Texts::of(Lang::En), quiet);
                let Daemon::Running(info) = panel.daemon.clone() else { unreachable!() };
                let displays = [("1234", name), ("5678", "5678")].map(|(name, label)| Display { name: name.to_string(), label: label.to_string() }).to_vec();
                panel.set_daemon(Daemon::Running(Info { game: name.to_string(), window: Some((7, name.to_string())), displays, record: Some("always".to_string()), ..info }));
                panel
            };
            let panel = shown(name);
            // The game and the window, and the display in its row and its list.
            let places = texts(&panel).iter().filter(|text| *text == name).count();
            assert_eq!(places, if state == "displays" { 4 } else { 3 }, "{name}, {state}");
            fits_like_english(&format!("{name}, {state}"), &panel, &shown("1234"), true);
        }
    }
}

/// 直 is written otherwise in Japanese than in Chinese.
pub(super) fn check_the_letters_follow_the_language(quiet: fn(bool) -> Daemon) {
    let made = |lang: Lang| Texts::made_up(lang, "decimal = \".\"\n[text]\n");
    let source = |panel: &Panel| panel.fonts.row(Face::Regular, 14.0, "直").glyphs[0].source;
    for (lang, family) in [(Lang::Ja, Family::Japanese), (Lang::ZhHans, Family::Chinese)] {
        assert_eq!(source(&walk("recording", made(lang), quiet)), (Some(family), Face::Regular));
    }
    // Back in English, a name is in the first font that has it.
    let japanese = walk("recording", made(Lang::Ja), quiet);
    assert_eq!(source(&speaking(japanese, Texts::of(Lang::En))), (Some(Family::Chinese), Face::Regular));
}

/// Archivo stays, and so does the font for the name of a game.
pub(super) fn check_a_change_of_language_reads_no_font_again(quiet: fn(bool) -> Daemon) {
    let mut panel = walk("recording", Texts::of(Lang::En), quiet);
    let Daemon::Running(info) = panel.daemon.clone() else { unreachable!() };
    panel.fonts = Fonts::on_a_shelf_of_their_own().followed_by(Lang::En);
    panel.set_daemon(Daemon::Running(Info { game: "録画".to_string(), ..info }));
    let before = panel.fonts.places();
    let sources: Vec<_> = before.iter().map(|(source, _)| *source).collect();
    assert_eq!(sources[..3], [Face::Regular, Face::SemiBold, Face::Wordmark].map(|face| (None, face)));
    assert!(sources.len() > 3, "the game's name needs another: {sources:?}");
    for lang in [Lang::De, Lang::En] {
        panel.config.language = lang.code().to_string();
        panel.rebuild();
        assert_eq!((panel.lang(), panel.fonts.places()), (lang, before.clone()));
    }
}

/// Every language's own name stands in the list of languages, so its first
/// opening reads a font for each writing system that has none yet.
pub(super) fn check_the_list_of_languages_reads_its_fonts_at_once(daemon: Daemon) {
    let mut panel = over(daemon, Lang::En);
    panel.fonts = Fonts::on_a_shelf_of_their_own().followed_by(Lang::En);
    panel.rebuild();
    let before = panel.fonts.places();
    let families: HashSet<Family> = Lang::ALL.iter().filter_map(|lang| Family::of(*lang)).collect();
    panel.fonts.gate().hold_until(families.len());
    click(&mut panel, Control::Languages);
    let gate = panel.fonts.gate();
    assert_eq!((gate.most(), gate.gave_up()), (families.len(), false));
    let read: HashSet<_> = panel.fonts.places().into_iter().filter(|place| !before.contains(place)).map(|(source, _)| source).collect();
    assert_eq!(read, families.into_iter().map(|family| (Some(family), Face::SemiBold)).collect(), "and no other font");
}

/// A Japanese name whose kana are cut off, in every place that a name has.
pub(super) fn check_a_name_that_is_cut_keeps_its_fonts(daemon: Daemon) {
    let Daemon::Running(info) = daemon else { unreachable!() };
    let name = format!("{}セレクション", "逆転裁判".repeat(40));
    let displays = [("1", name.as_str()), ("2", "2")].map(|(name, label)| Display { name: name.to_string(), label: label.to_string() }).to_vec();
    let mut panel = Panel::new(Config { record: "always".to_string(), monitor: Some("1".to_string()), ..Config::default() });
    panel.fonts = Fonts::on_a_shelf_of_their_own().followed_by(Lang::En);
    panel.resize(1920.0, 1080.0);
    panel.set_daemon(Daemon::Running(Info { game: name.clone(), status: name.clone(), window: Some((7, name.clone())), displays, monitor: Some("1".to_string()), record: Some("always".to_string()), ..info }));
    panel.set_note(&name, false);
    click(&mut panel, Control::Displays);
    painted(&mut panel, 1.0);
    let cut: Vec<String> = texts(&panel).into_iter().filter(|text| text.contains('逆') && !text.contains('セ')).collect();
    // The game, two lines each of the state and the note, the window, and the
    // display in its row and in the list.
    assert_eq!(cut.len(), 8, "{cut:?}");
    let families: HashSet<Family> = panel.fonts.places().into_iter().filter_map(|(source, _)| source.0).collect();
    assert_eq!(families, [Family::Japanese].into());
}

/// A line of an Arabic text runs from the right, also where it has nothing but
/// Latin words itself.
pub(super) fn check_a_line_is_drawn_in_the_order_of_the_whole_text(daemon: Daemon) {
    let mut panel = over(daemon, Lang::En);
    panel.set_note(&format!("احفظ{}", " ALT!".repeat(40)), false);
    let with = painted(&mut panel, 1.0).2;
    let mut found = 0;
    for item in &mut panel.scene.items {
        if let Item::Text { text, levels, .. } = item && text.starts_with("ALT!") {
            assert!(levels.take().is_some(), "{text}");
            found += 1;
        }
    }
    assert_eq!(found, 1, "the second line of the note");
    assert!(painted(&mut panel, 1.0).2 != with, "the last mark is on the left");
}

/// The daemon answers and the window is made while the fonts are read.
pub(super) fn check_nothing_waits_for_the_fonts_before_the_first_picture(daemon: Daemon) {
    let mut panel = Panel::with_system(Config::default(), Lang::ZhHans);
    let fonts = Fonts::on_a_shelf_of_their_own();
    let gate = fonts.gate();
    gate.close();
    panel.fonts = fonts.followed_by(Lang::ZhHans);
    panel.set_phrase(Spoken::Missing);
    panel.set_daemon(daemon.clone());
    panel.set_note("saved", false);
    assert!(!gate.gave_up(), "something needed a font");
    gate.open();
    panel.resize(1920.0, 1080.0);
    let mut usual = over(daemon, Lang::ZhHans);
    usual.set_note("saved", false);
    assert!(panel.scene == usual.scene);
}

/// Each of the two buttons for a window can stand beside either of the others.
pub(super) fn check_every_pair_of_buttons_is_judged(config: &Config, panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    let pairs: [(&[&str], &str); 2] = [
        (&["capture_until_it_closes = \"Aufnehmen\"", "stop_capturing = \"Aufnahme davon beenden\"", "detect_next_time = \"Nächstes Mal erkennen\""], "de a picked window that is new: Next \"Nächstes Mal erkennen\" crosses the middle"),
        (&["capture_until_it_closes = \"Aufnehmen bis zum Ende\"", "stop_detecting = \"Nicht mehr erkennen\""], "de a window that is known: Next \"Nicht mehr erkennen\" crosses the middle"),
    ];
    for (entries, fault) in pairs {
        let found = misfits_everywhere(made_up("", entries), config, panel_in, quiet);
        assert!(found.len() == 1 && found[0].starts_with(fault), "and nowhere else: {found:?}");
    }
}

/// The page with everything on it has no room for a line more.
pub(super) fn check_the_tallest_page_is_judged(config: &Config, panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    let entries = ["next_clip_starts_after_this = \"Der nächste Clip beginnt dort, wo dieser hier aufgehört hat.\"", "clips_can_overlap = \"Clips dürfen zum Teil dieselben Bilder und denselben Ton enthalten.\""];
    let found = misfits_everywhere(made_up("", &entries), config, panel_in, quiet);
    assert!(found.len() == 1 && found[0].starts_with("de everything on, and a clip that empties the buffer and 1 more: the panel is "), "{found:?}");
}

/// A warning that has room for its line with some lengths of the buffer, and
/// with others not, is found.
pub(super) fn check_the_widest_length_is_judged(config: &Config, panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    let fonts = Fonts::new();
    let lines = |warning: &str, secs: u32| {
        let length = length_text(Texts::of(Lang::En), secs);
        fonts.wrap(Face::Regular, 14.0, &warning.replace("{length}", &length), WIDTH - 2.0 * PAD, 3).len()
    };
    let most = widest_buffer(&fonts, Texts::of(Lang::En));
    // Letters are added until the line is full to less than the difference
    // between the two lengths.
    let start = "Das leert den Puffer mit {length} und beginnt von vorn. Speichere vorher einen Clip, damit nichts davon verloren geht, denn alles ist";
    let endings = (0..12).flat_map(|wide| (0..12).flat_map(move |narrow| (0..12).map(move |thin| format!("{}{}{}", "n".repeat(wide), "r".repeat(narrow), "i".repeat(thin)))));
    let warning = endings.map(|ending| format!("{start} {ending}weg.")).find(|warning| lines(warning, 95) == 1 && lines(warning, most) == 2).unwrap();
    assert_eq!([42, 60].map(|secs| lines(&warning, secs)), [1, 1]);
    for (entry, state) in [("warn_stops_length", "the mode stops it"), ("warn_restarts_length", "it starts over")] {
        let found = misfits_everywhere(made_up("", &[&format!("{entry} = \"{warning}\"")]), config, panel_in, quiet);
        assert!(found.len() == 1 && found[0].starts_with(&format!("de {state}, with the widest length: the panel is ")), "{found:?}");
    }
}

/// The value between the two buttons of `control`: its words, its size, and
/// how far its letters stay from the nearer button.
fn stepper_value(panel: &Panel, control: fn(i32) -> Control) -> (&str, f32, f32) {
    let mut buttons = [-1, 1].map(|by| panel.scene.hit_of(control(by)).unwrap_or_else(|| panic!("{:?} is not shown", control(by))));
    // Minus is the right one of them in a panel from the right.
    buttons.sort_by(|one, other| one.x.total_cmp(&other.x));
    let [left, right] = buttons;
    let sizes = panel.scene.items.iter().filter_map(|item| if let Item::Text { size, .. } = item { Some(*size) } else { None });
    let between = |rect: &Rect| rect.y < left.bottom() && left.y < rect.bottom() && (left.x..right.right()).contains(&(rect.x + rect.w / 2.0));
    let ((text, rect), size) = placed_texts(panel).into_iter().zip(sizes).find(|((_, rect), _)| between(rect)).unwrap_or_else(|| panic!("{:?} has no value", control(1)));
    (text, size, (rect.x - left.right()).min(right.x - rect.right()))
}

/// The two shorter clips, as the buttons of their lengths name them.
const CLIP_LENGTHS: [fn(i32) -> Control; 2] = [|by| Control::ClipLength(Clip::Short, by), |by| Control::ClipLength(Clip::Medium, by)];

pub(super) fn check_a_long_value_between_its_buttons_is_set_smaller(panel_in: fn(&'static Texts) -> Panel) {
    let speaking_russian = |minutes_secs: &str| {
        let entries = format!("length_secs = \"{{secs}} с\"\nlength_minutes_secs = \"{minutes_secs}\"");
        let mut panel = panel_in(Texts::made_up(Lang::Ru, &format!("decimal = \",\"\n[text]\n{entries}\n")));
        (panel.config.short_clip_secs, panel.config.medium_clip_secs) = (30, 284);
        panel.rebuild();
        panel
    };
    // 13 where that is enough, and 12 only where it is not.
    for (entry, shown, smaller) in [("{minutes} мин {secs} с", "4 мин 44 с", 13.0), ("{minutes} мин. {secs} с", "4 мин. 44 с", 12.0)] {
        let panel = speaking_russian(entry);
        let (text, size, apart) = stepper_value(&panel, CLIP_LENGTHS[1]);
        assert_eq!((text, size), (shown, smaller));
        assert!(apart >= APART - SLACK, "{text:?}: {apart} units from a button");
        let (text, size, _) = stepper_value(&panel, CLIP_LENGTHS[0]);
        assert_eq!((text, size), ("30 с", 14.0));
    }
}

/// Gives `look` every value that each stepper of `panel` can show: its words,
/// its size, and how far it stays from the nearer button.
fn every_stepper_value(panel: &mut Panel, mut look: impl FnMut(&str, f32, f32)) {
    let mut see = |panel: &Panel, control: fn(i32) -> Control| {
        let (text, size, apart) = stepper_value(panel, control);
        look(text, size, apart);
    };
    for secs in MIN_SECS..=MAX_SECS {
        (panel.config.short_clip_secs, panel.config.medium_clip_secs) = (secs, secs);
        panel.rebuild();
        CLIP_LENGTHS.into_iter().for_each(|control| see(panel, control));
    }
    for bitrate in 1..=MAX_BITRATE {
        panel.config.bitrate_mbps = bitrate;
        panel.rebuild();
        see(panel, Control::Bitrate);
    }
}

/// The English panel is painted as before, so none of its values gets smaller.
pub(super) fn check_english_keeps_the_size_of_every_value_between_its_buttons(panel_in: fn(&'static Texts) -> Panel) {
    every_stepper_value(&mut panel_in(Texts::of(Lang::En)), |text, size, _| assert_eq!(size, 14.0, "{text:?}"));
}

pub(super) fn check_every_value_keeps_its_distance_from_its_buttons(panel_in: fn(&'static Texts) -> Panel) {
    let look = |lang: Lang| {
        every_stepper_value(&mut panel_in(Texts::of(lang)), |text, size, apart| {
            assert!([14.0, 13.0, 12.0].contains(&size) && apart >= APART - SLACK, "{}: {text:?} at {size}, {apart} units from a button", lang.code());
        });
    };
    std::thread::scope(|scope| Lang::ALL.iter().for_each(|lang| drop(scope.spawn(|| look(*lang)))));
}

/// Every note at the bottom has to fit beside the wider of the two buttons of a
/// recording. That is the one that stops it here, and then the one that starts it.
pub(super) fn check_notes_are_judged_beside_the_wider_button(config: &Config, panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    let fonts = Fonts::new();
    let combo = widest_combo().to_string();
    let notes = [
        ("esc_cancels_key", "a key that waits: Save and "),
        ("esc_drops_changes", "changes to drop: \""),
        ("key_cannot_be_used", "no key at all: \""),
        ("key_needs_a_modifier", "a key for typing: \""),
        ("key_is_save", "a key that is taken: Save: \""),
        ("key_is_overlay", "a key that is taken: Overlay: \""),
        ("key_is_record", "a key that is taken: Record: \""),
        ("key_is_short", "a key that is taken: SaveShort: \""),
        ("key_is_medium", "a key that is taken: SaveMedium: \""),
        ("key_is_screenshot", "a key that is taken: Screenshot: \""),
    ];
    for (start, stop_is_wider) in [("Aufnehmen", true), ("Eine Aufnahme in eine Datei beginnen", false)] {
        let button = format!("start_recording = \"{start}\"");
        // The room for a note, from the panel itself.
        let room = |film: Option<u32>| {
            let mut panel = panel_in(made_up("", &[&button]));
            let Daemon::Running(mut said) = quiet(true) else { unreachable!() };
            said.film = Some(film);
            panel.set_daemon(Daemon::Running(said));
            panel.rebuild();
            WIDTH - PAD - panel.scene.stop(Stop::Film).unwrap().right() - 18.0
        };
        let (beside_start, beside_stop) = (room(None), room(Some(0)));
        assert_eq!(beside_stop < beside_start, stop_is_wider);
        let lines = |note: &str, room: f32| fonts.wrap(Face::Regular, 13.0, &note.replace("{combo}", &combo), room, 3).len();
        // Each has a word of its own, which is added until the note fits beside
        // the narrower button only.
        let word = |entry: &str| format!("Wort{}", notes.iter().position(|(other, _)| *other == entry).unwrap());
        let entries = notes.map(|(entry, _)| {
            let combo = if entry.starts_with("key_is_") { "{combo} " } else { "" };
            let mut longer = (1..60).map(|words| format!("{combo}{}", vec![word(entry); words].join(" ")));
            let note = longer.find(|note| lines(note, beside_start.max(beside_stop)) == 2 && lines(note, beside_start.min(beside_stop)) == 3).unwrap();
            format!("{entry} = \"{note}\"")
        });
        // The English line about a copy is too long beside the wide button.
        let short = "said_small_copy_kept = \"{path} ({size})\"";
        let entries: Vec<&str> = entries.iter().map(String::as_str).chain([button.as_str(), short]).collect();
        let found = misfits_everywhere(made_up("", &entries), config, panel_in, quiet);
        for (entry, state) in notes {
            // Two of the walks show a note beside the button that starts one.
            let state = match (entry, stop_is_wider) {
                ("esc_cancels_key", false) => "key waits and ",
                ("esc_drops_changes", false) => "staged and ",
                _ => state,
            };
            let its = found.iter().filter(|line| line.contains(&word(entry)) && line.ends_with("…\" is cut")).collect::<Vec<_>>();
            assert!(its.len() == 1 && its[0].starts_with(&format!("de {state}")), "{start}, {entry}: {found:#?}");
        }
        assert_eq!(found.len(), notes.len(), "{start}: {found:#?}");
    }
}

/// A panel without its two lines is a fault like the others.
pub(super) fn check_missing_lines_are_a_fault(quiet: fn(bool) -> Daemon) {
    let (mut panel, english) = (walk("recording", Texts::of(Lang::En), quiet), walk("recording", Texts::of(Lang::En), quiet));
    panel.scene.items.retain(|item| !matches!(item, Item::Pill { rect, .. } if rect.h == 1.0));
    assert_eq!(misfits(&panel, &english, false), ["the lines across the panel are not two: []"]);
}

/// What only some states show is looked at in every language too.
pub(super) fn check_a_state_beside_the_walks_is_judged(config: &Config, panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    let entries = ["screen_as_unsupported = \"Ganzer Bildschirm, weil dieser Desktop kein einzelnes Fenster aufnehmen kann\"", "frame_rate = \"Bilder in der Sekunde\""];
    let found = misfits_everywhere(made_up("", &entries), config, panel_in, quiet);
    assert!(found.iter().any(|line| line.starts_with("de unsupported and 1 more: \"Ganzer Bildschirm")), "{found:?}");
    assert_eq!(found.iter().filter(|line| line.contains("\"Bilder in der Sekunde\"")).count(), 1, "one line for all of them: {found:?}");
    assert!(found.iter().any(|line| line.starts_with("de recording and ") && line.contains("\"Bilder in der Sekunde\"")), "{found:?}");
}

/// The characters of `text` that none of `fonts` has, each of them once.
fn undrawable(fonts: &Fonts, text: &str) -> Vec<char> {
    let mut missing = Vec::new();
    for character in text.chars() {
        let drawn = fonts.shows(character.encode_utf8(&mut [0; 4]));
        if !drawn && !missing.contains(&character) {
            missing.push(character);
        }
    }
    missing
}

/// What is said of a character of an entry that cannot be drawn.
fn missing_line(code: &str, entry: &str, character: char) -> String {
    format!("{code} {entry}: '{character}' U+{:04X}", u32::from(character))
}

pub(super) fn check_a_character_without_a_glyph_is_named() {
    let fonts = Fonts::new();
    assert_eq!(undrawable(&fonts, "Clip 文"), ['文']);
    assert_eq!(undrawable(&fonts, "Guardar clip ¿ñ?"), []);
    for (lang, text) in [(Lang::Ru, "Клип: 30 с"), (Lang::ZhHans, "保存 clip。"), (Lang::Ja, "クリップを保存"), (Lang::Ko, "클립 저장"), (Lang::Ar, "حفظ 30")] {
        assert_eq!(undrawable(&Fonts::for_lang(lang), text), [], "{text}");
        assert_eq!(undrawable(&Fonts::for_lang(lang), &format!("{text}🎮ก🎮")), ['🎮', 'ก'], "{text}");
    }
    assert_eq!(missing_line("pl", "save_clip", 'ł'), "pl save_clip: 'ł' U+0142");
}

/// Holds every language to the fonts that the panel has for it, and says of all
/// of them at once what cannot be drawn.
pub(super) fn check_every_character_has_a_glyph() {
    let mut lines: Vec<String> = Vec::new();
    for lang in Lang::ALL {
        let fonts = Fonts::for_lang(*lang);
        let texts = Texts::of(*lang);
        let entries = Text::ALL.iter().flat_map(|text| texts.forms(*text).into_iter().map(|form| (text.name().to_string(), form)));
        // The list of languages shows each name, whatever the panel speaks.
        let names = Lang::ALL.iter().map(|other| (format!("own_name of {}", other.code()), other.own_name()));
        for (entry, shown) in entries.chain(names) {
            for character in undrawable(&fonts, shown) {
                let line = missing_line(lang.code(), &entry, character);
                // Two forms of an entry can lack the same one.
                if !lines.contains(&line) {
                    lines.push(line);
                }
            }
        }
    }
    assert!(lines.is_empty(), "\n{}", lines.join("\n"));
}

/// `made` gives the walks in the words of the texts that it is given.
pub(super) fn check_the_pictures_are_named(made: impl Fn(&'static Texts) -> Vec<(&'static str, Panel)>) {
    // Where `TMPDIR` says, on Linux.
    let folder = std::env::temp_dir().join(format!("renver-pictures-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);

    let why = write_pictures(&folder, Some("xx"), &made).unwrap_err();
    let codes: Vec<&str> = Lang::ALL.iter().map(|lang| lang.code()).collect();
    assert!(why.contains("\"xx\"") && why.ends_with(&codes.join(", ")), "{why}");
    assert!(!folder.exists(), "nothing is written");

    write_pictures(&folder, Some("en"), &made).unwrap();
    let mut written: Vec<String> = std::fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    written.sort();
    std::fs::remove_dir_all(&folder).unwrap();
    let mut expected = ["recording", "idle", "no daemon", "old daemon", "more", "more old daemon", "staged", "copies", "key waits", "phrase", "compress", "film", "displays", "languages"].map(|walk| format!("en-{walk}.png"));
    expected.sort();
    assert_eq!(written, expected);
}

/// Writes every walk of every language as a PNG picture into `folder`, or those
/// of the language with the code `only`. `made` gives the walks in the words of
/// the texts that it is given.
pub(super) fn write_pictures(folder: &std::path::Path, only: Option<&str>, made: impl Fn(&'static Texts) -> Vec<(&'static str, Panel)>) -> Result<(), String> {
    let languages = chosen(only)?;
    std::fs::create_dir_all(folder).unwrap();
    for lang in languages {
        for (name, mut panel) in made(Texts::of(lang)) {
            let (width, height, pixels, _) = painted(&mut panel, 1.0);
            let pixels = over_game(width, height, &pixels).flat_map(|[red, green, blue]| [red, green, blue, 255]).collect();
            let picture = crate::png::Picture { width, height, stride: width * 4, order: crate::png::Order::Rgba, pixels };
            crate::png::write(&picture, &folder.join(format!("{}-{name}.png", lang.code()))).unwrap();
        }
    }
    Ok(())
}

/// Every language, or the one with the code `only`.
fn chosen(only: Option<&str>) -> Result<Vec<Lang>, String> {
    let languages: Vec<Lang> = Lang::ALL.iter().copied().filter(|lang| only.is_none_or(|code| lang.code() == code)).collect();
    if languages.is_empty() {
        let codes: Vec<&str> = Lang::ALL.iter().map(|lang| lang.code()).collect();
        return Err(format!("\"{}\" is no language; there are: {}", only.unwrap_or_default(), codes.join(", ")));
    }
    Ok(languages)
}

/// A state beside the walks that draws a text that no picture before it drew.
pub(super) struct StatePicture {
    /// Its place among all the states beside the walks, counted from 1.
    number: usize,
    name: String,
    panel: Panel,
    /// The texts that it is the first to show.
    texts: Vec<String>,
}

impl StatePicture {
    fn file_name(&self, code: &str) -> String {
        let name: String = self.name.chars().filter(|character| character.is_ascii_alphanumeric() || " -_".contains(*character)).collect();
        format!("{code}-{:03}-{name}.png", self.number)
    }
}

/// The states beside the walks to look at, in the words of `texts`, after the
/// pictures of `walks`.
fn state_pictures(texts: &'static Texts, walks: &[(&str, Panel)], panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) -> Vec<StatePicture> {
    let mut drawn: HashSet<String> = walks.iter().flat_map(|(_, panel)| placed_texts(panel)).map(|(text, _)| text.to_string()).collect();
    let (mut number, mut pictures) = (0, Vec::new());
    beside_walks(panel_in, quiet, &mut |name, made, _| {
        number += 1;
        let panel = made(texts);
        let new: Vec<String> = placed_texts(&panel).into_iter().filter(|(text, _)| drawn.insert(text.to_string())).map(|(text, _)| text.to_string()).collect();
        if !new.is_empty() {
            pictures.push(StatePicture { number, name: name.to_string(), panel, texts: new });
        }
    });
    pictures
}

/// A line for each picture: its file, and the texts that it is the first to show.
fn index_of(code: &str, pictures: &[StatePicture]) -> String {
    let line = |picture: &StatePicture| {
        let texts: Vec<String> = picture.texts.iter().map(|text| format!("\"{text}\"")).collect();
        format!("{}\t{}\n", picture.file_name(code), texts.join("  "))
    };
    pictures.iter().map(line).collect()
}

/// Around the panel in the picture of a state.
const BORDER: f32 = 16.0;

/// The part of a surface that the picture of a state keeps, at a scale of 1.0:
/// left, top, right and bottom.
fn cut_to_panel(panel: &Panel) -> [usize; 4] {
    let (fit, origin) = panel.placement();
    let from = |at: f32| (at - BORDER).floor().max(0.0) as usize;
    let to = |at: f32, most: f32| (at + BORDER).ceil().min(most) as usize;
    [from(origin.0), from(origin.1), to(origin.0 + WIDTH * fit, panel.surface.0), to(origin.1 + panel.scene.height * fit, panel.surface.1)]
}

/// Writes `pictures` and the index of them into `folder`.
fn write_states(folder: &std::path::Path, code: &str, pictures: &mut [StatePicture]) {
    std::fs::create_dir_all(folder).unwrap();
    for picture in pictures.iter_mut() {
        let file = picture.file_name(code);
        let [left, top, right, bottom] = cut_to_panel(&picture.panel);
        let (width, height, pixels, _) = painted(&mut picture.panel, 1.0);
        // The stand-in for a game is that of the whole surface, as in the walks.
        let colours: Vec<[u8; 3]> = over_game(width, height, &pixels).collect();
        let pixels = colours.chunks(width).take(bottom).skip(top).flat_map(|row| &row[left..right]).flat_map(|&[red, green, blue]| [red, green, blue, 255]).collect();
        let cut = crate::png::Picture { width: right - left, height: bottom - top, stride: (right - left) * 4, order: crate::png::Order::Rgba, pixels };
        crate::png::write(&cut, &folder.join(file)).unwrap();
    }
    std::fs::write(folder.join(format!("{code}.txt")), index_of(code, pictures)).unwrap();
}

/// Writes into `folder`/states what the walks of `write_pictures` leave unseen:
/// a picture of each state beside them that is the first to draw some text, and
/// an index to search for a text, for every language or the one with the code
/// `only`.
pub(super) fn write_state_pictures(folder: &std::path::Path, only: Option<&str>, made: impl Fn(&'static Texts) -> Vec<(&'static str, Panel)>, panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) -> Result<(), String> {
    for lang in chosen(only)? {
        let texts = Texts::of(lang);
        let mut pictures = state_pictures(texts, &made(texts), panel_in, quiet);
        write_states(&folder.join("states"), lang.code(), &mut pictures);
    }
    Ok(())
}

/// `made` gives the walks in the words of the texts that it is given.
pub(super) fn check_the_state_pictures(made: impl Fn(&'static Texts) -> Vec<(&'static str, Panel)>, panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    let mut names = Vec::new();
    beside_walks(panel_in, quiet, &mut |name, _, _| names.push(name.to_string()));

    let lists = [Lang::En, Lang::De].map(|lang| {
        let texts = Texts::of(lang);
        let walked: HashSet<String> = made(texts).iter().flat_map(|(_, panel)| placed_texts(panel)).map(|(text, _)| text.to_string()).collect();
        let pictures = state_pictures(texts, &made(texts), panel_in, quiet);

        let index = index_of(lang.code(), &pictures);
        let (mut files, mut listed) = (HashSet::new(), HashSet::new());
        assert_eq!(index.lines().count(), pictures.len());
        for (line, picture) in index.lines().zip(&pictures) {
            let (file, shown) = line.split_once('\t').unwrap();
            assert_eq!(names[picture.number - 1], picture.name);
            assert!(file.starts_with(&format!("{}-{:03}-", lang.code(), picture.number)), "{file}");
            assert!(files.insert(file.to_string()), "{file} is there twice");
            for text in shown.strip_prefix('"').unwrap().strip_suffix('"').unwrap().split("\"  \"") {
                assert!(!walked.contains(text), "{file}: a walk shows {text:?}");
                assert!(listed.insert(text.to_string()), "{file}: {text:?} is listed twice");
            }
        }
        beside_walks(panel_in, quiet, &mut |name, made, _| {
            for (text, _) in placed_texts(&made(texts)) {
                assert!(walked.contains(text) || listed.contains(text), "{name}: no picture shows {text:?}");
            }
        });
        pictures
    });
    let [english, german] = &lists;
    for one in english {
        // Two states can have one name.
        if names.iter().filter(|name| **name == one.name).count() == 1 {
            assert!(german.iter().all(|other| other.name != one.name || other.number == one.number), "{}", one.name);
        }
    }
    // A sentence can take more lines than one, which the index names one by one.
    let [mut english, _] = lists;
    let all = index_of("en", &english).replace("\"  \"", " ");
    for sentence in ["Whole screen: this desktop cannot record one window", "Kept out of a fullscreen game. The video stands still for a moment."] {
        assert!(all.contains(sentence), "{sentence:?} is not in {all}");
    }

    // Where `TMPDIR` says, on Linux.
    let folder = std::env::temp_dir().join(format!("renver-states-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let why = write_state_pictures(&folder, Some("xx"), &made, panel_in, quiet).unwrap_err();
    assert!(why.contains("\"xx\""), "{why}");
    assert!(!folder.exists(), "nothing is written");

    // Painting every one takes the suite much longer; three show how it is done.
    let written = &mut english[..3];
    write_states(&folder, "en", written);
    let mut found: Vec<String> = std::fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    found.sort();
    let index = std::fs::read_to_string(folder.join("en.txt")).unwrap();
    assert_eq!(index, index_of("en", written));
    let mut expected: Vec<String> = index.lines().map(|line| line.split_once('\t').unwrap().0.to_string()).chain(["en.txt".to_string()]).collect();
    expected.sort();
    assert_eq!(found, expected);
    for picture in written.iter() {
        let data = std::fs::read(folder.join(picture.file_name("en"))).unwrap();
        // The width and the height stand at the start of the first chunk.
        let [width, height] = [16, 20].map(|at| u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as f32);
        let (fit, origin) = picture.panel.placement();
        let [left, top, right, bottom] = cut_to_panel(&picture.panel).map(|at| at as f32);
        assert_eq!([width, height], [right - left, bottom - top]);
        assert!(width < 1920.0 && height < 1080.0, "{width} by {height}");
        assert!(left <= origin.0 && top <= origin.1 && right >= origin.0 + WIDTH * fit && bottom >= origin.1 + picture.panel.scene.height * fit, "{}", picture.name);
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A rectangle as it stands once the panel is turned round.
fn turned(rect: Rect) -> Rect {
    Rect::new(WIDTH - rect.x - rect.w, rect.y, rect.w, rect.h)
}

/// The panel of `panel_in` in the made-up words, from the left and from the
/// right, after `change`.
fn both_ways(panel_in: fn(&'static Texts) -> Panel, change: impl Fn(&mut Panel)) -> [Panel; 2] {
    [Texts::pseudo(), Texts::pseudo_rtl()].map(|texts| {
        let mut panel = panel_in(texts);
        change(&mut panel);
        panel.rebuild();
        panel
    })
}

/// The place of a text that the panel shows once.
fn place_of(panel: &Panel, wanted: &str) -> Rect {
    let places: Vec<Rect> = placed_texts(panel).into_iter().filter(|(text, _)| *text == wanted).map(|(_, rect)| rect).collect();
    let [place] = places[..] else { panic!("{wanted:?} is there {} times", places.len()) };
    place
}

fn assert_near(found: f32, wanted: f32, what: &str) {
    assert!((found - wanted).abs() < 0.01, "{what}: {found} and not {wanted}");
}

pub(super) fn check_the_turned_panel(config: &Config, quiet: fn(bool) -> Daemon) {
    for ((name, left), (_, right)) in walks(Texts::pseudo(), config, quiet).iter().zip(&walks(Texts::pseudo_rtl(), config, quiet)) {
        assert_eq!(left.scene.height, right.scene.height, "{name}");
        assert_eq!(left.scene.items.len(), right.scene.items.len(), "{name}");
        assert_eq!(left.scene.hits.len(), right.scene.hits.len(), "{name}");
        for ((control, here), (other, there)) in left.scene.hits.iter().zip(&right.scene.hits) {
            assert_eq!(control, other, "{name}");
            // The small screen and the swatches move as blocks.
            if !matches!(control, Control::Position | Control::Color(..)) {
                assert_eq!(turned(*here), *there, "{name}: {control:?}");
            }
        }
        for ((stop, here), (other, there)) in left.scene.stops.iter().zip(&right.scene.stops) {
            assert_eq!(stop, other, "{name}");
            assert_eq!(turned(*here), *there, "{name}: {stop:?}");
        }
    }
}

pub(super) fn check_a_click_on_a_turned_control(panel_in: fn(&'static Texts) -> Panel) {
    for control in [Control::Fps(120), Control::Bitrate(1), Control::Track(Track::Mic), Control::More, Control::Languages, Control::Save] {
        let (mut left, mut right) = (panel_in(Texts::pseudo()), panel_in(Texts::pseudo_rtl()));
        assert_eq!(click(&mut left, control), click(&mut right, control), "{control:?}");
        assert_eq!(left.config, right.config, "{control:?}");
        assert_eq!((left.more, left.languages), (right.more, right.languages), "{control:?}");
    }
}

pub(super) fn check_the_slider_from_the_right(panel_in: fn(&'static Texts) -> Panel) {
    let mut panel = panel_in(Texts::pseudo_rtl());
    let slider = panel.scene.hit_of(Control::Length).unwrap();
    let (fit, origin) = panel.placement();
    let at = |x: f32| (origin.0 + x * fit, origin.1 + slider.middle() * fit);
    let (x, y) = at(slider.right() - KNOB / 2.0);
    panel.input(Input::Press { x, y });
    assert_eq!(panel.config.duration_secs, MIN_SECS);
    let knob = |panel: &Panel| panel.scene.items.iter().find_map(|item| if let Item::Pill { rect, .. } = item { (rect.w == KNOB && rect.h == KNOB).then_some(*rect) } else { None }).unwrap();
    assert_near(knob(&panel).right(), slider.right(), "the knob at the shortest length");
    // A drag to the left raises the length, and the knob stays below the pointer.
    let (x, y) = at(slider.x + slider.w / 4.0);
    panel.input(Input::PointerMove { x, y });
    assert!(panel.config.duration_secs > (MIN_SECS + MAX_SECS) / 2, "{}", panel.config.duration_secs);
    let middle = knob(&panel).x + KNOB / 2.0;
    assert!((middle - (slider.x + slider.w / 4.0)).abs() < 5.0, "{middle}");
    let (x, y) = at(slider.x);
    panel.input(Input::PointerMove { x, y });
    assert_eq!(panel.config.duration_secs, MAX_SECS);
    panel.input(Input::Release { x, y });

    panel.config.duration_secs = MIN_SECS;
    panel.focus = Some(Stop::Length);
    strike(&mut panel, Key::Left);
    assert_eq!(panel.config.duration_secs, MIN_SECS + STEP_SECS);
    strike(&mut panel, Key::Right);
    assert_eq!(panel.config.duration_secs, MIN_SECS);
    // The wheel turns as it did, and so do the keys for the two ends.
    panel.input(Input::Scroll { x, y, steps: 2 });
    assert_eq!(panel.config.duration_secs, MIN_SECS + 2 * STEP_SECS);
    strike(&mut panel, Key::End);
    assert_eq!(panel.config.duration_secs, MAX_SECS);
    strike(&mut panel, Key::Home);
    assert_eq!(panel.config.duration_secs, MIN_SECS);
}

/// Whether `input` had the scene built again: a mark that is put into the scene
/// is gone from the new one.
fn builds(panel: &mut Panel, input: Input) -> bool {
    let mark = Item::Arrow { x: -1.0, y: -1.0, up: true };
    panel.scene.items.push(mark.clone());
    panel.input(input);
    let kept = panel.scene.items.last() == Some(&mark);
    if kept {
        panel.scene.items.pop();
    }
    !kept
}

pub(super) fn check_a_movement_that_changes_nothing_builds_nothing(panel_in: fn(&'static Texts) -> Panel) {
    for lang in [Lang::En, Lang::Ar] {
        let mut panel = panel_in(Texts::of(lang));
        let to = |(x, y): (f32, f32), by: f32| Input::PointerMove { x: x + by, y };
        let (save, slider) = (middle(&panel, Control::Save), middle(&panel, Control::Length));
        assert!(builds(&mut panel, to(save, 0.0)), "{lang:?}: onto a control");
        assert!(!builds(&mut panel, to(save, 3.0)), "{lang:?}: over the same control");
        // The game beside the panel.
        assert!(builds(&mut panel, to((1.0, 1.0), 0.0)), "{lang:?}: off a control");
        assert!(!builds(&mut panel, to((1.0, 1.0), 3.0)), "{lang:?}: over the game");
        // The very middle lies between two lengths.
        panel.input(Input::Press { x: slider.0 + 3.0, y: slider.1 });
        assert!(!builds(&mut panel, to(slider, 4.0)), "{lang:?}: a drag to the same length");
        assert!(builds(&mut panel, to(slider, 60.0)), "{lang:?}: a drag to another length");
    }
}

pub(super) fn check_the_scene_follows_the_pointer(panel_in: fn(&'static Texts) -> Panel) {
    // Moves over the whole panel and past its edges. Gives back how often that
    // changed the scene, which has to be the one a new build gives each time.
    let sweep = |panel: &mut Panel, what: &str| {
        let (fit, origin) = panel.placement();
        let (width, height) = (WIDTH * fit, panel.scene.height * fit);
        (0..30).filter(|step| {
            let (across, down) = ((step * 7 % 24) as f32 / 23.0, *step as f32 / 29.0);
            let before = panel.scene.clone();
            panel.input(Input::PointerMove { x: origin.0 - 10.0 + (width + 20.0) * across, y: origin.1 - 10.0 + (height + 20.0) * down });
            assert!(panel.scene == panel.compose(), "{what}: step {step}");
            panel.scene != before
        }).count()
    };
    for lang in [Lang::En, Lang::Ar] {
        for control in [None, Some(Control::More), Some(Control::Languages)] {
            let mut panel = panel_in(Texts::of(lang));
            if let Some(control) = control {
                click(&mut panel, control);
            }
            let what = format!("{lang:?} after {control:?}");
            assert!(sweep(&mut panel, &what) > 2, "{what}");
        }
        for control in [Control::Length, Control::Position] {
            let mut panel = panel_in(Texts::of(lang));
            panel.config.input_overlay = true;
            panel.rebuild();
            let (x, y) = middle(&panel, control);
            panel.input(Input::Press { x, y });
            let what = format!("{lang:?} with {control:?} held");
            assert!(sweep(&mut panel, &what) > 15, "{what}");
        }
    }
}

pub(super) fn check_the_arrows_from_the_right(panel_in: fn(&'static Texts) -> Panel) {
    let [mut left, mut right] = both_ways(panel_in, |panel| panel.config.fps = 60);
    // Left goes to the choice on the left, whichever that is.
    for (panel, wanted) in [(&mut left, 30), (&mut right, 120)] {
        let from = panel.scene.hit_of(Control::Fps(60)).unwrap();
        panel.focus = Some(Stop::Fps);
        strike(panel, Key::Left);
        assert_eq!(panel.config.fps, wanted);
        assert!(panel.scene.hit_of(Control::Fps(wanted)).unwrap().x < from.x);
        strike(panel, Key::Right);
        assert_eq!(panel.config.fps, 60);
    }
    // The steps with minus and plus too.
    let bitrate = right.config.bitrate_mbps;
    right.focus = Some(Stop::Bitrate);
    strike(&mut right, Key::Left);
    assert!(right.config.bitrate_mbps > bitrate);
    assert!(right.scene.hit_of(Control::Bitrate(1)).unwrap().x < right.scene.hit_of(Control::Bitrate(-1)).unwrap().x);

    // Down, Up and Tab go the way they went.
    for key in [Key::Tab, Key::Down, Key::BackTab, Key::Up] {
        for panel in [&mut left, &mut right] {
            panel.focus = Some(Stop::Fps);
            strike(panel, key);
        }
        assert_eq!(left.focus, right.focus, "{key:?}");
    }
    for panel in [&mut left, &mut right] {
        panel.focus = Some(Stop::Language);
        strike(panel, Key::Enter);
        strike(panel, Key::Down);
        assert_eq!(panel.config.language, Lang::ALL[0].code());
    }
}

/// A row of colours is not turned inside, so Left and Right go where they point
/// on it in either panel.
pub(super) fn check_the_arrows_on_a_row_of_colours(panel_in: fn(&'static Texts) -> Panel) {
    let start = PALETTE[4];
    let mut panels = both_ways(panel_in, |panel| {
        panel.more = true;
        panel.config.input_overlay_color_held = start;
        panel.focus = Some(Stop::Color(Shade::Held));
    });
    let swatch = |panel: &Panel, color: Color| panel.scene.hit_of(Control::Color(Shade::Held, color)).unwrap();
    // The one swatch of the row with the ring around it.
    let ringed = |panel: &Panel| {
        let found: Vec<Color> = PALETTE.into_iter().filter(|color| panel.scene.items.contains(&Item::Ring { rect: swatch(panel, *color).grown(4.0), thickness: 2.0, color: WHITE })).collect();
        let [color] = found[..] else { panic!("{found:?}") };
        color
    };
    for (key, wanted) in [(Key::Left, PALETTE[3]), (Key::Left, PALETTE[2]), (Key::Right, PALETTE[3]), (Key::Right, start), (Key::Right, PALETTE[5])] {
        for panel in &mut panels {
            let lang = panel.lang();
            let from = swatch(panel, ringed(panel)).x;
            strike(panel, key);
            let color = ringed(panel);
            let gone = swatch(panel, color).x - from;
            // To the next swatch on that side, and over none.
            assert_near(gone, if key == Key::Left { -(SWATCH + 12.0) } else { SWATCH + 12.0 }, &format!("{lang:?}, {key:?}"));
            assert_eq!((color, panel.config.input_overlay_color_held), (wanted, wanted), "{lang:?}, {key:?}");
        }
    }
}

/// Each step in the list of languages takes the language at once, and the panel
/// can turn round with it. The rows stand below each other all the same: Left is
/// the row before, and Right the one after.
pub(super) fn check_left_and_right_in_the_list_of_languages(daemon: Daemon) {
    let rows = Lang::ALL.len();
    // One press more than there are rows, at either end too.
    let presses: Vec<Key> = [(Key::Left, 3), (Key::Right, rows + 1), (Key::Left, rows + 1)].into_iter().flat_map(|(key, times)| std::iter::repeat_n(key, times)).collect();
    let wanted: Vec<usize> = std::iter::repeat_n(0, 3).chain(1..=rows).chain([rows]).chain((0..rows).rev()).chain([0]).collect();
    for open in [false, true] {
        let mut panel = over(daemon.clone(), Lang::Ar);
        panel.focus = Some(Stop::Language);
        if open {
            strike(&mut panel, Key::Enter);
        }
        let (mut found, mut turns) = (Vec::new(), 0);
        for key in &presses {
            let (row, right) = (Panel::language_row(&panel.config), panel.lang().rtl());
            let effects = strike(&mut panel, *key);
            let next = Panel::language_row(&panel.config);
            assert_eq!(effects, if next == row { vec![] } else { vec![Effect::Apply(Scope::InPlace)] });
            assert_eq!((lists_languages(&panel), panel.focus), (open, Some(Stop::Language)));
            turns += usize::from(panel.lang().rtl() != right);
            found.push(next.unwrap());
        }
        assert_eq!(found, wanted, "open: {open}");
        assert!(turns >= 2, "the panel turned round on the way there and on the way back");
    }
}

/// The displays stand below each other too.
pub(super) fn check_left_and_right_in_the_list_of_displays(panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    for texts in [Texts::of(Lang::En), english_from_the_right()] {
        for open in [false, true] {
            let Daemon::Running(mut info) = quiet(true) else { unreachable!() };
            info.record = Some("always".to_string());
            info.displays = ["12", "34", "56"].map(|name| Display { name: name.to_string(), label: name.to_string() }).to_vec();
            let mut panel = panel_in(texts);
            panel.set_daemon(Daemon::Running(info));
            panel.focus = Some(Stop::Display);
            if open {
                strike(&mut panel, Key::Enter);
                let [first, second] = [0, 1].map(|row| panel.scene.hit_of(Control::Display(row)).unwrap());
                assert!(first.x == second.x && first.bottom() <= second.y, "{first:?} and {second:?}");
            }
            let found = [Key::Left, Key::Right, Key::Right, Key::Right, Key::Left, Key::Left, Key::Left].map(|key| {
                strike(&mut panel, key);
                assert_eq!((panel.listing, panel.focus), (open, Some(Stop::Display)));
                Panel::display_of(panel.displays(), &panel.config).unwrap()
            });
            assert_eq!(found, [0, 1, 2, 2, 1, 0, 0], "{:?}, open: {open}", texts.lang());
        }
    }
}

/// Where the parts of a picture stand from the left edge of `block`, which has
/// to be the same in both panels.
fn inside(panel: &Panel, block: Rect) -> Vec<(f32, f32)> {
    let shown = |item: &Item| match item {
        Item::Pill { rect, .. } | Item::Ring { rect, .. } | Item::Screen { rect, .. } => Some(*rect),
        _ => None,
    };
    let texts = placed_texts(panel).into_iter().map(|(_, rect)| rect);
    let within = |rect: &Rect| rect.x >= block.x && rect.right() <= block.right() && rect.y >= block.y - SLACK && rect.bottom() <= block.bottom() + SLACK;
    panel.scene.items.iter().filter_map(shown).chain(texts).filter(within).map(|rect| (rect.x - block.x, rect.w)).collect()
}

fn assert_same_inside(left: (&Panel, Rect), right: (&Panel, Rect), least: usize, what: &str) {
    let (here, there) = (inside(left.0, left.1), inside(right.0, right.1));
    assert!(here.len() >= least && here.len() == there.len(), "{what}: {here:?} and {there:?}");
    for ((x, w), (other, wide)) in here.iter().zip(&there) {
        assert_near(*other, *x, what);
        assert_near(*wide, *w, what);
    }
}

pub(super) fn check_what_keeps_its_inside(panel_in: fn(&'static Texts) -> Panel) {
    // The sample keys and the mouse below them.
    let [left, right] = both_ways(panel_in, |panel| {
        panel.config.input_overlay = true;
        panel.more = true;
    });
    let [q, w, e] = ["Q", "W", "E"].map(|key| place_of(&right, key));
    assert!(q.x < w.x && w.x < e.x);
    // From the edge of the first key to that of the last, two rows of them.
    let sample = |panel: &Panel| {
        let key = place_of(panel, "Q");
        Rect::new(key.x + key.w / 2.0 - 26.0 - SLACK, key.y - 26.0, 172.0 + 2.0 * SLACK, 130.0)
    };
    let (here, there) = (sample(&left), sample(&right));
    assert_near(there.x, turned(here).x, "the sample");
    assert_same_inside((&left, here), (&right, there), 7, "the sample");

    // The swatches, whichever of them has the ring around it.
    for (color, name) in [(PALETTE[0], "the first"), (PALETTE[4], "the fifth"), (PALETTE[10], "the last"), (Color(0x123456), "one more")] {
        let [left, right] = both_ways(panel_in, |panel| {
            panel.more = true;
            panel.config.input_overlay_color_held = color;
        });
        let [here, there] = [&left, &right].map(|panel| panel.scene.stop(Stop::Color(Shade::Held)).unwrap());
        assert_eq!(turned(here), there, "{name}");
        assert_same_inside((&left, here), (&right, there), PALETTE.len(), name);
        let swatch = |color: Color| right.scene.hit_of(Control::Color(Shade::Held, color)).unwrap();
        assert!(PALETTE.windows(2).all(|pair| swatch(pair[0]).x < swatch(pair[1]).x));
        assert!(right.scene.items.contains(&Item::Ring { rect: swatch(color).grown(4.0), thickness: 2.0, color: WHITE }), "{name}");
    }

    // The small screen.
    let [left, mut right] = both_ways(panel_in, |panel| {
        panel.config.input_overlay = true;
        panel.config.input_overlay_position = [20, 80];
    });
    let [here, screen] = [&left, &right].map(|panel| panel.scene.stop(Stop::Position).unwrap());
    assert_eq!(turned(here), screen);
    assert_same_inside((&left, here), (&right, screen), 2, "the small screen");
    let (fit, origin) = right.placement();
    let (x, y) = (origin.0 + (screen.x + screen.w / 3.0) * fit, origin.1 + screen.middle() * fit);
    right.input(Input::Press { x, y });
    right.input(Input::Release { x, y });
    let [across, down] = right.config.input_overlay_position;
    assert!(across < 50 && down == 50, "{across}, {down}");
    right.focus = Some(Stop::Position);
    strike(&mut right, Key::Left);
    assert_eq!(right.config.input_overlay_position, [across - 5, down]);
    strike(&mut right, Key::Right);
    assert_eq!(right.config.input_overlay_position, [across, down]);
}

pub(super) fn check_the_name_stays_after_the_horse(panel_in: fn(&'static Texts) -> Panel) {
    let [left, right] = both_ways(panel_in, |_| {});
    let horse = |panel: &Panel| panel.scene.items.iter().find_map(|item| if let Item::Horse { rect } = item { Some(*rect) } else { None }).unwrap();
    let [here, there] = [&left, &right].map(|panel| (horse(panel), place_of(panel, "Renver")));
    assert_near(there.1.x - there.0.right(), here.1.x - here.0.right(), "from the horse to the name");
    assert_near(there.1.right(), WIDTH - PAD, "the end of the name");
}

pub(super) fn check_a_label_ends_where_it_began(quiet: fn(bool) -> Daemon) {
    // The label of the first row, by the words that it has in either language.
    let label = Texts::pseudo_rtl().get(Text::Record);
    let over = |texts| walk("recording", texts, quiet);
    let row = |panel: &Panel| panel.scene.stop(Stop::Record).unwrap();
    for (panel, end) in [(over(Texts::pseudo()), PAD), (over(Texts::pseudo_rtl()), WIDTH - PAD)] {
        let level = |rect: &Rect| (rect.middle() - row(&panel).middle()).abs() < 4.0;
        let found = placed_texts(&panel).into_iter().filter(|(text, rect)| *text == label && level(rect)).map(|(_, rect)| if end == PAD { rect.x } else { rect.right() });
        assert!(found.clone().any(|x| (x - end).abs() < 0.01), "{:?} and not {end}", found.collect::<Vec<_>>());
    }
}

/// Every line of a text ends at the same place, also one of Arabic with words
/// of another writing in it.
pub(super) fn check_the_lines_of_a_turned_text_end_together(panel_in: fn(&'static Texts) -> Panel) {
    let mut panel = panel_in(Texts::pseudo_rtl());
    panel.set_note(&format!("احفظ{} المقطع", " ALT+F10!".repeat(18)), false);
    let ends: Vec<f32> = placed_texts(&panel).into_iter().filter(|(text, _)| text.contains("F10!")).map(|(_, rect)| rect.right()).collect();
    let [first, second] = ends[..] else { panic!("{ends:?}") };
    assert_near(second, first, "the second line");
    let buttons = panel.scene.hits.iter().filter(|(control, _)| matches!(control, Control::Save | Control::Film)).map(|(_, rect)| rect.x).fold(WIDTH, f32::min);
    assert_near(first, buttons - 18.0, "the note beside the buttons");
}

/// The English words, said to be of a language that runs from the right. They
/// take the room of the English ones, which some of the made-up words exceed.
fn english_from_the_right() -> &'static Texts {
    Texts::made_up(Lang::Ar, "decimal = \".\"\n[text]\n")
}

/// `panel_in`, with this name for the game and for the window, and with a note.
fn named(texts: &'static Texts, panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon, name: &str, note: &str) -> Panel {
    let mut panel = panel_in(texts);
    let Daemon::Running(info) = quiet(true) else { unreachable!() };
    panel.set_daemon(Daemon::Running(Info { game: name.to_string(), window: Some((7, name.to_string())), ..info }));
    panel.set_note(note, false);
    panel
}

pub(super) fn check_names_and_paths_in_the_turned_panel(panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    let (game, path) = ("Dota 2 (x64)", "/home/someone/Videos/clips/Dota 2/Replay_2026-12-22_18-04-59.mp4");
    let note = &format!("Saved {path}");
    let [panel, english] = [english_from_the_right(), Texts::of(Lang::En)].map(|texts| named(texts, panel_in, quiet, game, note));
    fits_like_english("a game and a path", &panel, &english, true);
    // Both are whole, and written in the order they have.
    assert!(shows(&texts(&panel), &panel.texts.fill(Text::SaidSaved, &[("path", path)])), "{:?}", texts(&panel));
    assert_eq!(texts(&panel).iter().filter(|text| *text == game).count(), 2, "the game and the window");
    // The name of the game comes after the headline, which is on its right.
    let headline = place_of(&panel, panel.texts.get(Text::Recording));
    let places: Vec<Rect> = placed_texts(&panel).into_iter().filter(|(text, _)| *text == game).map(|(_, rect)| rect).collect();
    assert_near(places[0].right(), headline.x - 10.0, "the name of the game");
}

pub(super) fn check_a_long_name_in_the_turned_panel(panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    let name = "Wanderer ".repeat(9)[..80].to_string();
    let [panel, english] = [english_from_the_right(), Texts::of(Lang::En)].map(|texts| named(texts, panel_in, quiet, &name, "Saved"));
    fits_like_english("a long name", &panel, &english, true);
    assert!(texts(&panel).iter().any(|text| text.starts_with("Wanderer") && text.ends_with('…')), "{:?}", texts(&panel));
    // It stands at the margin, below its label.
    let cut = placed_texts(&panel).into_iter().rfind(|(text, _)| text.starts_with("Wanderer")).unwrap().1;
    assert_near(cut.right(), WIDTH - PAD, "the name of the window");
    // The button beside the name of the game leaves it less room.
    let [panel, english] = [panel, english].map(|mut panel| {
        let Daemon::Running(info) = panel.daemon.clone() else { unreachable!() };
        panel.set_daemon(Daemon::Running(Info { copies: 3, ..info }));
        panel
    });
    fits_like_english("a long name beside the copies", &panel, &english, true);
    assert_eq!(texts(&panel).iter().filter(|text| text.starts_with("Wanderer") && text.ends_with('…')).count(), 2, "the game and the window");
}

pub(super) fn check_the_list_of_languages_in_the_turned_panel(panel_in: fn(&'static Texts) -> Panel) {
    let mut panel = panel_in(Texts::pseudo_rtl());
    let icon = panel.scene.hit_of(Control::Languages).unwrap();
    assert!(panel.scene.items.contains(&Item::Translate { rect: icon.grown(-7.0) }), "the icon is in its button");
    let height = panel.scene.height;
    let before = texts(&panel).len();
    click(&mut panel, Control::Languages);
    assert_eq!(panel.scene.height, height);
    let list = panel.scene.items.iter().find_map(|item| if let Item::List { rect } = item { Some(*rect) } else { None }).unwrap();
    // It begins below the icon and goes on to the right.
    assert_eq!((list.x.fract(), list.right().fract()), (0.0, 0.0), "{list:?}");
    assert!((list.x - icon.x).abs() <= 1.0 && list.y == icon.bottom() + 6.0, "{list:?} under {icon:?}");
    assert!(list.x >= PAD && list.right() <= WIDTH - PAD && list.bottom() <= height - PAD, "{list:?}");
    for (row, (text, place)) in placed_texts(&panel)[before..].iter().enumerate() {
        let rect = panel.scene.hit_of(Control::Language(row)).unwrap();
        assert!(rect.x >= list.x && rect.right() <= list.right() && rect.y >= list.y && rect.bottom() <= list.bottom(), "{row}: {rect:?}");
        assert_near(place.right(), rect.right() - 14.0, text);
        assert!(place.x >= rect.x, "{text}: {place:?}");
    }
    assert_eq!(marked_language(&panel), Some(0));
    assert_eq!(click(&mut panel, Control::Language(1)), [Effect::Apply(Scope::InPlace)]);
    assert_eq!(panel.config.language, Lang::ALL[0].code());
}
