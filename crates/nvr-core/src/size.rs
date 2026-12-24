//! The size of a video.

/// The height of a video from graphics that are a part of the processor, at
/// most. More takes too much from the game.
const INTEGRATED_HEIGHT: u32 = 1080;

/// The size of the video for a screen of `width` by `height` pixels. The colors
/// of a video come in blocks of two by two.
pub fn video_size((width, height): (u32, u32), integrated: bool) -> (u32, u32) {
    if !integrated || height <= INTEGRATED_HEIGHT {
        return (width, height);
    }
    ((width as f64 * INTEGRATED_HEIGHT as f64 / height as f64 / 2.0).round() as u32 * 2, INTEGRATED_HEIGHT)
}

#[cfg(test)]
mod tests {
    use super::video_size;

    #[test]
    fn integrated_graphics_record_no_more_than_1080_lines() {
        assert_eq!(video_size((2560, 1440), false), (2560, 1440));
        assert_eq!(video_size((2560, 1440), true), (1920, 1080));
        assert_eq!(video_size((3440, 1440), true), (2580, 1080));
        assert_eq!(video_size((2560, 1600), true), (1728, 1080));
        assert_eq!(video_size((1366, 768), true), (1366, 768));
    }
}
