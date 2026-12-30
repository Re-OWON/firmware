//! The set-up words with a known meaning.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetupWord {
    pub address: u8,
    pub value: u16,
}

/// Steps of the ADC's own gain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trim {
    pub coarse: i8,
    pub fine: i8,
}

/// The two delays between the clock and the data of the ADC, 0 to 7 each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delays {
    pub high: u8,
    pub low: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Meaning {
    Gain(Trim),
    ClockDelays(Delays),
    PatternBytes([u8; 2]),
    /// One of the two switches of the test pattern.
    PatternSwitch(PatternSwitch, bool),
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatternSwitch {
    Reg6C,
    Reg1E,
}

/// The `width` bits of `value` from bit `low` on, as a two's complement number.
fn signed_field(value: u16, low: u32, width: u32) -> i8 {
    let field = ((value >> low) & ((1 << width) - 1)) as i8;
    let sign = 1i8 << (width - 1);
    (field ^ sign) - sign
}

impl SetupWord {
    /// A known register with a bit outside its known fields that differs is Unknown too.
    pub fn meaning(self) -> Meaning {
        let v = self.value;
        match self.address {
            0x02 | 0x05 | 0x08 | 0x0B | 0x0E if v & 0xFF80 == 0x0600 => {
                Meaning::Gain(Trim { coarse: signed_field(v, 0, 4), fine: signed_field(v, 4, 3) })
            }
            0x11 if v & 0xF01F == 0x200E => {
                Meaning::Gain(Trim { coarse: signed_field(v, 5, 4), fine: signed_field(v, 9, 3) })
            }
            // bit 13 occurs as 0 and as 1; what it does is not known
            0x29 if v & 0xDF81 == 0xD101 => {
                Meaning::ClockDelays(Delays { high: (v >> 4 & 7) as u8, low: (v >> 1 & 7) as u8 })
            }
            0x70 => Meaning::PatternBytes(v.to_be_bytes()),
            0x6C if v & !4 == 0 => Meaning::PatternSwitch(PatternSwitch::Reg6C, v != 0),
            0x1E if v & 0x7FFF == 0x0127 => {
                Meaning::PatternSwitch(PatternSwitch::Reg1E, v >> 15 == 1)
            }
            _ => Meaning::Unknown,
        }
    }
}
