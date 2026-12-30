//! Crate-level host tests of fpgamap: the shared test helpers (the recording register file `Rec`,
//! the unit-eye model `Eye`, the scan helpers) and one file per behaviour in tests/: register
//! tables (`reg_tables`, `Wide` word order), the capture phase (`phase_*`: search, measurement,
//! scan / check / centring on the `Eye` model, stored-phase choice, scan setup), `image_gate`
//! (scope features only on this register map), `v3stim` (the write lists of the FPGA simulation),
//! `ui_lists` (UI frame lists and their expected frames), `run_passes`, `screen_reads`,
//! `table_preview`.
use super::*;
use regs::addr::*;
use regs::{SAMPLE_RELOAD, W_SLICES, WIDE_ROWS};
use scope_core::acq::Sweep;
use scope_core::fe::FrontEnd;
use scope_core::readout::{Holder::Scan, test_claim};

use fpga_model::{
    Answers, Behaviour, Fmt, Otherwise, Record, RegFile, Status, Take, Words, Written,
};

/// Ends a test that needs the phase stepper on a board without one: nothing moves the sampling
/// phase there, and no start scans (`Acquire::choose_phase`).
macro_rules! needs_phase_stepper {
    () => {
        if regs::PHASE_STEPPER.is_none() {
            return;
        }
    };
}

/// The board of this build is the HDS2202: each channel has its own converter at 125 MSa/s at
/// most, so there is no SINGLE record and no 64K. Told by the board code, never by the constant the
/// code under test reads.
pub(crate) fn is_hds2202() -> bool {
    regs::image_kind::BOARD_CODE == regs::board::HDS2202_LS
}

mod held_screen_reads;
mod image_gate;
mod phase_calibrate;
mod phase_choice;
mod phase_measure;
mod phase_scan_setup;
mod phase_search;
mod reg_tables;
mod run_passes;
mod screen_reads;
mod table_preview;
mod ui_lists;
mod v3stim;

/// The running record of a start with `s` (`Acquire::record`).
pub(crate) fn started(s: &scope_core::setup::Setup) -> scope_core::record_view::RecordView {
    scope_core::record_view::RecordView {
        split: s.acq().split_i16(),
        ..scope_core::record_view::RecordView::RUNNING
    }
}

/// The plain recording register file: writes logged, every read 0.
type Rec = RegFile;

/// Pops of the record FIFO in the model's log (a word holds one sample of each channel).
fn pops<B: Behaviour>(b: &RegFile<B>) -> usize {
    b.reads_of(RECORD_FIFO)
}

/// STATUS reads TAKE_READY from poll `ready_after + 1` on (polls counted from the start); every
/// FIFO word holds the sample `a` of CH1 (low byte) and `b` of CH2 (high byte).
fn fifo(
    ready_after: u32,
    a: i8,
    b: i8,
) -> RegFile<(Status, Words<impl FnMut(usize) -> u16>, Otherwise)> {
    RegFile::with((
        Status::after(ready_after, regs::status::TAKE_READY),
        Words::new(move |_| u16::from(a as u8) | u16::from(b as u8) << 8),
        Otherwise(0xDEAD),
    ))
}

/// The scan context of the phase tests: the default scan window, `polls` polls per record, `ofs` =
/// the offsets to centre with, `log` gets every record.
fn scan_ctx<'a>(
    polls: u32,
    trace: &'a mut phase::Trace,
    ofs: Option<&'a phase::Offsets>,
    log: &'a mut dyn FnMut(u8, &phase::Record),
) -> phase::ScanCtx<'a> {
    phase::ScanCtx { window: scan_window().0, polls, trace, log, ofs }
}

/// The scan window of the records (`phase::measure`): the display window of the scan setup, placed
/// by its setup.
fn scan_window() -> (phase::ScanWindow, [(u8, u16); 3]) {
    let scan = phase::scan_setup(&Default::default());
    let mut rows = Rec::default();
    window::write(
        &mut rows,
        &scope_core::setup::display_window(&scan, &scope_core::record_view::RecordView::RUNNING),
        scan.place(&crate::tests::started(&scan)),
    );
    (phase::ScanWindow::of(&scan), rows.writes().try_into().expect("a window is three rows"))
}

/// FIFO words count up from `next` (one per pop): CH1 the code k, CH2 the code k + 7 (a byte each,
/// wrapping).
fn ramp(next: i8) -> RegFile<(Status, Words<impl FnMut(usize) -> u16>, Otherwise)> {
    let word = move |k: usize| {
        let a = next.wrapping_add(k as i8);
        u16::from(a as u8) | u16::from(a.wrapping_add(7) as u8) << 8
    };
    RegFile::with((Status::ready(regs::status::TAKE_READY), Words::new(word), Otherwise(0xDEAD)))
}

/// Device eye model: CH1 (lane a) glitches at 60..63 and 0..1, CH2 (lane b) at 30..34 (its glitch
/// words 2c00 replace the negative ones: unmixed but dirty); lane b sits at 0000 (no flip, so no
/// glitch either) in the records `unsettled` covers; READY never comes when `ready` is false.
struct EyeScene {
    target: u16,
    phase: u8,
    records: u32,
    pops: u32,
    unsettled: std::ops::Range<u32>,
    ready: bool,
    zone_a: bool,
    /// Lane b's eye zone (device CH2: 30..=34).
    zone_b: std::ops::RangeInclusive<u8>,
    /// READY polls of a record that read 0 before it reads 1 (slow / forced records)
    ready_after: u32,
    ready_polls: u32,
    /// Low-duty lane b (device CH2): flipping words of lane b in record r (the rest 0000); None =
    /// every other word.
    b_flips: Option<fn(u32) -> u32>,
    /// Lane b's flipping words from the OFFSET_CH2 value written (centring model); overrides
    /// `b_flips` once written.
    b_by_dac: Option<fn(u16) -> u32>,
    ofs_b: Option<u16>,
    /// Lane b reads all negative (below the flip) instead of all zero while `unsettled` covers the
    /// record.
    unsettled_negative: bool,
    /// From this record on lane a glitches at every phase (a large input: no clean phase; the
    /// settle at FALLBACK comes first).
    all_bad_from: Option<u32>,
}
/// The eye model on the register file (fields through `Deref`: `e.records`, `e.zone_a`).
type Eye = RegFile<EyeScene>;
fn eye(unsettled_from: u32, unsettled_to: u32) -> Eye {
    RegFile::with(EyeScene {
        target: 0,
        phase: 0,
        records: 0,
        pops: 0,
        unsettled: unsettled_from..unsettled_to,
        ready: true,
        zone_a: true,
        zone_b: 30..=34,
        ready_after: 0,
        ready_polls: 0,
        b_flips: None,
        b_by_dac: None,
        ofs_b: None,
        unsettled_negative: false,
        all_bad_from: None,
    })
}
impl Behaviour for EyeScene {
    fn write(&mut self, reg: u8, value: u16, _: &Written) {
        let (target, walk) =
            regs::PHASE_STEPPER.map(|(target, walk)| (target.addr(), walk.addr())).unzip();
        match reg {
            _ if Some(reg) == target => self.target = value,
            regs::addr::OFFSET_CH2 => self.ofs_b = Some(value),
            _ if Some(reg) == walk => {
                self.phase = (0..phase::PERIOD).find(|&p| phase::encode(p) == self.target).unwrap();
            }
            crate::regs::addr::CMD_RELEASE => {
                self.records += 1;
                self.pops = 0;
                self.ready_polls = 0;
            }
            _ => {}
        }
    }
    /// RECORD_FIFO word k of a record: {CH2, CH1} bytes. Lane a: 0 / -2 alternate (the flip at
    /// GND), -120 for -2 inside its eye zone; lane b: 0 / -2 alternate, or `b_flips` / `b_by_dac`
    /// flipping words first, +44 for -2 inside its zone; lane b is 0 while `unsettled` covers the
    /// record.
    fn read(&mut self, reg: u8, _: &Written) -> Option<u16> {
        let p = self.phase;
        Some(match reg {
            regs::addr::STATUS => {
                self.ready_polls += 1;
                if self.ready && self.ready_polls > self.ready_after {
                    regs::status::TAKE_READY
                } else {
                    0
                }
            }
            regs::addr::RECORD_FIFO => {
                let k = self.pops;
                self.pops += 1;
                let flip = |on: bool| if on { 0xFEu8 } else { 0x00 };
                let b_words = match (self.b_by_dac, self.ofs_b) {
                    (Some(f), Some(d)) => Some(f(d)),
                    _ => self.b_flips.map(|f| f(self.records)),
                };
                let a = flip(k % 2 == 1);
                let all_bad = self.all_bad_from.is_some_and(|from| self.records >= from);
                let a = if (all_bad || self.zone_a && (p >= 60 || p <= 1)) && a != 0 {
                    0x88
                } else {
                    a
                };
                let b = flip(b_words.map_or(k % 2 == 1, |w| k < w));
                let b = if self.unsettled.contains(&self.records) {
                    if self.unsettled_negative { 0xFE } else { 0x00 }
                } else if self.zone_b.contains(&p) && b != 0 {
                    0x2c
                } else {
                    b
                };
                u16::from(a) | u16::from(b) << 8
            }
            _ => 0xDEAD,
        })
    }
}

/// `phase::calibrate` over the scan setup's window with `polls` per record, no budget limit.
fn calibrate_short<B: Bus>(
    bus: &mut B,
    claim: &mut scope_core::readout::Claim,
    polls: u32,
    wait: &mut dyn FnMut(),
) -> phase::Scan {
    calibrate_traced(bus, claim, polls, u32::MAX, wait, &mut phase::Trace::default())
}

/// `calibrate_short` with a total poll budget, filling `trace`.
fn calibrate_traced<B: Bus>(
    bus: &mut B,
    claim: &mut scope_core::readout::Claim,
    polls: u32,
    budget: u32,
    wait: &mut dyn FnMut(),
    trace: &mut phase::Trace,
) -> phase::Scan {
    let mut no_log = |_: u8, _: &phase::Record| {};
    let cx = scan_ctx(polls, trace, None, &mut no_log);
    phase::calibrate(bus, claim, budget, wait, cx)
}

/// A finished record of `acq`: PRE elements, the trigger element (lane 0), POST elements, written
/// across the end of its ring. Code -50 before the trigger sample, +50 from it; CH2 of a DUAL
/// record the opposite. No other byte of the ring is written (`Record::FILL`, above 0): a window
/// that begins before the record shows a rising edge there.
fn step_record(acq: &scope_core::acq::Acq) -> Record {
    let regs = acq.derive().regs;
    let fmt = if regs.single() { Fmt::Single } else { Fmt::Dual };
    let trigger = regs.pre as usize * fmt.per_elem();
    let samples = (regs.pre as usize + 1 + regs.post as usize) * fmt.per_elem();
    let step: Vec<i8> = (0..samples).map(|s| if s >= trigger { 50 } else { -50 }).collect();
    let opposite: Vec<i8> = step.iter().map(|c| -c).collect();
    let ch2: &[i8] = if regs.single() { &[] } else { &opposite };
    let n = regs.ring_log2();
    Record::new(fmt, n, Record::capacity(fmt, n) - 5, [&step, ch2], Some((regs.pre as usize, 0)))
}

/// First point above the step's middle (code > 0).
fn rising(codes: &[i8]) -> usize {
    codes.iter().position(|&c| c > 0).expect("a rising crossing")
}
