//! The balls between the ADC and the FPGA.

/// Lane n: bits 0 to 7 of group A, then bits 0 to 7 of group B. The ball is the one leg of the
/// LVDS pair that names it.
pub const LANES: [&str; 16] = [
    "B3", "B2", "C1", "C3", "D3", "E2", "F2", "G3", "H2", "J3", "K2", "L3", "M2", "N3", "P2", "R2",
];
/// The clock that comes with the lanes.
pub const CAPTURE_CLOCK: &str = "K3";
/// The clock outputs of the FPGA to the ADC.
pub const SAMPLE_CLOCKS: [&str; 2] = ["J6", "K5"];

/// The time of a sample on the HDS2202 board, in femtoseconds: 1 GSa/s per channel, so K3 = 500 MHz
/// and 1 Gbit/s per lane. A constant of the board: the words of its clock chip give 1000 / 26 of a
/// reference. HYPOTHESIS: the reference is 26 MHz; `link_rate` on an instrument.
pub const HDS2202_SAMPLE_FS: u64 = 1_000_000;

/// Index into `LANES`, always below 16.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lane(u8);

impl Lane {
    /// None = no lane at this ball.
    pub fn at(ball: &str) -> Option<Lane> {
        (0u8..).zip(LANES).find(|&(_, name)| name == ball).map(|(n, _)| Lane(n))
    }
    pub(crate) fn mask(self) -> u16 {
        1 << self.0
    }
}

/// One of the two converters in the chip, named by the ball that selects it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Half {
    T5,
    P6,
}

impl Half {
    pub const BOTH: [Half; 2] = [Half::T5, Half::P6];
    pub(crate) fn select(self) -> SetupBall {
        match self {
            Half::T5 => SetupBall::SelectT5,
            Half::P6 => SetupBall::SelectP6,
        }
    }
}

/// The slow outputs of the FPGA to the ADC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupBall {
    Data,
    Clock,
    SelectT5,
    SelectP6,
    ResetN,
    PowerDownR7,
    PowerDownP7,
}

/// The levels of the slow balls, index = `SetupBall as usize`.
pub type SetupLevels = [bool; 7];

impl SetupBall {
    /// In the order of the enum.
    pub const ALL: [SetupBall; 7] = [
        SetupBall::Data,
        SetupBall::Clock,
        SetupBall::SelectT5,
        SetupBall::SelectP6,
        SetupBall::ResetN,
        SetupBall::PowerDownR7,
        SetupBall::PowerDownP7,
    ];
    pub fn name(self) -> &'static str {
        match self {
            SetupBall::Data => "T4",
            SetupBall::Clock => "P5",
            SetupBall::SelectT5 => "T5",
            SetupBall::SelectP6 => "P6",
            SetupBall::ResetN => "R5",
            SetupBall::PowerDownR7 => "R7",
            SetupBall::PowerDownP7 => "P7",
        }
    }
    pub(crate) fn of(self, levels: &SetupLevels) -> bool {
        levels[self as usize]
    }
}

/// The outputs of the FPGA to the clock chip of the HDS2202 board, bus S32.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockChipBall {
    Data,
    Clock,
    Select,
}

/// The levels of S32, index = `ClockChipBall as usize`.
pub type ClockChipLevels = [bool; 3];

impl ClockChipBall {
    /// In the order of the enum.
    pub const ALL: [ClockChipBall; 3] =
        [ClockChipBall::Data, ClockChipBall::Clock, ClockChipBall::Select];
    pub fn name(self) -> &'static str {
        match self {
            ClockChipBall::Data => "E8",
            ClockChipBall::Clock => "D8",
            ClockChipBall::Select => "E7",
        }
    }
    pub(crate) fn of(self, levels: &ClockChipLevels) -> bool {
        levels[self as usize]
    }
}
