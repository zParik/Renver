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
    // The keys of the sample carry their letters in every language.
    if ["Q", "W", "E"].contains(&text) {
        return false;
    }
    let rest = ["Renver", "H.264", "HEVC", "AV1", "CPU", "GPU", "Discord", "CTRL", "ALT", "SUPER", "SHIFT"].iter().fold(text.to_string(), |rest, same| rest.replace(same, ""));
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
            assert!(!written_in_code(&text), "{name}: {text:?}");
        }
    }
}

/// True when `wanted` is among the texts that are `shown`, whole on one line or
/// over several.
fn shows(shown: &[String], wanted: &str) -> bool {
    (0..shown.len()).any(|first| (first + 1..=shown.len()).any(|end| shown[first..end].join(" ") == wanted))
}

/// What a state has to show, in the words of the texts that it is given.
type Shown<'a> = &'a dyn Fn(&'static Texts) -> Vec<String>;

/// Holds what no walk shows to words that come from the file, too. `panel_in`
/// makes a panel with the words of the texts that it is given.
pub(super) fn check_words_beside_walks(panel_in: fn(&'static Texts) -> Panel, quiet: fn(bool) -> Daemon) {
    // Each state names what it is about, in `shown`. A panel that does not show
    // that never came into the state, and would prove nothing. The English one
    // is asked too, because many short words are the same in x.
    let check = |name: &str, recording: bool, info: &dyn Fn(&mut Info), change: &dyn Fn(&mut Panel), shown: Shown| {
        for words in [Texts::of(Lang::En), Texts::pseudo()] {
            let mut panel = panel_in(words);
            (panel.config, panel.applied) = (quiet_config(), quiet_config());
            let Daemon::Running(mut said) = quiet(recording) else { unreachable!() };
            info(&mut said);
            panel.set_daemon(Daemon::Running(said));
            change(&mut panel);
            panel.rebuild();
            let texts = texts(&panel);
            for wanted in shown(words) {
                assert!(shows(&texts, &wanted), "{name}: {wanted:?} is not shown: {texts:?}");
            }
            if std::ptr::eq(words, Texts::pseudo()) {
                for text in &texts {
                    assert!(!written_in_code(text), "{name}: {text:?}");
                }
            }
        }
    };
    let same = |_: &mut Panel| {};
    let says = |entries: &'static [Text]| move |texts: &'static Texts| entries.iter().map(|text| texts.get(*text).to_string()).collect::<Vec<_>>();

    // What is recorded, and the window that can be picked.
    let sources: [(&str, &[Text], &[Text]); 5] = [
        ("window", &[Text::RecordsWindow], &[Text::RecordsPickedWindow, Text::StopCapturing, Text::StopDetecting]),
        ("waiting", &[Text::RecordsBlackUntilWindow], &[Text::RecordsBlackUntilPicture]),
        ("screen", &[Text::RecordsScreen], &[Text::RecordsScreen]),
        ("no_window", &[Text::ScreenAsNoWindow], &[Text::ScreenAsNoWindow]),
        ("unsupported", &[Text::ScreenAsUnsupported], &[Text::ScreenAsUnsupported]),
    ];
    for (source, alone, picked) in sources {
        check(source, true, &|info| info.source = Some(source.to_string()), &same, &says(alone));
        check(source, true, &|info| (info.source, info.picked, info.remembered) = (Some(source.to_string()), Some("1234".to_string()), Some(true)), &same, &says(picked));
    }
    check("nothing to pick", true, &|info| info.window = None, &same, &says(&[Text::NoWindowToCapture]));
    check("no picking here", true, &|info| info.capture = Some(false), &same, &says(&[Text::HyprlandOnly]));
    check("a mode that is set", true, &|info| info.always = true, &same, &says(&[Text::AllTheTime, Text::SetByAlways]));
    check("a daemon from before the mode", true, &|info| info.record = None, &same, &says(&[Text::RestartDaemonToChange]));
    check("a display that is gone", true, &|info| (info.record, info.monitor) = (Some("always".to_string()), Some("9".to_string())), &|panel| panel.config.monitor = Some("9".to_string()), &says(&[Text::ChooseADisplay]));

    // Each of the warnings, with and without the length of the buffer.
    let always = Some("always".to_string());
    for buffered in [None, Some(42), Some(60), Some(95)] {
        let warns = |with_length: Text, without: Text| {
            move |texts: &'static Texts| {
                let warning = buffered.map_or(texts.get(without).to_string(), |secs| texts.fill(with_length, &[("length", &length_text(texts, secs))]));
                vec![warning, texts.get(Text::ApplyAndClearBuffer).to_string()]
            }
        };
        check("the mode stops it", true, &|info| (info.record, info.game, info.buffered) = (always.clone(), String::new(), buffered), &|panel| (panel.config.record, panel.staged) = ("games".to_string(), true), &warns(Text::WarnStopsLength, Text::WarnStops));
        check("it starts over", true, &|info| info.buffered = buffered, &|panel| (panel.config.fps, panel.staged) = (30, true), &warns(Text::WarnRestartsLength, Text::WarnRestarts));
    }
    check("the mode waits", true, &|info| info.record = always.clone(), &|panel| (panel.config.record, panel.staged) = ("games".to_string(), true), &says(&[Text::WarnModeWaits, Text::Apply]));
    check("nothing is lost", false, &|_| {}, &|panel| (panel.config.fps, panel.staged) = (30, true), &says(&[Text::WarnIdle, Text::Apply]));

    // The settings that open more of them, or say something else.
    check("the overlay", true, &|_| {}, &|panel| panel.config.input_overlay = true, &says(&[Text::DragToMove, Text::OverlayTheme]));
    check("a clip that empties the buffer", true, &|_| {}, &same, &says(&[Text::NextClipStartsAfterThis]));
    check("a buffer that stays", true, &|_| {}, &|panel| panel.config.clip_clears_buffer = false, &says(&[Text::ClipsCanOverlap]));
    check("much memory", true, &|_| {}, &|panel| (panel.config.duration_secs, panel.config.bitrate_mbps) = (60, 200), &|texts| vec![texts.fill(Text::MemoryGb, &[("n", &texts.number(1.5, 1))])]);
    for copies in [1, 2] {
        let counts = |text: Text| move |texts: &'static Texts| vec![texts.count(text, copies as u64, &[]), texts.get(Text::CancelCompressing).to_string()];
        check("copies while nothing runs", false, &|info| (info.copies, info.game) = (copies, String::new()), &same, &counts(Text::CopiesLeft));
        check("copies that wait", true, &|info| info.copies = copies, &same, &counts(Text::CopiesWait));
    }

    // Why a setting cannot be used.
    check("a daemon from before the overlay", true, &|info| info.inputs = None, &same, &says(&[Text::RestartDaemonToUse]));
    check("no key reader", true, &|info| info.inputs = Some(false), &same, &says(&[Text::KeyReaderMissing]));
    check("no small copies", true, &|info| info.compress = false, &same, &says(if cfg!(windows) { &[Text::FfmpegMissing] } else { &[Text::RestartDaemonToUse] }));
    let more = |panel: &mut Panel| panel.more = true;
    check("a daemon from before the colours", true, &|info| info.colors = false, &more, &says(&[Text::RestartDaemonToUse]));
    check("no key reader for the colours", true, &|info| info.inputs = Some(false), &more, &says(&[Text::KeyReaderMissing]));
    check("a daemon from before the phrase", true, &|info| info.voice = false, &more, &says(&[Text::RestartDaemonToUse]));

    // The page with more options.
    for (on, about) in [(false, &[Text::NotificationsKeptOut]), (true, &[Text::NotificationsLetIn])] {
        check("notifications", true, &|info| info.notifications = true, &|panel| (panel.more, panel.config.notifications_in_clips) = (true, on), &says(about));
    }
    check("no phrase is listened for", true, &|info| info.voice_problem = Some("1234".to_string()), &|panel| (panel.more, panel.config.voice_clip) = (true, true), &|texts| vec![texts.get(Text::Experimental).to_string(), "1234.".to_string()]);
    let secs = |texts: &'static Texts, text: Text, secs: f32| texts.fill(text, &[("secs", &texts.number(secs, 1))]);
    let take = |texts: &'static Texts, text: Text| texts.fill(text, &[("take", "2"), ("takes", "3")]);
    let ready = |refused: Option<&str>| Spoken::Recording(Step::Ready { take: 2, refused: refused.map(str::to_string) });
    let phrases: [(Spoken, Text, Shown); 8] = [
        (Spoken::Missing, Text::RecordPhrase, &says(&[Text::RecordAPhraseToUse])),
        (Spoken::Kept(0.4), Text::RecordAgain, &|texts| vec![secs(texts, Text::PhraseKeptShort, 0.4)]),
        (Spoken::Kept(1.2), Text::RecordAgain, &|texts| vec![secs(texts, Text::PhraseKept, 1.2)]),
        (ready(None), Text::Cancel, &|texts| vec![take(texts, Text::TakeReady)]),
        (ready(Some("1234")), Text::Cancel, &|texts| vec![take(texts, Text::TakeReady), texts.fill(Text::TakeRefused, &[("why", "1234")])]),
        (Spoken::Recording(Step::Speak { take: 2 }), Text::Cancel, &|texts| vec![take(texts, Text::TakeSpeak)]),
        (Spoken::Recording(Step::Done), Text::Cancel, &says(&[Text::PhraseRecorded])),
        (Spoken::Failed("1234".to_string()), Text::RecordPhrase, &|_| vec!["1234.".to_string()]),
    ];
    for (phrase, button, lines) in phrases {
        let shown = |texts: &'static Texts| [vec![texts.get(button).to_string()], lines(texts)].concat();
        check("the phrase", true, &|_| {}, &|panel| (panel.more, panel.config.voice_clip, panel.phrase) = (true, true, phrase.clone()), &shown);
    }

    // What stands beside the button that saves a clip.
    check("nothing to say", true, &|_| {}, &same, &says(&[Text::EscCloses]));
    check("changes to drop", true, &|_| {}, &|panel| (panel.config.fps, panel.staged) = (30, true), &says(&[Text::EscDropsChanges]));
    check("a key that waits", true, &|_| {}, &|panel| panel.capture = Some(Action::Save), &says(&[Text::EscCancelsKey, Text::PressKeys]));
    let press = |panel: &mut Panel, action: Action, mods: Mods, name: &str| {
        panel.capture = Some(action);
        panel.input(Input::Key(KeyPress { key: Key::Other, mods, name: name.to_string() }));
    };
    check("no key at all", true, &|_| {}, &|panel| press(panel, Action::Save, Mods::default(), "?"), &says(&[Text::KeyCannotBeUsed]));
    check("a key for typing", true, &|_| {}, &|panel| press(panel, Action::Save, Mods::default(), "7"), &says(&[Text::KeyNeedsAModifier]));
    let taken = [
        (Action::Save, Text::KeyIsSave),
        (Action::Overlay, Text::KeyIsOverlay),
        (Action::Record, Text::KeyIsRecord),
        (Action::SaveShort, Text::KeyIsShort),
        (Action::SaveMedium, Text::KeyIsMedium),
        (Action::Screenshot, Text::KeyIsScreenshot),
    ];
    for (action, text) in taken {
        let change = |panel: &mut Panel| {
            let alt = Mods { alt: true, ..Mods::default() };
            panel.config.set_key(action, Combo::new(alt, "7").ok().as_ref());
            press(panel, if action == Action::Save { Action::Overlay } else { Action::Save }, alt, "7");
        };
        check("a key that is taken", true, &|_| {}, &change, &|texts| vec![texts.fill(text, &[("combo", "ALT+7")])]);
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
