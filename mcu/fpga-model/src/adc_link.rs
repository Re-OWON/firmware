//! Model of the link rows of the FPGA of a link board and of the ADC behind them, for the
//! tests of the start of that ADC (fpgamap) and of the whole firmware (hds307s-fw).
use regs::Bus;
use regs::link_rows::{
    CMD_LANE_CLEAR, LANE_ALIGN_A, LANE_ALIGN_B, LINK_CTL, LINK_STATUS, SETUP24_HI, SETUP24_LO,
    SETUP32_HI, SETUP32_LO, lane_align, link_ctl, link_status,
};
use std::vec::Vec;

const RESET: u16 = link_ctl::LINK_RESET.mask();
const R5: u16 = link_ctl::LEVEL_R5.mask();

/// What the ADC side of the model does.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Adc {
    Good,
    /// Ball K3 has no clock.
    NoClock,
    /// Lane 3 of group B out of step, except with a first delay whose bit is set in `good`.
    DelayWindow {
        good: u8,
    },
    /// The lanes of one group keep their level.
    GroupStill {
        group_b: bool,
    },
}

/// The clock chip 8V97051 of the board hds2202_ls (`docs/developer/51-lvds-board-2202.md`): without
/// its set-up the ADC has no sample clock.
#[derive(Default)]
pub struct ClockChip {
    word_lo: u16,
    frame_ends_ms: u32,
    /// Bit n = register n (the low three bits of a word) was written.
    pub written: u8,
    /// `link_status::S32_BUSY` never ends.
    pub bus_stuck: bool,
}

/// The link rows of the FPGA (`docs/developer/50-lvds-board.md`): a word is taken only while no
/// frame runs, the lane check counts from its clear with the test pattern on. An access to another
/// row panics, and so does a word that the FPGA would ignore.
pub struct LinkModel {
    pub adc: Adc,
    /// The time of the next access; the test moves it on.
    pub now_ms: u32,
    /// None = the FPGA makes the sample clock, the rows of the clock chip are not used.
    pub clock_chip: Option<ClockChip>,
    levels: u16,
    /// The ADC is on and had its reset (ball R5 at 0).
    adc_reset: bool,
    word_lo: u16,
    /// `LINK_CTL` ('c'), the lane clear ('l'), whole words ('5' to ball T5, '6' to P6,
    /// 'k' to the clock chip).
    pub log: Vec<(char, u32)>,
    frame_ends_ms: u32,
    /// The first delay of each half (word 0x29).
    delay: [u8; 2],
    /// Each half of the ADC sends its test pattern.
    pub pattern: [bool; 2],
    /// Releases of the link with the ADC on: one per start.
    pub releases: u8,
    cleared_ms: Option<u32>,
    /// `link_status::LOCK_LOST` or `SLIP` of a link that is lost; `link_ctl::LINK_RESET` and the
    /// lane clear end it.
    pub lost: u16,
}

impl LinkModel {
    pub fn new(adc: Adc) -> LinkModel {
        LinkModel {
            adc,
            now_ms: 0,
            clock_chip: None,
            levels: 0xF,
            adc_reset: false,
            word_lo: 0,
            log: Vec::new(),
            frame_ends_ms: 0,
            delay: [0; 2],
            pattern: [false; 2],
            releases: 0,
            cleared_ms: None,
            lost: 0,
        }
    }

    pub fn with_clock_chip(adc: Adc) -> LinkModel {
        LinkModel { clock_chip: Some(ClockChip::default()), ..LinkModel::new(adc) }
    }

    /// Rows of the link; an access to another one panics.
    pub fn has_row(reg: u8) -> bool {
        (LINK_CTL.addr()..=LANE_ALIGN_B.addr()).contains(&reg)
    }

    /// The FPGA is configured again: its rows are at their power-up values, the ADC is off.
    pub fn load_image(&mut self) {
        *self = LinkModel {
            adc: self.adc,
            now_ms: self.now_ms,
            clock_chip: self.clock_chip.take(),
            log: std::mem::take(&mut self.log),
            releases: self.releases,
            ..LinkModel::new(self.adc)
        };
    }

    fn locked(&self) -> bool {
        let sampled = self.clock_chip.as_ref().is_none_or(|chip| chip.written == 0xFF);
        self.levels & RESET == 0 && self.adc != Adc::NoClock && sampled
    }

    fn align(&self, group_b: bool) -> u16 {
        let watched = self.cleared_ms.is_some_and(|t| self.now_ms > t);
        if !self.locked() || !watched || self.pattern != [true; 2] {
            return 0;
        }
        if self.adc == (Adc::GroupStill { group_b }) {
            return 0;
        }
        let outside = |good: u8| self.delay.iter().any(|&delay| good >> delay & 1 == 0);
        let off = matches!(self.adc, Adc::DelayWindow { good } if outside(good));
        lane_align::LANE_0_TOGGLED | if off && group_b { 1 << 3 } else { 0 }
    }

    fn take_word(&mut self, hi: u16) {
        assert!(self.now_ms >= self.frame_ends_ms, "a word while a frame runs is lost");
        let released = self.levels & (R5 | RESET) == R5;
        assert!(self.adc_reset && released, "a word needs an ADC that was reset and is released");
        self.frame_ends_ms = self.now_ms + 1;
        let address = u32::from(hi & 0xFF);
        let (half, name) = match hi >> 8 {
            1 => (0, '5'),
            2 => (1, '6'),
            select => panic!("select bits {select:#b}"),
        };
        if address == 0x29 {
            assert_eq!(self.cleared_ms, None, "a delay needs a whole new start");
            self.delay[half] = (self.word_lo >> 4 & 7) as u8;
        }
        match (address, self.word_lo) {
            (0x6C, lo) => self.pattern[half] = lo & 4 != 0,
            // the ADC may drop its clock while its clock set-up changes
            (0x29, _) if self.locked() => self.lost = link_status::LOCK_LOST,
            (0x1E, lo) => self.pattern[half] &= lo >> 15 == 1,
            _ => {}
        }
        self.log.push((name, address << 16 | u32::from(self.word_lo)));
    }
}

impl Bus for LinkModel {
    fn write_raw(&mut self, reg: u8, value: u16) {
        if reg == LINK_CTL.addr() {
            self.log.push(('c', value.into()));
            if value & RESET != 0 {
                (self.lost, self.cleared_ms) = (0, None);
            }
            let adc_on = value & (link_ctl::LEVEL_R7.mask() | link_ctl::LEVEL_P7.mask()) == 0;
            self.adc_reset = adc_on && (self.adc_reset || value & R5 == 0);
            if self.levels & !value & RESET != 0 && adc_on {
                self.releases += 1;
            }
            self.levels = value;
        } else if reg == SETUP24_LO.addr() {
            self.word_lo = value;
        } else if reg == SETUP24_HI.addr() {
            self.take_word(value);
        } else if let Some(chip) = self.clock_chip.as_mut().filter(|_| reg == SETUP32_LO.addr()) {
            chip.word_lo = value;
        } else if let Some(chip) = self.clock_chip.as_mut().filter(|_| reg == SETUP32_HI.addr()) {
            assert!(!chip.bus_stuck && self.now_ms >= chip.frame_ends_ms, "a lost clock chip word");
            chip.frame_ends_ms = self.now_ms + 1;
            chip.written |= 1 << (chip.word_lo & 7);
            self.log.push(('k', u32::from(value) << 16 | u32::from(chip.word_lo)));
        } else if reg == CMD_LANE_CLEAR.addr() {
            self.log.push(('l', 0));
            (self.lost, self.cleared_ms) = (0, Some(self.now_ms));
        } else {
            panic!("write {reg:#04x}: not a row the start may write");
        }
    }

    fn read_raw(&mut self, reg: u8) -> u16 {
        if reg == LINK_STATUS.addr() {
            let busy = self.now_ms < self.frame_ends_ms;
            let chip_busy = |chip: &ClockChip| chip.bus_stuck || self.now_ms < chip.frame_ends_ms;
            u16::from(self.locked())
                | self.lost
                | if busy { link_status::S24_BUSY } else { 0 }
                | if self.clock_chip.as_ref().is_some_and(chip_busy) {
                    link_status::S32_BUSY
                } else {
                    0
                }
        } else if reg == LANE_ALIGN_A.addr() || reg == LANE_ALIGN_B.addr() {
            self.align(reg == LANE_ALIGN_B.addr())
        } else {
            panic!("read {reg:#04x}: not a row the start may read");
        }
    }
}
