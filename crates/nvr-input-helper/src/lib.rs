//! What the input helper tells the nvr daemon.
//!
//! The daemon starts it with [`KEYS_FLAG`] and the inputs to report, as
//! [`list`] writes them. The helper writes [`GREETING`] to its stdout, and then
//! one [`Message`] each time something changes. It holds those of the inputs
//! that are down, a step of the wheel, and how far the mouse moved. No other
//! key is ever reported. The helper exits when its stdin closes.

/// The kernel's codes of the keys and mouse buttons that can be reported. The
/// position in this list is the bit in a message.
#[rustfmt::skip]
pub const INPUTS: [u16; 109] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, // Escape, 1 to 0, - = Backspace
    15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, // Tab, Q to P, [ ] Enter
    29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, // left Ctrl, A to L, ; ' `
    42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, // left Shift, \ Z to M , . / right Shift
    55, 56, 57, 58, // * of the number pad, left Alt, Space, Caps Lock
    59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, // F1 to F10, Num Lock, Scroll Lock
    71, 72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 83, // 7 8 9 - 4 5 6 + 1 2 3 0 . of the number pad
    86, 87, 88, // the key beside the left Shift of some keyboards, F11, F12
    96, 97, 98, 99, 100, // Enter of the number pad, right Ctrl, / of the number pad, Print, right Alt
    102, 103, 104, 105, 106, 107, 108, 109, 110, 111, // Home, Up, Page Up, Left, Right, End, Down, Page Down, Insert, Delete
    125, 126, 127, // left and right Windows key, Menu
    0x110, 0x111, 0x112, 0x113, 0x114, // left, right, middle, back, forward
];

pub const WHEEL_UP: u128 = 1 << 126;
pub const WHEEL_DOWN: u128 = 1 << 127;

/// What the helper gets before the list of inputs.
pub const KEYS_FLAG: &str = "--keys";
/// What the helper writes first. Helpers before 0.2.0 knew other messages, and
/// can never have written this.
pub const GREETING: [u8; 8] = *b"RENVER-2";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Message {
    /// One bit for every input in [`INPUTS`] that is held, plus [`WHEEL_UP`]
    /// or [`WHEEL_DOWN`] for a wheel step.
    pub state: u128,
    /// How far the mouse moved since the last message, to the right and
    /// down, in the mouse's own steps.
    pub motion: (i16, i16),
}

impl Message {
    pub const SIZE: usize = 20;

    pub fn encode(self) -> [u8; Self::SIZE] {
        let mut bytes = [0; Self::SIZE];
        bytes[..16].copy_from_slice(&self.state.to_le_bytes());
        bytes[16..18].copy_from_slice(&self.motion.0.to_le_bytes());
        bytes[18..].copy_from_slice(&self.motion.1.to_le_bytes());
        bytes
    }

    pub fn decode(bytes: [u8; Self::SIZE]) -> Self {
        let [state @ .., a, b, c, d] = bytes;
        Self { state: u128::from_le_bytes(state), motion: (i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])) }
    }
}

/// Exit code of a helper that is not allowed to read any input device.
pub const NOT_ALLOWED: u8 = 2;
/// Exit code of a helper that something other than `nvr` started.
pub const NOT_NVR: u8 = 3;

/// The bit of the input with the kernel's `code`, if it can be reported.
pub const fn bit(code: u16) -> Option<u128> {
    let mut index = 0;
    while index < INPUTS.len() {
        if INPUTS[index] == code {
            return Some(1 << index);
        }
        index += 1;
    }
    None
}

/// The codes of the inputs in `state`, for the helper's command line.
pub fn list(state: u128) -> String {
    let codes: Vec<String> = INPUTS.iter().filter(|code| bit(**code).is_some_and(|bit| state & bit != 0)).map(u16::to_string).collect();
    codes.join(",")
}

/// The inputs that `list` wrote down. Nothing if one of them is unknown.
pub fn listed(list: &str) -> Option<u128> {
    list.split(',').map(|code| code.parse().ok().and_then(bit)).try_fold(0, |all, bit| Some(all | bit?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_input_has_a_bit_of_its_own() {
        let all = INPUTS.iter().fold(WHEEL_UP | WHEEL_DOWN, |all, code| {
            let bit = bit(*code).unwrap();
            assert_eq!(all & bit, 0, "code {code} shares its bit");
            all | bit
        });
        assert_eq!(all.count_ones() as usize, INPUTS.len() + 2);
    }

    #[test]
    fn a_message_survives_the_way_to_the_daemon() {
        let message = Message { state: WHEEL_DOWN | 1 << 100 | 5, motion: (-300, 7) };
        assert_eq!(Message::decode(message.encode()), message);
    }

    #[test]
    fn a_list_names_the_inputs_and_no_other() {
        let state = bit(17).unwrap() | bit(0x110).unwrap();
        assert_eq!(list(state | WHEEL_UP), "17,272");
        assert_eq!(listed("17,272"), Some(state));
        assert_eq!(listed(&list(u128::MAX)).unwrap().count_ones() as usize, INPUTS.len());
        for wrong in ["", "17,", "17,84", "-1", "17 272", "70000"] {
            assert_eq!(listed(wrong), None, "{wrong:?}");
        }
    }
}
