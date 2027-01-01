//! For tests: takes mouse and keys from the pipe that `RENVER_CLIPS_DRIVE`
//! names, one command a line, and says what the window shows.

use std::io::{BufRead, BufReader};
use std::time::Duration;

use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, SharedString};

use crate::app::on_window;

fn events(words: &[&str]) -> Vec<WindowEvent> {
    let number = |i: usize| words.get(i).and_then(|word| word.parse::<f32>().ok()).unwrap_or_default();
    let position = LogicalPosition::new(number(1), number(2));
    let button = PointerEventButton::Left;
    match words[0] {
        "move" => vec![WindowEvent::PointerMoved { position }],
        "down" => vec![WindowEvent::PointerMoved { position }, WindowEvent::PointerPressed { position, button }],
        "up" => vec![WindowEvent::PointerReleased { position, button }],
        "click" => vec![WindowEvent::PointerMoved { position }, WindowEvent::PointerPressed { position, button }, WindowEvent::PointerReleased { position, button }],
        "scroll" => vec![WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: number(3) }],
        "key" => {
            let text: SharedString = match words[1] {
                "space" => " ".into(),
                "escape" => Key::Escape.into(),
                "left" => Key::LeftArrow.into(),
                "right" => Key::RightArrow.into(),
                other => other.into(),
            };
            vec![WindowEvent::KeyPressed { text: text.clone() }, WindowEvent::KeyReleased { text }]
        }
        _ => Vec::new(),
    }
}

pub fn start() {
    let Some(path) = std::env::var_os("RENVER_CLIPS_DRIVE") else { return };
    crate::pace::start();
    std::thread::spawn(move || {
        while let Ok(pipe) = std::fs::File::open(&path) {
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                let words: Vec<&str> = line.split_whitespace().collect();
                match words[..] {
                    [] => {}
                    ["wait", ms] => std::thread::sleep(Duration::from_millis(ms.parse().unwrap_or(0))),
                    ["say", ..] => {
                        let title = words[1..].join(" ");
                        on_window(move |state| {
                            let app = &state.app;
                            println!("{title}: clip={} from={:.2} to={:.2} view={:.1}-{:.1} at={:.2} playing={} [{}] [{}] [{}] toast=[{}|{}] rows={} place={} columns={} trouble=[{}]", app.get_in_clip(), app.get_from(), app.get_to(), app.get_view_from(), app.get_view_to(), app.get_at(), app.get_playing(), app.get_clip_text(), app.get_replace_text(), app.get_small_note(), app.get_toast(), app.get_toast_action(), slint::Model::row_count(&app.get_rows()), app.get_number(), app.get_columns(), app.get_trouble());
                        });
                    }
                    ["pace", ..] => {
                        let title = words[1..].join(" ");
                        on_window(move |state| println!("{title}: {} {}", crate::pace::report(), state.player_facts()));
                    }
                    ["quit"] => drop(slint::quit_event_loop()),
                    _ => {
                        for event in events(&words) {
                            on_window(move |state| state.app.window().dispatch_event(event));
                            std::thread::sleep(Duration::from_millis(12));
                        }
                    }
                }
            }
        }
    });
}
