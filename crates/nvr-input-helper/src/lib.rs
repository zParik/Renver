//! What the input helper tells the nvr daemon.
//!
//! The helper writes one [`Message`] to its stdout each time something
//! changes. It holds the inputs in [`INPUTS`] that are down, a step of the
//! wheel, and how far the mouse moved. No other key is ever reported. The
//! helper exits when its stdin closes.

/// The kernel's codes of the keys and mouse buttons that are reported. The
/// position in this list is the bit in a message.
pub const INPUTS: [u16; 28] = [
    2, 3, 4, 5, // 1 2 3 4
    15, 16, 17, 18, 19, 20, // Tab Q W E R T
    30, 31, 32, 33, 34, // A S D F G
    42, 44, 45, 46, 47, // left Shift, Z X C V
    29, 56, 57, // left Ctrl, left Alt, Space
    0x110, 0x111, 0x112, 0x113, 0x114, // left, right, middle, back, forward
];

pub const WHEEL_UP: u32 = 1 << 30;
pub const WHEEL_DOWN: u32 = 1 << 31;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Message {
    /// One bit for every input in [`INPUTS`] that is held, plus [`WHEEL_UP`]
    /// or [`WHEEL_DOWN`] for a wheel step.
    pub state: u32,
    /// How far the mouse moved since the last message, to the right and
    /// down, in the mouse's own steps.
    pub motion: (i16, i16),
}

impl Message {
    pub const SIZE: usize = 8;

    pub fn encode(self) -> [u8; Self::SIZE] {
        let ([a, b, c, d], [e, f], [g, h]) = (self.state.to_le_bytes(), self.motion.0.to_le_bytes(), self.motion.1.to_le_bytes());
        [a, b, c, d, e, f, g, h]
    }

    pub fn decode([a, b, c, d, e, f, g, h]: [u8; Self::SIZE]) -> Self {
        Self { state: u32::from_le_bytes([a, b, c, d]), motion: (i16::from_le_bytes([e, f]), i16::from_le_bytes([g, h])) }
    }
}

/// Exit code of a helper that is not allowed to read any input device.
pub const NOT_ALLOWED: u8 = 2;
/// Exit code of a helper that something other than `nvr` started.
pub const NOT_NVR: u8 = 3;

/// The bit of the input with the kernel's `code`, if it is reported.
pub const fn bit(code: u16) -> Option<u32> {
    let mut index = 0;
    while index < INPUTS.len() {
        if INPUTS[index] == code {
            return Some(1 << index);
        }
        index += 1;
    }
    None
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
        let message = Message { state: WHEEL_DOWN | 5, motion: (-300, 7) };
        assert_eq!(Message::decode(message.encode()), message);
    }

    #[test]
    fn other_keys_have_none() {
        // Escape, P, Enter and the right Shift.
        for code in [1, 25, 28, 54] {
            assert_eq!(bit(code), None);
        }
    }
}
