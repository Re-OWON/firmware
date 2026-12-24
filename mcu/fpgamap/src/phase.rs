//! ADC capture phase calibration: the scan that picks the PLL0 phase of the ADC capture clock.
//!
//! PLL0 moves the capture clock in steps (CAP_PHASE 0xB0 = absolute target: [8] negative, [7:0]
//! steps from the power-up phase; CMD_CAP_PHASE 0xB1 = walk there). At the power-up phase CH1
//! captures the mid-scale code flip 0x7F <-> 0x80 two data bits late (measured: 7 % of the words
//! 0xFF88 at GND). Eye scan on the device (4-step grid, 256 words per lane): CH1 fails at -4..0 (=
//! +60..+64), CH2 at +-32, every other phase clean; the pattern repeats every `PERIOD` steps (one 8
//! ns clock period, so a step is ~125 ps). Method and window choice: below the imports.
use crate::readout::Claim;
use crate::{Bus, regs};

mod choice;
pub use choice::*;

// Method: the scan visits all `PERIOD` phases with a read-out record per phase (both lanes,
// `scan_setup`), keeps which lane glitched at each, and takes the centre of the clean run that
// pairs the channels (`search`, below; `calibrate`: after a settle wait, and only from records
// where both lanes flip at GND). The scanned phase is stored per FPGA image id (settings); a
// configuration starts at the stored phase after a `check_logged` (no scan; a Glitch rescans); the
// scan runs when nothing is stored, in Self-cal (inputs open) and on PHASE SCAN.
// HYPOTHESIS: the eye is a property of image + board; no per-boot temperature tracking (window ~31
// steps wide).
//
// Which clean window pairs the channels (measured on the device, one sine on both inputs): the two
// clean runs are about 1..31 (27 to 31 steps, between lane a's bad zone and lane b's) and 33..59
// (between lane b's zone and lane a's). In the first the lanes are paired: at phase 16 CH2 is drawn
// 0.0 ns from CH1. In the second CH2 is drawn 8.0 ns (one ADC sample) ahead of CH1: at phase 46.
// The lane pairing is a property of the window, not of one phase in it. One channel at 250 MSa/s
// works in both windows (CH1 sine fit rms 0.68 px at 46, 0.63 px at 16), so there is no separate
// rule for that mode. `search` takes the run that starts after lane a's bad zone (else the run that
// ends at lane b's); a stored phase of an older block format is not used (settings: block "PHA3").

/// PLL0 steps per capture clock period (eye scan: -64, 0 and +64 fail alike on CH1).
pub const PERIOD: u8 = 64;
/// Phase used when no phase is clean (large input during the scan): the clean-eye centre of the eye scan on the device;
/// it lies in the run after lane a's bad zone (1..31), the window that pairs the channels (header).
pub const FALLBACK: u8 = 16;
/// A sample further than this from 0 (signed code) counts as a glitch during the scan. The scan
/// runs in the least sensitive range with the input near GND (noise flips the mid-scale code);
/// glitch codes seen: -120, +44, +117..119 (on the device).
pub const LIMIT: i8 = 12;
/// Read-out words per record: one sample of each lane per word.
pub const WORDS: usize = 512;
/// Range of the scan (1 V/div): at GND the code flips -1/0 (raw 0x7F/0x80, all bits) on both lanes
/// there (eye scan eye). In the least sensitive range (RANGE_MAX) CH1 did not flip and its bad zone
/// stayed invisible: scan -> 63, inside it. Offset calibration puts GND at 0.
/// HYPOTHESIS: the flip holds on every unit at this range; a unit with GND off code 0 shows it
///     wrong.
pub const SCAN_RANGE: u8 = 10;
/// Timebase of the scan (500 us/div, as in the eye scan).
pub const SCAN_TB: u8 = 15;

/// The scan setup: the default setup (`Setup::default`) with both channels on, DC, SCAN_RANGE, centred, not inverted, SCAN_TB, auto
/// sweep, Sample acquisition (the scan reads Sample records like Self-cal; no segments, no low-pass, edge trigger without
/// holdoff, no XY, whatever the user has set: segments would judge all 64 phases on one record, a low-pass would shrink the
/// glitch codes below LIMIT, a long holdoff would outlast the record wait). Only the bandwidth limit is the user's: the scan
/// calibrates on that front end path (`ScanHost::cal(bw_limit)`).
#[expect(
    clippy::field_reassign_with_default,
    reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
)]
pub fn scan_setup(user: &crate::start::Setup) -> crate::start::Setup {
    let mut s = crate::start::Setup::default();
    s.bw_limit = user.bw_limit;
    for ch in s.ch.iter_mut() {
        ch.on = true;
        ch.coupling = crate::fe::Coupling::Dc;
        ch.range = SCAN_RANGE;
        ch.pos = 0;
        ch.invert = false;
    }
    s.tb = SCAN_TB;
    s.sweep = crate::acq::Sweep::Auto;
    s.mode = crate::start::AcqMode::Sample;
    s
}

/// CAP_PHASE register value for a phase 0..PERIOD-1: the shorter walk (|value| <= PERIOD / 2).
pub fn encode(phase: u8) -> u16 {
    let p = phase % PERIOD;
    if p <= PERIOD / 2 { u16::from(p) } else { 0x100 | u16::from(PERIOD - p) }
}

/// Move the capture clock to `phase`.
pub fn apply<B: Bus>(bus: &mut B, phase: u8) {
    bus.set(regs::CAP_PHASE, encode(phase));
    bus.strobe_word(regs::CMD_CAP_PHASE, 1);
}

/// The read-out window of the scan records: the display window of the scan setup. It is a ZIP window, so each sample
/// read is the maximum or the minimum of a group of captured samples; the sign counts below were measured on such
/// samples (a lane at the flip shows 512 of 1024: every minimum negative, every maximum not).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanWindow {
    window: crate::window::Window,
    at: crate::window::Place,
}

impl ScanWindow {
    /// The window for the running setup `scan` (`scan_setup`).
    pub fn of(scan: &crate::start::Setup) -> ScanWindow {
        ScanWindow {
            window: crate::start::display_window(scan, &crate::acquire::RecordView::RUNNING),
            at: scan.place(),
        }
    }
}

/// Samples (both bytes of a read-out word {CH2, CH1}, signed) further than `LIMIT` from 0.
pub fn glitches(words: impl IntoIterator<Item = u16>) -> u32 {
    let far = |b: u8| (b as i8).unsigned_abs() > LIMIT as u8;
    words.into_iter().map(|w| u32::from(far(w as u8)) + u32::from(far((w >> 8) as u8))).sum()
}

/// Samples of each sign (< 0, >= 0) each lane must show over a phase's judged records before a clean phase counts: the
/// scan only sees a bad phase where the GND code flips mid-scale (-1/0 = raw 0x7F/0x80, all bits). Settled records on the device
/// (1024 samples per lane): 516/508, 512/512, 802/222 negative/other. After a SLOT the scan ran before CH2
/// flipped, its zone stayed invisible and the centre landed next to it (30). The read-out of that time counted every
/// sample twice (its high byte was the sign): the constants here are half the counts of 1024. Summed over the phase's records, not
/// per record: on the device (PHASE LOG?, 5 scans) CH2 sits at 14..160 negative of 1024 per record at every phase (lane a
/// ~512), so a per-record 64 of 1024 voided 6 of 10 attempts on single dips while the lane kept flipping.
pub const MIN_SIGN: u32 = 32;
/// Samples of each sign per lane that make a record count as flipping in the settle wait: a lane whose offset has not
/// reached GND shows one sign only (0); the low-duty CH2 (>= 7 of 512) passes.
pub const SETTLE_SIGN: u32 = 2;
/// Records at FALLBACK before the scan, at most, until `SETTLED_RUN` in a row flip (~8.4 ms each:
/// ~8.4 s, inside the caller's budget). The lanes flip only once the channel offset DACs (PWM regs
/// 0x50/0x51, the FPGA pinout out46/out47, board RC filter) have settled after the scan setup's
/// offset step. Measured: CH2 stationary from 4 s after a SLOT on (the first records after a SLOT
/// were not logged).
/// HYPOTHESIS: the settle time is the RC time constant of that filter; the board schematic shows
///     it.
pub const SETTLE_RECORDS: u32 = 1000;
/// Flipping records in a row that end the settle wait (~170 ms).
/// HYPOTHESIS: 20 covers an offset still moving to GND; a sign missing after the wait shows it
///     wrong.
pub const SETTLED_RUN: u32 = 20;
/// Records a phase may take (after its discarded one) to collect `MIN_SIGN` of each sign on both lanes before the
/// scan is void (measured: CH2 ~30 of 512 negative per record, so 1..2 records as a rule).
pub const RETRIES: u32 = 8;
/// Offset centring before the scan (centring): a lane counts as centred on the code flip once its rarer sign has this many
/// of the 512 samples (20 %). Measured: CH2 at the scan range sat at 1..80 negative (0.2..16 %), drifting
/// with time, so the summed judgment alone needed up to ~30 records per phase.
pub const CENTRED: u32 = 103;
/// Trim steps of the centring, at most (half a code first, halved on every direction change).
pub const CENTRE_STEPS: u32 = 8;
/// Records after a trim step before its judged record (~100 ms; self-cal settles a full offset step within
/// autoset::settle_ms, ~3 records + 100 ms).
pub const CENTRE_SETTLE: u32 = 12;
/// First trim step, milli-codes.
pub const CENTRE_STEP_MILLI: i32 = 500;

/// The scan setup's offset DAC rows and their scale, for `centre`: `dac` = OFFSET_CH1/2 as written by the scan setup,
/// `span` = dac_hi - dac_lo of each channel at SCAN_RANGE (1 code of trace = span / (2 POS_SPAN) DAC codes, selfcal).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offsets {
    pub dac: [u16; 2],
    pub span: [i32; 2],
}

impl Offsets {
    /// OFFSET_CHn value for a trim of `milli` codes of trace on channel `c`.
    pub fn trimmed(&self, c: usize, milli: i32) -> u16 {
        let d = i64::from(milli) * i64::from(self.span[c])
            / (2 * i64::from(crate::fe::POS_SPAN) * 1000);
        (i64::from(self.dac[c]) + d).clamp(0, 0xFFFF) as u16
    }
}

/// The `Offsets` of `scan` (a `scan_setup`) as start::start writes them (fe::front_end).
pub fn scan_offsets(cal: &crate::fe::Cal, scan: &crate::start::Setup) -> Offsets {
    let r = |c: usize| scan.ch[c].range.clamp(crate::fe::RANGE_MIN, crate::fe::RANGE_MAX) as usize;
    let span = |c: usize| i32::from(cal.dac_hi[c][r(c)]) - i32::from(cal.dac_lo[c][r(c)]);
    Offsets { dac: crate::fe::front_end(cal, &scan.ch).offset, span: [span(0), span(1)] }
}

/// Scan attempts (settle + all phases) before `Scan::Unsettled`; only a voided scan is retried (a settle timeout means the
/// lanes do not flip at this input: a 2nd wait would time out too). The caller's total poll budget (calibrate_traced)
/// bounds the time (the free watchdog is ~19 s, handover.rs).
pub const ATTEMPTS: u32 = 2;

/// One read-out record of both lanes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    /// `glitches` over both lanes.
    pub glitches: u32,
    /// `glitches` per lane (lane a = CH1, lane b = CH2): which lane's bad zone the phase is in.
    pub lane_glitches: [u32; 2],
    /// Negative samples per lane (lane a, lane b; 0..=WORDS): the offset's side of GND (scan log).
    pub negative: [u16; 2],
}

/// One read-out record (`window` written, take, READY, `WORDS` pops, release), or None when READY did not come within
/// `polls` calls of `wait`. `claim`: the read-out claim (readout `Holder::Scan`) held around the phase choice (`window::take`).
pub fn measure<B: Bus>(
    bus: &mut B,
    claim: &mut Claim,
    window: &ScanWindow,
    polls: u32,
    mut wait: impl FnMut(),
) -> Option<Record> {
    crate::window::write(bus, &window.window, window.at);
    crate::window::take(bus, claim);
    let mut ready = false;
    for _ in 0..polls {
        if crate::window::ready(bus) {
            ready = true;
            break;
        }
        wait();
    }
    let mut rec = Record { glitches: 0, lane_glitches: [0; 2], negative: [0; 2] };
    if ready {
        for _ in 0..WORDS {
            let word = bus.pop(regs::RECORD_FIFO);
            rec.glitches += glitches([word]);
            for (n, sample) in rec.lane_glitches.iter_mut().zip(word.to_le_bytes()) {
                *n += glitches([u16::from(sample)]);
            }
            for (negative, sample) in rec.negative.iter_mut().zip(word.to_le_bytes()) {
                *negative += u16::from(sample >> 7);
            }
        }
    }
    crate::window::release(bus);
    ready.then_some(rec)
}

impl Record {
    /// Samples per lane of the rarer sign (min of negative, other).
    pub fn rarer(&self) -> [u32; 2] {
        self.negative.map(|n| u32::from(n).min(WORDS as u32 - u32::from(n)))
    }
}

/// Result of `check` (a stored phase checked).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    /// Both lanes flipped at GND and no record glitched at the stored phase.
    Clean,
    /// A record glitched at the stored phase (off the eye, or a large input crossing GND: the caller rescans).
    Glitch,
    /// No verdict: the lanes did not settle onto the GND flip (input not at GND, a fresh configuration) or did not flip
    /// enough at the phase, or READY did not come.
    Unproven,
}

/// Result of `calibrate`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scan {
    /// Centre of the clean run (or FALLBACK when every phase is clean).
    Centre(u8),
    /// Every phase had glitches (large input).
    NoClean,
    /// A lane did not flip at GND (one sign only) or READY did not come, in every attempt.
    Unsettled,
}

/// How the last `calibrate` went (the device reports Unsettled after a SLOT; PHASE? prints this so
/// SETTLE_RECORDS / ATTEMPTS can be sized from unit evidence instead of guessed).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trace {
    /// Attempts run (1..=ATTEMPTS).
    pub attempts: u8,
    /// Records the last attempt's settle wait took (SETTLE_RECORDS = it timed out; fewer = settled or no READY).
    pub settle_records: u32,
    /// The last attempt's settle wait ended without READY (a record never came).
    pub no_ready: bool,
    /// Phase that voided the last attempt (records stayed clean without `MIN_SIGN` of each sign over `RETRIES` records, or no READY); None = none.
    pub void_phase: Option<u8>,
    /// The poll budget ran out: calibrate_traced's total `budget`, or check_logged's `CheckBudget::verdict` (settle + judge).
    pub budget_out: bool,
    /// check_logged only: the centring's own budget (`CheckBudget::centre`) ran out; the check went on from the trim reached.
    pub centre_budget_out: bool,
    /// Offset trim per lane the centring ended at (milli-codes of trace; 0 = none or already centred).
    pub trim_milli: [i32; 2],
    /// Trim steps the centring took (0 = centred at once or no centring).
    pub centre_steps: u8,
}

/// Poll bounds of one calibrate: `per_record` = polls one record may take (the caller sizes it past the FPGA forced-record
/// timeout, autoset::AUTO_TIMEOUT_MS), `left` = polls the whole calibrate may still spend (watchdog bound). A record
/// with no polls left counts as no READY. `log` gets every record with the phase it was taken at (unit diagnosis).
struct Polls<'a, 'c> {
    claim: &'a mut Claim<'c>,
    window: ScanWindow,
    per_record: u32,
    left: u32,
    phase: u8,
    log: &'a mut dyn FnMut(u8, &Record),
}

/// `measure` within the budget (`wait` dyn: one instance per bus, not per caller closure type): the polls it waited are taken from `p.left`.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
fn take<B: Bus>(
    bus: &mut B,
    p: &mut Polls,
    wait: &mut dyn FnMut(),
    trace: &mut Trace,
) -> Option<Record> {
    if p.left == 0 {
        trace.budget_out = true;
        return None;
    }
    let mut used = 0u32;
    let r = measure(bus, p.claim, &p.window, p.per_record.min(p.left), || {
        used += 1;
        wait();
    });
    p.left -= used.min(p.left);
    if r.is_none() && p.left == 0 {
        trace.budget_out = true;
    }
    if let Some(rec) = &r {
        (p.log)(p.phase, rec);
    }
    r
}

/// Wait at the current phase until `SETTLED_RUN` records in a row flip on both lanes (`SETTLE_SIGN`); false after `SETTLE_RECORDS` or without READY.
/// `trace.settle_records` / `no_ready` say which.
fn settle<B: Bus>(
    bus: &mut B,
    polls: &mut Polls,
    mut wait: impl FnMut(),
    trace: &mut Trace,
) -> bool {
    let mut run = 0;
    trace.settle_records = 0;
    trace.no_ready = false;
    for _ in 0..SETTLE_RECORDS {
        let record = take(bus, polls, &mut wait, trace);
        trace.settle_records += 1;
        match record {
            None => {
                trace.no_ready = true;
                return false;
            }
            Some(r) if r.rarer().iter().all(|&n| n >= SETTLE_SIGN) => {
                run += 1;
                if run == SETTLED_RUN {
                    return true;
                }
            }
            Some(_) => run = 0,
        }
    }
    false
}

/// Move each lane's GND onto the code flip (centring): judge a record after CENTRE_SETTLE records; a lane whose rarer sign is
/// under CENTRED steps its offset toward the rare sign (half a code, halved on each direction change), at most
/// CENTRE_STEPS times. Ends at FALLBACK with the trim written; the scan judges on whatever centring was reached.
fn centre<B: Bus>(
    bus: &mut B,
    polls: &mut Polls,
    mut wait: impl FnMut(),
    trace: &mut Trace,
    ofs: &Offsets,
) {
    apply(bus, FALLBACK);
    polls.phase = FALLBACK;
    let mut step = [CENTRE_STEP_MILLI; 2];
    let mut last_dir = [0i32; 2];
    for _ in 0..CENTRE_STEPS {
        let mut rec = None;
        for _ in 0..CENTRE_SETTLE {
            rec = take(bus, polls, &mut wait, trace);
            if rec.is_none() {
                return;
            }
        }
        let Some(r) = rec else { return };
        let rarer = r.rarer();
        if rarer.iter().all(|&n| n >= CENTRED) {
            return;
        }
        for lane in 0..2 {
            if rarer[lane] >= CENTRED {
                continue;
            }
            // too few negative samples = the trace sits above the flip: move it down
            let dir = if (r.negative[lane] as usize) < WORDS / 2 { -1 } else { 1 };
            if last_dir[lane] != 0 && dir != last_dir[lane] {
                step[lane] = (step[lane] / 2).max(1);
            }
            last_dir[lane] = dir;
            trace.trim_milli[lane] += dir * step[lane];
        }
        trace.centre_steps += 1;
        for (c, row) in regs::OFFSET_CH.into_iter().enumerate() {
            bus.set(row, ofs.trimmed(c, trace.trim_milli[c]));
        }
    }
}

/// Judge phase `p` (moved there, one record discarded): Some(false) = a record glitched, Some(true) = clean once both lanes
/// flipped `MIN_SIGN` times each way over at most `RETRIES` records, None = no verdict (the lanes did not flip enough or
/// READY did not come: the bad zone may be invisible).
fn judge<B: Bus>(
    bus: &mut B,
    polls: &mut Polls,
    wait: impl FnMut(),
    trace: &mut Trace,
    p: u8,
) -> Option<bool> {
    judge_lanes(bus, polls, wait, trace, p).map(|bad| !(bad[0] || bad[1]))
}

/// `judge` with the lanes that glitched: Some([false; 2]) = clean, Some([a, b]) = the first glitched record had glitches on
/// lane a (CH1) and / or lane b (CH2): no further record is taken for it, so the scan costs what it did.
fn judge_lanes<B: Bus>(
    bus: &mut B,
    polls: &mut Polls,
    mut wait: impl FnMut(),
    trace: &mut Trace,
    p: u8,
) -> Option<[bool; 2]> {
    apply(bus, p);
    polls.phase = p;
    let _ = take(bus, polls, &mut wait, trace); // record from before or during the move
    // samples of each sign per lane over the judged records: [lane][negative, other]
    let mut signs = [[0u32; 2]; 2];
    for _ in 0..RETRIES {
        let r = take(bus, polls, &mut wait, trace)?;
        // glitches prove the bad zone is visible; clean counts only once both lanes flipped MIN_SIGN times each way
        if r.glitches > 0 {
            return Some(r.lane_glitches.map(|n| n > 0));
        }
        for (lane, &n) in signs.iter_mut().zip(&r.negative) {
            lane[0] += u32::from(n);
            lane[1] += WORDS as u32 - u32::from(n);
        }
        if signs.iter().flatten().all(|&n| n >= MIN_SIGN) {
            return Some([false; 2]);
        }
    }
    None
}

/// One attempt: settle at FALLBACK, then one discarded and one judged record per phase (`search`); a phase whose records
/// stay clean without `MIN_SIGN` of each sign on both lanes over `RETRIES` records, or no READY, voids the attempt (the remaining phases are not measured).
fn attempt<B: Bus>(
    bus: &mut B,
    polls: &mut Polls,
    mut wait: impl FnMut(),
    trace: &mut Trace,
) -> Scan {
    apply(bus, FALLBACK);
    polls.phase = FALLBACK;
    trace.void_phase = None;
    if !settle(bus, polls, &mut wait, trace) {
        return Scan::Unsettled;
    }
    let mut void_phase = None;
    let mut void = false;
    let found = search(|p| {
        if void {
            return [true; 2];
        }
        match judge_lanes(bus, polls, &mut wait, trace, p) {
            Some(bad) => bad,
            None => {
                void = true;
                void_phase = Some(p);
                [true; 2]
            }
        }
    });
    trace.void_phase = void_phase;
    match (void, found) {
        (true, _) => Scan::Unsettled,
        (false, Some(p)) => Scan::Centre(p),
        (false, None) => Scan::NoClean,
    }
}

/// Capture phase scan with the scan setup already running (`scan_setup`): up to `ATTEMPTS` attempts while a scan is
/// voided (Unsettled with a void phase). The phase applied at return is undefined: the caller applies the result (or FALLBACK).
#[cfg(test)]
pub fn calibrate<B: Bus>(bus: &mut B, claim: &mut Claim, polls: u32, wait: impl FnMut()) -> Scan {
    calibrate_traced(bus, claim, polls, u32::MAX, wait, &mut Trace::default())
}

/// `calibrate` with a total poll budget (`budget`: all records of all attempts; out of budget = Unsettled), also filling
/// `trace` (attempts run, the last attempt's settle records / no READY / void phase, budget out).
#[cfg(test)]
pub fn calibrate_traced<B: Bus>(
    bus: &mut B,
    claim: &mut Claim,
    polls: u32,
    budget: u32,
    wait: impl FnMut(),
    trace: &mut Trace,
) -> Scan {
    calibrate_logged(
        bus,
        claim,
        budget,
        wait,
        ScanCtx {
            window: ScanWindow::of(&scan_setup(&Default::default())),
            polls,
            trace,
            log: &mut |_, _| {},
            ofs: None,
        },
    )
}

/// What a scan or a check carries besides the bus, the claim and the budget: `window` = the read-out window of every
/// record, `polls` = the poll limit of one record
/// (READY wait), `trace` = the run's trace, `log` = gets every record with its phase (FALLBACK while settling), `ofs` =
/// centre both lanes on the code flip first (`centre`; the trim stays until the caller writes its setup).
pub struct ScanCtx<'a> {
    pub window: ScanWindow,
    pub polls: u32,
    pub trace: &'a mut Trace,
    pub log: &'a mut dyn FnMut(u8, &Record),
    pub ofs: Option<&'a Offsets>,
}

/// `calibrate` with a total poll budget `budget` that hands every record to `cx.log` and, with `cx.ofs`, centres first.
pub fn calibrate_logged<B: Bus>(
    bus: &mut B,
    claim: &mut Claim,
    budget: u32,
    mut wait: impl FnMut(),
    cx: ScanCtx,
) -> Scan {
    let ScanCtx { window, polls: per_record, trace, log, ofs } = cx;
    let mut last = Scan::Unsettled;
    *trace = Trace::default();
    let polls = &mut Polls { claim, window, per_record, left: budget, phase: FALLBACK, log };
    if let Some(ofs) = ofs {
        centre(bus, polls, &mut wait, trace, ofs);
    }
    for _ in 0..ATTEMPTS {
        trace.attempts += 1;
        last = attempt(bus, polls, &mut wait, trace);
        // retry only a voided scan: a settle timeout (or no READY) would repeat
        if last != Scan::Unsettled || trace.void_phase.is_none() {
            break;
        }
    }
    last
}

/// Phase steps judged on each side of a stored phase by `check_logged` (one clean phase next to a bad zone
/// that moved between FPGA builds is no proof; 8 steps = 1 ns of the ~31-step clean window).
pub const CHECK_MARGIN: u8 = 8;

/// Records the centring may take, at most: CENTRE_SETTLE records before each of its CENTRE_STEPS judged records
/// (the trim of the last round is written and not judged). The caller sizes `CheckBudget::centre` from it.
pub const CENTRE_RECORDS_MAX: u32 = CENTRE_STEPS * CENTRE_SETTLE;

/// Poll budgets of `check_logged`, one per stage, so the centring (cold power-on: 3-4 trim steps of CENTRE_SETTLE
/// records each, unit) cannot use up the polls the verdict needs. `centre` bounds `centre`; `verdict` bounds the
/// settle wait and the judged phases. Worst case = centre + verdict polls (watchdog bound).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckBudget {
    pub centre: u32,
    pub verdict: u32,
}

/// Check a stored phase instead of scanning (the scan setup is
/// written): centre the lanes on GND (as `calibrate_logged`, within `budget.centre`), settle at FALLBACK, then judge
/// `phase`, `phase - CHECK_MARGIN` and `phase + CHECK_MARGIN` as scan phases (`judge`; settle + judge within
/// `budget.verdict`): a glitch at any = Glitch, all clean = Clean, the first without a verdict ends the check as
/// Unproven (trace.void_phase = that phase). trace.attempts = 1. The phase applied at return is the last judged one
/// (FALLBACK when unsettled): the caller applies the phase it keeps.
pub fn check_logged<B: Bus>(
    bus: &mut B,
    claim: &mut Claim,
    budget: CheckBudget,
    mut wait: impl FnMut(),
    cx: ScanCtx,
    phase: u8,
) -> Check {
    let ScanCtx { window, polls: per_record, trace, log, ofs } = cx;
    *trace = Trace::default();
    trace.attempts = 1;
    let polls = &mut Polls { claim, window, per_record, left: budget.centre, phase: FALLBACK, log };
    if let Some(ofs) = ofs {
        centre(bus, polls, &mut wait, trace, ofs);
        // `take` flags any budget out in trace.budget_out: here it was the centring's
        trace.centre_budget_out = core::mem::take(&mut trace.budget_out);
    }
    polls.left = budget.verdict;
    apply(bus, FALLBACK);
    polls.phase = FALLBACK;
    if !settle(bus, polls, &mut wait, trace) {
        return Check::Unproven;
    }
    let p = phase % PERIOD;
    for q in [p, (p + PERIOD - CHECK_MARGIN) % PERIOD, (p + CHECK_MARGIN) % PERIOD] {
        match judge(bus, polls, &mut wait, trace, q) {
            Some(true) => {}
            Some(false) => return Check::Glitch,
            None => {
                trace.void_phase = Some(q);
                return Check::Unproven;
            }
        }
    }
    Check::Clean
}

/// The capture phase from a scan: `bad(p)` = the lanes that glitched at phase `p` ([a, b], [false; 2] = clean), called once per
/// phase, in order 0..PERIOD-1. Which clean run is taken decides how the two channels pair (header: one ADC sample = 8 ns
/// apart in the wrong window), so the run is named by the lanes' bad zones (they sit anywhere and wrap at 63 / 0):
/// 1. a phase bad on lane a alone exists: the run that starts after the bad stretch holding it (longest of those);
/// 2. else a phase bad on lane b alone exists: the run that ends before the bad stretch holding it (longest of those);
/// 3. else (no bad phase, or every bad phase bad on both lanes): the longest circular run (ties: the first run after the
///    first failing phase).
///
/// The centre of that run; None if no phase is clean; FALLBACK if all are.
pub fn search(mut bad: impl FnMut(u8) -> [bool; 2]) -> Option<u8> {
    let n = PERIOD as usize;
    let mut lanes = [[false; 2]; PERIOD as usize];
    for (p, l) in lanes.iter_mut().enumerate() {
        *l = bad(p as u8);
    }
    let ok = |p: usize| !(lanes[p][0] || lanes[p][1]);
    if !(0..n).any(ok) {
        return None;
    }
    if (0..n).all(ok) {
        return Some(FALLBACK);
    }
    let a_only = |p: usize| lanes[p][0] && !lanes[p][1];
    let b_only = |p: usize| lanes[p][1] && !lanes[p][0];
    let a_named = (0..n).any(a_only);
    let b_named = (0..n).any(b_only);
    // Walk from a failing phase so every run is contiguous. Per run: its length and whether the bad stretch before it
    // holds a phase bad on lane a alone / the bad stretch after it a phase bad on lane b alone.
    let fail = (0..n).find(|&p| !ok(p)).unwrap();
    let pick = |named: &dyn Fn(usize, usize) -> bool| {
        let (mut best_start, mut best_len) = (0, 0);
        let mut i = 1;
        while i <= n {
            let start = (fail + i) % n;
            if !ok(start) {
                i += 1;
                continue;
            }
            let mut len = 0;
            while i + len <= n && ok((fail + i + len) % n) {
                len += 1;
            }
            if len > best_len && named(start, len) {
                best_start = start;
                best_len = len;
            }
            i += len;
        }
        (best_len > 0).then(|| ((best_start + (best_len - 1) / 2) % n) as u8)
    };
    let stretch_has = |from: usize, step: usize, hit: &dyn Fn(usize) -> bool| {
        let mut p = from;
        for _ in 0..n {
            if ok(p) {
                break;
            }
            if hit(p) {
                return true;
            }
            p = (p + step) % n;
        }
        false
    };
    let rule = if a_named {
        pick(&|start, _| stretch_has((start + n - 1) % n, n - 1, &a_only))
    } else if b_named {
        pick(&|start, len| stretch_has((start + len) % n, 1, &b_only))
    } else {
        None
    };
    rule.or_else(|| pick(&|_, _| true))
}
