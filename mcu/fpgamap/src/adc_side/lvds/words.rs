//! The set-up words of the LVDS ADC of the link boards, as plain numbers. No register list of
//! this ADC is public: a register without a known meaning is named `UNKNOWN_<address>`, a name with
//! `GUESS` says what is suspected. The named rest is known from the use of the values on working
//! instruments, not from a data sheet. The words go out as they stand here: the order of the data
//! bits on the bus is the matter of the pad layer.
use super::LinkBoard;
use regs::Bus;
use regs::link_rows::{SETUP24_HI, SETUP24_LO, setup24_hi};

/// One half of the ADC; each has the whole register set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Half {
    /// Selected by ball T5.
    T5,
    /// Selected by ball P6.
    P6,
}

impl Half {
    /// The order of the halves in a start.
    const START_ORDER: [Half; 2] = [Half::T5, Half::P6];
    /// The order of the halves for the gain words.
    pub(super) const GAIN_ORDER: [Half; 2] = [Half::P6, Half::T5];

    /// The place in a pair of `GainTrim`.
    pub(super) const fn index(self) -> usize {
        match self {
            Half::T5 => 0,
            Half::P6 => 1,
        }
    }

    /// The bits of `SETUP24_HI` above the address: which half takes the word.
    /// HYPOTHESIS: ball T5 selects the half of CH2 and ball P6 that of CH1; a gain word to one half
    /// on a unit with a signal on one input would prove it.
    const fn select_bit(self) -> u16 {
        match self {
            Half::T5 => setup24_hi::SELECT.put(1 << 0),
            Half::P6 => setup24_hi::SELECT.put(1 << 1),
        }
    }
}

/// A register of the ADC and its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetupWord {
    pub address: u8,
    pub value: u16,
}

const fn word(address: u8, value: u16) -> SetupWord {
    SetupWord { address, value }
}

/// Two switches of the test pattern; what each of them does alone is not known.
const PATTERN_SWITCH_6C_ON: SetupWord = word(0x6C, 0x0004);
const PATTERN_SWITCH_6C_OFF: SetupWord = word(0x6C, 0x0000);
const PATTERN_SWITCH_1E_ON: SetupWord = word(0x1E, 0x8127);
const PATTERN_SWITCH_1E_OFF: SetupWord = word(0x1E, 0x0127);
/// The two bytes of the test pattern, each sent for 5 samples: every lane turns over with each
/// change of the byte.
const PATTERN_BYTES: SetupWord = word(0x70, 0x827D);
const _: () = assert!(
    PATTERN_BYTES.value >> 8 ^ PATTERN_BYTES.value & 0xFF == 0xFF,
    "a lane that is equal in both bytes never turns over: the lane check would call it bad"
);

const UNKNOWN_2E: SetupWord = word(0x2E, 0xFFFF);
const UNKNOWN_12: SetupWord = word(0x12, 0x4ADD);
/// The fixed bits are not known; the fields are `Delays`.
const CLOCK_DELAYS_BASE: SetupWord = word(CLOCK_DELAYS, 0xF101);
const CLOCK_DELAYS: u8 = 0x29;
const UNKNOWN_30: SetupWord = word(0x30, 0x0007);
const UNKNOWN_13: SetupWord = word(0x13, 0x8038);
/// A gain register, but bits 15 to 13 are not known; the first gain word clears them.
const UNKNOWN_BITS_08: SetupWord = word(0x08, 0xE600);
const UNKNOWN_24: SetupWord = word(0x24, 0x0127);
const UNKNOWN_2D: SetupWord = word(0x2D, 0x0044);
const UNKNOWN_15: SetupWord = word(0x15, 0x0103);
const UNKNOWN_0F: SetupWord = word(0x0F, 0x4008);

const PATTERN_ON: [SetupWord; 3] = [PATTERN_SWITCH_6C_ON, PATTERN_BYTES, PATTERN_SWITCH_1E_ON];

/// What each half gets after `UNKNOWN_2E`. `UNKNOWN_BITS_08` goes out twice.
/// GUESS: 0x2A is the range of the clock input; its value goes with the sample clock of the board.
const fn setup(clock_range_2a: u16) -> [SetupWord; 15] {
    [
        UNKNOWN_12,
        CLOCK_DELAYS_BASE,
        word(0x2A, clock_range_2a),
        UNKNOWN_30,
        UNKNOWN_13,
        UNKNOWN_BITS_08,
        UNKNOWN_24,
        UNKNOWN_2D,
        UNKNOWN_15,
        GainTrim::NEUTRAL.word(0x02),
        GainTrim::NEUTRAL.word(0x05),
        UNKNOWN_BITS_08,
        GainTrim::NEUTRAL.word(0x0B),
        GainTrim::NEUTRAL.word(0x0E),
        UNKNOWN_0F,
    ]
}

const GAIN_REGISTERS: [u8; 6] = [0x02, 0x05, 0x08, 0x0B, 0x0E, GAIN_REGISTER_11];
/// The gain register with its fields in other places.
const GAIN_REGISTER_11: u8 = 0x11;

/// The two delays of the clock of the ADC against its data, 0 to 7 each. They act only through a
/// whole new start of the ADC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delays {
    first: u8,
    second: u8,
}

impl Delays {
    /// Both delays at their shortest.
    pub const ZERO: Delays = Delays { first: 0, second: 0 };

    /// None = a delay above 7.
    pub const fn new(first: u8, second: u8) -> Option<Delays> {
        if first > 7 || second > 7 { None } else { Some(Delays { first, second }) }
    }

    /// The first delay counted up with its three bits in reverse, 0 4 2 6 1 5 3 7 and 0 again:
    /// values far apart come first, so a window of good ones is met early. The second one stays.
    pub(super) const fn next(self) -> Delays {
        const ONE_OF_THREE_BITS: u8 = 1 << 5;
        let first = self.first.reverse_bits().wrapping_add(ONE_OF_THREE_BITS).reverse_bits();
        Delays { first, ..self }
    }

    pub(super) const fn first(self) -> u8 {
        self.first
    }

    const fn field(self) -> u16 {
        (self.first as u16) << 4 | (self.second as u16) << 1
    }
}

/// Gain trim of one half of the ADC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GainTrim {
    /// Bits 3:0 coarse, bits 6:4 fine, both two's complement.
    bits: u8,
}

impl GainTrim {
    /// Coarse and fine at 0.
    pub const NEUTRAL: GainTrim = GainTrim { bits: 0 };

    /// The trim of a gain cell of the calibration record: its bits 6:0; a larger cell is 0x7F.
    pub fn of_cell(cell: u16) -> GainTrim {
        GainTrim { bits: cell.min(0x7F) as u8 }
    }

    const fn word(self, address: u8) -> SetupWord {
        let (coarse, fine) = ((self.bits & 0xF) as u16, (self.bits >> 4) as u16);
        match address {
            GAIN_REGISTER_11 => word(address, 0x200E | coarse << 5 | fine << 9),
            _ => word(address, 0x0600 | self.bits as u16),
        }
    }
}

/// A word with the half that takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub half: Half,
    pub word: SetupWord,
}

impl Frame {
    /// Only while no frame runs (`link_status::S24_BUSY`).
    pub(super) fn send(self, bus: &mut impl Bus) {
        bus.set(SETUP24_LO, self.word.value);
        bus.set(SETUP24_HI, u16::from(self.word.address) | self.half.select_bit());
    }
}

/// Word `n` of a start of the ADC with the test pattern on; None = the start has been sent.
pub(super) fn start_frame<B: LinkBoard>(n: u8, delays: Delays) -> Option<Frame> {
    const SETUP_FROM: usize = 2 * PATTERN_ON.len() + 2;
    let setup = const { &setup(B::CLOCK_RANGE_2A) };
    let n = usize::from(n);
    let (half, mut word) = if n < 2 * PATTERN_ON.len() {
        (n / PATTERN_ON.len(), PATTERN_ON[n % PATTERN_ON.len()])
    } else if n < SETUP_FROM {
        (n - 2 * PATTERN_ON.len(), UNKNOWN_2E)
    } else {
        ((n - SETUP_FROM) / setup.len(), setup[(n - SETUP_FROM) % setup.len()])
    };
    if word.address == CLOCK_DELAYS {
        word.value |= delays.field();
        if Half::START_ORDER.get(half) == Some(&Half::T5) {
            word.value &= !B::CLEAR_29_ON_T5;
        }
    }
    Half::START_ORDER.get(half).map(|&half| Frame { half, word })
}

/// Word `n` after a good lane check: the test pattern off, then the gain of both halves
/// (`trims` = of `Half::T5` and `Half::P6`); None = all sent.
pub(super) fn finish_frame(n: u8, trims: [GainTrim; 2]) -> Option<Frame> {
    const PATTERN_OFF: [SetupWord; 2] = [PATTERN_SWITCH_6C_OFF, PATTERN_SWITCH_1E_OFF];
    const GAIN_FROM: usize = 2 * PATTERN_OFF.len();
    let n = usize::from(n);
    if n < GAIN_FROM {
        return Some(Frame { half: Half::START_ORDER[n % 2], word: PATTERN_OFF[n / 2] });
    }
    let n = n - GAIN_FROM;
    let &half = Half::GAIN_ORDER.get(n / GAIN_REGISTERS.len())?;
    gain_frame(half, n % GAIN_REGISTERS.len(), trims)
}

/// Gain word `n` of `half`; None = all sent.
pub(super) fn gain_frame(half: Half, n: usize, trims: [GainTrim; 2]) -> Option<Frame> {
    let &address = GAIN_REGISTERS.get(n)?;
    Some(Frame { half, word: trims[half.index()].word(address) })
}
