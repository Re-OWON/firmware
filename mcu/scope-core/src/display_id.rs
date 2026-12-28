//! Which LCD this scope has, from the identity area of the internal flash (`fe::MASTER_ADDR`): the
//! panel's setup bytes, the kind letter and the stored panel voltage. Read only.

/// Offsets in the identity area.
const TYPE_1: usize = 0x7C;
const TYPE_2: usize = 0x7D;
/// The bytes before `LETTER` and behind `VOLTAGE` are other option flags that may hold a 'U' too.
const LETTER: usize = 0x1E7;
const VOLTAGE: usize = 0x1E8;

/// The display kind; it decides the panel's setup frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayKind {
    Type1,
    Type2,
    /// Kind letter 'U': the panel takes the stored voltage (`DisplayId::voltage`).
    U,
    /// Kind letter 'Z'.
    Z,
    /// No type byte and no known letter.
    Unnamed,
}

impl DisplayKind {
    /// The kind as the About page and the console's `STAT?` show it.
    pub const fn name(self) -> &'static str {
        match self {
            DisplayKind::Type1 => "type 1",
            DisplayKind::Type2 => "type 2",
            DisplayKind::U => "U",
            DisplayKind::Z => "Z",
            DisplayKind::Unnamed => "unknown",
        }
    }
}

/// How the backlight duty follows the Brightness steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LampCurve {
    /// Even steps.
    Even,
    /// The lamp of kind letter 'U': a square curve from 200 per mille up.
    Raised,
}

/// What the identity area says about the display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayId {
    pub kind: DisplayKind,
    /// The panel voltage byte; only kind `U` uses it.
    pub voltage: u8,
    /// From the kind letter alone: a type byte beside the letter 'U' does not change the lamp.
    pub lamp: LampCurve,
}

impl DisplayId {
    /// The display of the identity area `area` (its first `N` bytes). A type byte wins over the
    /// letter, type 1 over type 2.
    pub fn of<const N: usize>(area: &[u8; N]) -> DisplayId {
        const { assert!(N > VOLTAGE, "the area holds every byte read here") };
        let letter = area[LETTER];
        let kind = if area[TYPE_1] == 1 {
            DisplayKind::Type1
        } else if area[TYPE_2] == 1 {
            DisplayKind::Type2
        } else {
            match letter {
                b'U' => DisplayKind::U,
                b'Z' => DisplayKind::Z,
                _ => DisplayKind::Unnamed,
            }
        };
        let lamp = if letter == b'U' { LampCurve::Raised } else { LampCurve::Even };
        DisplayId { kind, voltage: area[VOLTAGE], lamp }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An offset one too low or too high reads 'U': a wrong About line, a too bright lamp and the
    /// setup of another panel.
    #[test]
    fn a_type_1_scope_with_a_u_on_both_sides_of_its_bytes_is_type_1() {
        let mut area = [0; 0x200];
        area[0x7C..0x80].copy_from_slice(&[1, 0, 1, 0]);
        area[0x1E6..0x1EA].copy_from_slice(&[0x55, 0x00, 0x56, 0x55]);
        assert_eq!(
            DisplayId::of(&area),
            DisplayId { kind: DisplayKind::Type1, voltage: 0x56, lamp: LampCurve::Even }
        );
    }
}
