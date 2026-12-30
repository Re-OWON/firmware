//! What the ADC of the board needs before samples come (`AdcSide`), chosen at build time by the
//! board of the register table (`HDS_BOARD`, default hds307s; `docs/developer/50-lvds-board.md`).
use core::convert::Infallible;
use regs::Bus;
use regs::board::{HDS307S, HDS2102_LS, HDS2202_LS};
use regs::image_kind::BOARD_CODE;
use scope_core::fe::GainCell;

pub mod lvds;

/// The start of the ADC and the watch over its link, polled by the main loop. While `down` says
/// that no samples come, no acquisition starts (`acquire::StartPort::adc_down`).
pub trait AdcSide: Sized {
    /// Why no samples come.
    type Down: Into<AdcDown>;
    const NEW: Self;
    /// The FPGA has a new image: everything from the beginning.
    fn restart(&mut self);
    /// The user asks for samples: a start that has given up begins again, else nothing changes.
    fn retry(&mut self);
    /// The gain cells of the calibration record for the ranges of CH1 and CH2, before each `poll`;
    /// an ADC without a gain of its own does not `read` them.
    fn set_gain_cells(&mut self, _read: impl FnOnce() -> [u16; 2]) {}
    /// One step; true when `down` has changed by it: the caller starts the acquisition again.
    fn poll(&mut self, bus: &mut impl Bus, now_ms: u32) -> bool;
    /// None = the samples of the core come from the ADC.
    fn down(&self) -> Option<Self::Down>;
    /// The delay of the ADC in use, for a report; None = the ADC has none.
    fn delay(&self) -> Option<u8> {
        None
    }
}

/// Why no samples come, for the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdcDown {
    /// A start runs: it ends in `Failed` or with samples.
    Starting,
    /// No start by itself any more.
    Failed(lvds::LinkFault),
}

/// An ADC that sends samples as soon as it has a clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlwaysOn;

/// `AlwaysOn` is never down: this has no value, and code for it costs nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NeverDown(Infallible);

impl From<NeverDown> for AdcDown {
    fn from(never: NeverDown) -> AdcDown {
        match never.0 {}
    }
}

impl AdcSide for AlwaysOn {
    type Down = NeverDown;
    const NEW: AlwaysOn = AlwaysOn;
    fn restart(&mut self) {}
    fn retry(&mut self) {}
    fn poll(&mut self, _bus: &mut impl Bus, _now_ms: u32) -> bool {
        false
    }
    fn down(&self) -> Option<NeverDown> {
        None
    }
}

/// The board with the code `CODE`. A code without a line here does not compile.
pub struct Board<const CODE: u16>;

pub trait BoardParts {
    type Adc: AdcSide;
    const GAIN_CELL: GainCell;
}
impl BoardParts for Board<HDS307S> {
    type Adc = AlwaysOn;
    const GAIN_CELL: GainCell = GainCell::Factor;
}
impl BoardParts for Board<HDS2102_LS> {
    type Adc = lvds::LvdsLink<lvds::Hds2102>;
    const GAIN_CELL: GainCell = GainCell::AdcTrim;
}
impl BoardParts for Board<HDS2202_LS> {
    type Adc = lvds::LvdsLink<lvds::Hds2202>;
    const GAIN_CELL: GainCell = GainCell::AdcTrim;
}

/// The ADC of the board this firmware is built for.
pub type BoardAdc = <Board<BOARD_CODE> as BoardParts>::Adc;
/// How the calibration record of that board is read.
pub const GAIN_CELL: GainCell = <Board<BOARD_CODE> as BoardParts>::GAIN_CELL;
pub type BoardAdcDown = <BoardAdc as AdcSide>::Down;
/// The image of that board can move the capture clock against the ADC.
pub const PHASE_STEPPER: bool = regs::PHASE_STEPPER.is_some();
