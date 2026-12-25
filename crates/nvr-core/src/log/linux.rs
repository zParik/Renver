//! The messages of the daemon. They go to its error output, which a terminal
//! or the journal shows.

use std::fmt;
use std::io::Write;

/// Writes one line to the error output, with `format!` arguments. Unlike
/// `eprintln!` it does not panic when nothing takes the line. That is so once
/// the terminal that the daemon was started from is closed.
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {
        $crate::log::write(&mut std::io::stderr(), format_args!($($arg)*))
    };
}

/// What `log!` expands to.
#[doc(hidden)]
pub fn write(output: &mut impl Write, message: fmt::Arguments) {
    let _ = output.write_all(format!("nvr: {message}\n").as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_one_line_with_the_name_of_the_program() {
        let mut written = Vec::new();
        write(&mut written, format_args!("recording {}", "HDMI-A-1"));
        assert_eq!(written, b"nvr: recording HDMI-A-1\n");
    }

    #[test]
    fn a_closed_terminal_is_no_reason_to_panic() {
        // Takes no byte, like a terminal that is gone.
        write(&mut [0u8; 0].as_mut_slice(), format_args!("recording"));
    }
}
