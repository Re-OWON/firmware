//! Test model of the compositor's trace port, built from fpga/hds307s/compose (`_layer_writers`,
//! the power-up content in `elaborate`, the frame-start swap in `_scan`), NOT from
//! `spans::push_lanes`, so the upload tests judge the writer against the port's rules:
//!  - span_ptr (0x68) latches {lane [11:9], column [8:0]}: lanes 0..2 = live traces, 3..6 = REF
//!    slots; a column > 299, the absent lane 7 or any of the bits [15:12] is a stream overrun
//!    (event [4]) (regmap_v3 row 0x68); the low 12 bits are still latched, so the words that follow
//!    land at that lane and column (lane 7: they are dropped, and lane 7 wraps to lane 0 after
//!    column 299, as `next_lane` in compose `_layer_writers` computes it);
//!  - each span_data (0x69) word goes to that lane at the column, a live lane in its back buffer
//!    (the one the LCD does not show), then column + 1 (9 bit), column 299 -> column 0 of the next
//!    lane (0 -> 1 -> 2 -> 0, 3 -> 4 -> 5 -> 6 -> 3);
//!  - cmd_span_swap (0x6A) requests the swap (`filled` toggles) only while none is pending; pending
//!    = filled != front (status [6]) until `frame()` (an LCD frame start) takes it;
//!  - both buffers of all live lanes and every REF slot start EMPTY (0x807F).
//!
//! Any live lane write or swap request while a swap is pending is counted in `pending_writes` (the
//! words would land in the buffer about to be shown, or the swap would be ignored): the upload
//! contract is "no write while pending". A `fpga_model::Behaviour`: the test drives it through
//! `fpga_model::RegFile` (`SpanPort::bus()`), which checks every access against the row kinds and
//! logs it; the port state is reached through the register file's `Deref`. Test builds only
//! (fpgamap tests; ui tests through the `span-port-model` feature, which brings fpga-model in as an
//! optional dependency; the fw enables neither).
use crate::regs;
use crate::spans::{EMPTY_WORD, SPAN_COLS, Span};

use fpga_model::{Behaviour, RegFile, Written};

/// Span RAM depth per buffer (compose block_ram 2 x 512: {buffer, column 9 bit}).
const RAM_COLS: usize = 512;

/// Live lanes of the port; lanes 3..6 are the REF slots, lane 7 is absent.
const LANES: usize = 3;
const REF_LANE0: usize = LANES;
const REFS: usize = 4;
const ABSENT_LANE: usize = REF_LANE0 + REFS;

pub struct SpanPort {
    lane: usize,
    col: usize,
    /// [lane][buffer][column]
    ram: [[[u16; RAM_COLS]; 2]; LANES],
    /// [slot][column]
    refs: [[u16; RAM_COLS]; REFS],
    /// The buffer the LCD shows.
    front: usize,
    /// Toggled by an accepted cmd_span_swap.
    filled: usize,
    /// Live lane writes (0x68 / 0x69) and swap requests (0x6A) while a swap was pending.
    pub pending_writes: u32,
    /// span_ptr writes with a column > 299, lane 7 or a bit in [15:12] (stream overrun, the
    /// register map event [4]).
    pub overruns: u32,
}

impl Default for SpanPort {
    fn default() -> Self {
        Self::new()
    }
}

impl SpanPort {
    pub const fn new() -> Self {
        SpanPort {
            lane: 0,
            col: 0,
            ram: [[[EMPTY_WORD; RAM_COLS]; 2]; LANES],
            refs: [[EMPTY_WORD; RAM_COLS]; REFS],
            front: 0,
            filled: 0,
            pending_writes: 0,
            overruns: 0,
        }
    }

    /// The port at power-up behind the recording register file (the bus the upload under test gets).
    pub fn bus() -> RegFile<SpanPort> {
        RegFile::with(SpanPort::new())
    }

    /// Status [6]: a requested swap not yet taken at a frame start.
    pub fn pending(&self) -> bool {
        self.filled != self.front
    }

    /// An LCD frame start: takes a pending swap.
    pub fn frame(&mut self) {
        self.front = self.filled;
    }

    /// The shown words of `lane`, plot columns 0..299.
    pub fn front(&self, lane: usize) -> &[u16] {
        &self.ram[lane][self.front][..SPAN_COLS]
    }

    /// The back buffer words of `lane`, plot columns 0..299.
    pub fn back(&self, lane: usize) -> &[u16] {
        &self.ram[lane][self.front ^ 1][..SPAN_COLS]
    }

    /// The words of REF slot `slot`, plot columns 0..299.
    pub fn reference(&self, slot: usize) -> &[u16] {
        &self.refs[slot][..SPAN_COLS]
    }

    /// The shown spans as the compositor reads its words (compose stage 3: top = word[15:8], bottom
    /// = word[7:0], both signed).
    pub fn front_spans(&self) -> [[Span; SPAN_COLS]; 2] {
        core::array::from_fn(|lane| {
            core::array::from_fn(|c| {
                let w = self.front(lane)[c];
                Span { top: (w >> 8) as u8 as i8, bottom: w as u8 as i8 }
            })
        })
    }
}

impl Behaviour for SpanPort {
    fn write(&mut self, reg: u8, value: u16, _: &Written) {
        let port = match reg {
            regs::addr::SPAN_PTR => value >> 9 & 7 < REF_LANE0 as u16,
            regs::addr::SPAN_DATA => self.lane < REF_LANE0,
            _ => reg == regs::addr::CMD_SPAN_SWAP,
        };
        if port && self.pending() {
            self.pending_writes += 1;
        }
        match reg {
            regs::addr::SPAN_PTR => {
                self.lane = (value >> 9) as usize & 7;
                self.col = value as usize & (RAM_COLS - 1);
                // compose span_beyond: the whole 16-bit pointer word counts, the low 12 bits are
                // taken either way
                if self.col > SPAN_COLS - 1 || self.lane == ABSENT_LANE || value >> 12 != 0 {
                    self.overruns += 1;
                }
            }
            regs::addr::SPAN_DATA => {
                let next = match self.lane.checked_sub(REF_LANE0) {
                    Some(slot) if slot < REFS => {
                        self.refs[slot][self.col] = value;
                        REF_LANE0 + (slot + 1) % REFS
                    }
                    // the absent lane 7: the word is dropped; the 3-bit lane register wraps 7 -> 0
                    Some(_) => 0,
                    None => {
                        self.ram[self.lane][self.front ^ 1][self.col] = value;
                        (self.lane + 1) % LANES
                    }
                };
                if self.col == SPAN_COLS - 1 {
                    (self.col, self.lane) = (0, next);
                } else {
                    self.col = (self.col + 1) & (RAM_COLS - 1);
                }
            }
            regs::addr::CMD_SPAN_SWAP => {
                if !self.pending() {
                    self.filled ^= 1;
                }
            }
            _ => {}
        }
    }

    /// STATUS: [6] SPAN_PENDING while a swap is pending, the other bits 0; every other read row is left to the model
    /// (0).
    fn read(&mut self, reg: u8, _: &Written) -> Option<u16> {
        (reg == regs::addr::STATUS)
            .then(|| if self.pending() { regs::status::SPAN_PENDING } else { 0 })
    }
}
