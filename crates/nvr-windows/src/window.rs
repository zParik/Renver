//! Which window a recording follows, and where its picture goes in the frame.

/// One open window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// The window handle.
    pub id: isize,
    /// Process that owns the window, 0 when it is not known.
    pub pid: u32,
    /// Its window class, which tells what made it. Empty when it is not known.
    pub class: String,
    pub width: u32,
    pub height: u32,
    pub fullscreen: bool,
    pub focused: bool,
    pub view: View,
}

/// Whether an open window can be seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Shown,
    Minimised,
    /// On another virtual desktop, or of a suspended app.
    Cloaked,
}

/// The window to record: the game's own window, where `is_game` tells
/// whether a process was started by a game launcher. Among several, a
/// fullscreen window wins, then the focused one, then the largest. A window
/// of any other process is never taken, also not when it covers the screen:
/// it may be a chat or a browser, and a clip of it would be filed as the
/// game.
pub fn choose(windows: &[Window], is_game: impl Fn(u32) -> bool) -> Option<&Window> {
    let rank = |window: &&Window| (window.fullscreen, window.focused, window.width as u64 * window.height as u64);
    windows.iter().filter(|window| window.pid != 0 && is_game(window.pid)).max_by_key(rank)
}

/// Where a picture of `source` pixels goes in a frame of `frame` pixels: as
/// large as fits with its shape kept, in the middle. Returns x, y, width and
/// height.
pub fn fit(source: (u32, u32), frame: (u32, u32)) -> (i32, i32, u32, u32) {
    let (source_w, source_h) = (source.0.max(1) as u64, source.1.max(1) as u64);
    let (frame_w, frame_h) = (frame.0 as u64, frame.1 as u64);
    let (width, height) = if source_w * frame_h >= source_h * frame_w {
        (frame_w, (source_h * frame_w + source_w / 2) / source_w)
    } else {
        ((source_w * frame_h + source_h / 2) / source_h, frame_h)
    };
    (((frame_w - width) / 2) as i32, ((frame_h - height) / 2) as i32, width as u32, height as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: isize, pid: u32, size: (u32, u32), fullscreen: bool, focused: bool) -> Window {
        Window { id, pid, class: String::new(), width: size.0, height: size.1, fullscreen, focused, view: View::Shown }
    }

    fn chosen(windows: &[Window], games: &[u32]) -> Option<isize> {
        choose(windows, |pid| games.contains(&pid)).map(|window| window.id)
    }

    #[test]
    fn the_window_of_the_game_process_is_chosen() {
        let windows = [window(1, 10, (2560, 1440), true, true), window(2, 20, (800, 600), false, false)];
        assert_eq!(chosen(&windows, &[20]), Some(2));
        assert_eq!(chosen(&windows, &[10, 20]), Some(1));
    }

    #[test]
    fn fullscreen_beats_focus_and_focus_beats_size() {
        let launcher = window(1, 10, (1600, 900), false, true);
        let game = window(2, 10, (1280, 720), true, false);
        assert_eq!(chosen(&[launcher.clone(), game], &[10]), Some(2));
        let large = window(3, 10, (1920, 1080), false, false);
        assert_eq!(chosen(&[large.clone(), launcher], &[10]), Some(1));
        let small = window(4, 10, (640, 480), false, false);
        assert_eq!(chosen(&[small, large], &[10]), Some(3));
    }

    #[test]
    fn a_window_of_another_program_is_never_taken_for_the_game() {
        // A game runs as process 40 and has shown no window yet. The chat
        // that covers the screen and has the focus is not the game.
        let windows = [window(1, 10, (2560, 1440), true, false), window(2, 20, (2560, 1440), true, true), window(3, 30, (800, 600), false, true)];
        assert_eq!(chosen(&windows, &[40]), None);
        assert_eq!(chosen(&windows, &[]), None);
    }

    #[test]
    fn a_window_without_a_known_process_belongs_to_no_game() {
        let windows = [window(1, 0, (800, 600), false, true)];
        assert_eq!(chosen(&windows, &[0]), None);
        assert_eq!(chosen(&[], &[10]), None);
    }

    #[test]
    fn a_picture_is_fitted_and_centred() {
        // The same size fills the frame one to one.
        assert_eq!(fit((2560, 1440), (2560, 1440)), (0, 0, 2560, 1440));
        // The same shape is scaled, up or down.
        assert_eq!(fit((1280, 720), (2560, 1440)), (0, 0, 2560, 1440));
        assert_eq!(fit((3840, 2160), (1920, 1080)), (0, 0, 1920, 1080));
        // A wider picture gets bars above and below.
        assert_eq!(fit((3440, 1440), (2560, 1440)), (0, 184, 2560, 1072));
        // A narrower one gets bars left and right.
        assert_eq!(fit((1024, 768), (2560, 1440)), (320, 0, 1920, 1440));
        assert_eq!(fit((950, 1024), (1920, 1080)), (459, 0, 1002, 1080));
        // A window with no size yet does not divide by zero.
        assert_eq!(fit((0, 0), (1920, 1080)), (420, 0, 1080, 1080));
    }
}
