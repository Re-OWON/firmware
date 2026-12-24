//! Crate-level host tests of fpgamap: register map tables (Reg32, slices, unique addresses), capture phase scan and
//! search, SCPI screen points, image checks and the register-write stimulus lists for the FPGA simulation
//! (`v3stim_lists`).
use super::*;
use crate::acq::Sweep;
use crate::fe::FrontEnd;
use crate::readout::{Holder::Scan, test_claim};
use regs::addr::*;
use regs::{SAMPLE_RELOAD, W_SLICES, WIDE_ROWS};

use fpga_model::{
    Answers, Behaviour, Fmt, Otherwise, Record, RegFile, Status, Take, Words, Written,
};

/// The plain recording register file: writes logged, every read 0.
type Rec = RegFile;

/// Pops of the record FIFO in the model's log (a word holds one sample of each channel).
fn pops<B: Behaviour>(b: &RegFile<B>) -> usize {
    b.reads_of(RECORD_FIFO)
}

fn slice_mask(reg: u8) -> u16 {
    W_SLICES
        .iter()
        .filter(|s| s.0 == reg)
        .map(|&(_, lo, w)| (((1u32 << w) - 1) << lo) as u16)
        .fold(0, |a, m| a | m)
}

#[test]
fn reg32_low_word_first() {
    let mut b = Rec::default();
    SAMPLE_RELOAD.write(&mut b, 0x1234_5678u32);
    assert_eq!(b.writes(), vec![(SAMPLE_RELOAD.lo(), 0x5678), (SAMPLE_RELOAD.hi(), 0x1234)]);
    assert_eq!(SAMPLE_RELOAD.hi(), 0x21);
}

#[test]
fn front_end_fields_match_slices() {
    // each field set alone fills exactly one generated slice of FE_CH1; all set = the union of the slices
    let zero = FrontEnd { coupling: 0, atten: false, bw_limit: false, gain: 0 };
    let parts = [
        FrontEnd { coupling: 3, ..zero }.word(),
        FrontEnd { atten: true, ..zero }.word(),
        FrontEnd { bw_limit: true, ..zero }.word(),
        FrontEnd { gain: 7, ..zero }.word(),
    ];
    let slices: Vec<u16> = W_SLICES
        .iter()
        .filter(|s| s.0 == crate::regs::addr::FE_CH1)
        .map(|&(_, lo, w)| (((1u32 << w) - 1) << lo) as u16)
        .collect();
    assert_eq!(parts.to_vec(), slices);
    assert_eq!(
        FrontEnd { coupling: 3, atten: true, bw_limit: true, gain: 7 }.word(),
        slice_mask(crate::regs::addr::FE_CH2)
    );
}

#[test]
fn slices_disjoint_and_in_word() {
    for &(reg, lo, w) in W_SLICES {
        assert!(w >= 1 && u32::from(lo) + u32::from(w) <= 16, "0x{reg:02X}");
        let m = (((1u32 << w) - 1) << lo) as u16;
        let others = W_SLICES
            .iter()
            .filter(|s| s.0 == reg && s.1 != lo)
            .map(|&(_, l, ww)| (((1u32 << ww) - 1) << l) as u16);
        for o in others {
            assert_eq!(m & o, 0, "0x{reg:02X} slices overlap");
        }
    }
}

/// The rows the acquisition start writes / polls (recorder, trigger, fectl windows) are distinct addresses, and every
/// word of a wide value is a settings row with a write slice.
#[test]
fn start_rows_unique_and_wide_values_are_settings() {
    let rows = [
        CMD_ARM,
        RUN,
        ROLL,
        STOP_REQ,
        CMD_RUN_HOLD,
        PRE,
        POST,
        RING_LOG2,
        SEQUENCE,
        STATUS,
        SAMPLE_RELOAD.lo(),
        SAMPLE_RELOAD.hi(),
        INTERLEAVE,
        PEAK,
        CH_ENABLE,
        FE_CH1,
        FE_CH2,
        OFFSET_CH1,
        OFFSET_CH2,
        CMD_FORCE,
        TRIG_SOURCE,
        TRIG_SLOPE,
        TRIG_SWEEP,
        TRIG_LEVEL_MODE,
        TRIG_HI_CH1,
        TRIG_LO_CH1,
        TRIG_HI_CH2,
        TRIG_LO_CH2,
        TRIG_MEAN_CH1,
        TRIG_MEAN_CH2,
    ];
    for (i, a) in rows.iter().enumerate() {
        assert!(!rows[..i].contains(a), "0x{a:02X} twice");
    }
    for g in WIDE_ROWS {
        for a in g.iter() {
            assert!(W_SLICES.iter().any(|s| s.0 == *a), "word 0x{a:02X} has no write slice");
        }
    }
    assert_eq!(Sweep::Single as u16, 2);
}

/// Unit test rows (generated from regmap_v3.TEST_ROWS): unique, by address, the revision row at 0x90, page 1
/// (0x91-0x9F) in the debug and the unit image, every other one in the unit image only,
/// none on a row the start writes.
#[test]
#[expect(
    clippy::assertions_on_constants,
    reason = "the assertion pins a compile-time layout / table fact next to the code that relies on it; a const assertion would hide it from the test report"
)]
fn unit_test_rows_generated() {
    use regs::test_rows::*;
    assert_eq!(UT_REV, 0x90);
    assert!(ROWS.windows(2).all(|w| w[0].0 < w[1].0), "unique, by address");
    let (debug, unit) = (1 << regs::image_kind::DEBUG, 1 << regs::image_kind::UNIT);
    assert!(
        ROWS.iter()
            .all(|&(a, m)| m == if (0x91..=0x9F).contains(&a) { debug | unit } else { unit })
    );
    assert!(ROWS.contains(&(UT_REV, unit)));
    assert!(UNIT_REV > 0, "0 = a full image without the bank");
    for a in
        [CMD_ARM, RUN, STATUS, FE_CH1, CMD_TAKE, RECORD_FIFO, IMAGE_ID, MAP_REV, CMD_STATS_SNAP]
    {
        assert!(!ROWS.iter().any(|r| r.0 == a), "0x{a:02X}");
    }
}

// ---- capture phase (phase.rs) ----

#[test]
fn phase_encode_shorter_walk() {
    use phase::encode;
    assert_eq!(
        [encode(0), encode(16), encode(32), encode(33), encode(48), encode(63), encode(64)],
        [0, 16, 32, 0x11F, 0x110, 0x101, 0]
    );
}

/// A scan where the phases of `a` glitch on lane a (CH1) alone and those of `b` on lane b (CH2) alone (a phase in both: both).
fn zones(a: impl Fn(u8) -> bool, b: impl Fn(u8) -> bool) -> impl FnMut(u8) -> [bool; 2] {
    move |p| [a(p), b(p)]
}

/// Phases 60..63, 0 (lane a) shifted by `k`.
fn a_zone(k: u8) -> impl Fn(u8) -> bool {
    move |p| matches!((p + phase::PERIOD - k) % phase::PERIOD, 60..=63 | 0)
}

#[test]
fn phase_search_unit_eye() {
    // device eye scan: CH1 fails -4..0 (= 60..64), CH2 fails at 32 -> runs 1..31 (after lane a's zone) and 33..59
    // -> centre of 1..31.
    let mut order = Vec::new();
    let mut bad = zones(a_zone(0), |p| p == 32);
    let got = phase::search(|p| {
        order.push(p);
        bad(p)
    });
    assert_eq!(got, Some(16));
    assert_eq!(order, (0..phase::PERIOD).collect::<Vec<_>>());
}

#[test]
fn phase_search_takes_the_run_after_lane_a_when_it_is_the_shorter() {
    // lane b's zone at 28: runs 1..27 (27 steps, starts after lane a's zone) and 29..59 (31 steps): the shorter is the
    // pairing window (unit: lane a 60..0, lane b near 32; the longest-run rule took the other window: stored 46)
    assert_eq!(phase::search(zones(a_zone(0), |p| p == 28)), Some(14));
    // ... and the same with the zone of lane b widened to 3 phases
    assert_eq!(phase::search(zones(a_zone(0), |p| (27..=29).contains(&p))), Some(13));
}

#[test]
fn phase_search_zones_at_every_offset() {
    // both zones shifted by every offset 0..63 (they wrap at 63 / 0): 27 against 31 steps and 31 against 27 steps
    for k in 0..phase::PERIOD {
        let sh = |z: u8| (z + k) % phase::PERIOD;
        for (b_at, want) in [(28u8, 14u8), (32, 16), (36, 18)] {
            let got = phase::search(zones(a_zone(k), |p| p == sh(b_at)));
            assert_eq!(got, Some(sh(want)), "offset {k}, lane b at {b_at}");
        }
    }
}

#[test]
fn phase_search_names_a_lane_from_one_zone() {
    for k in 0..phase::PERIOD {
        let sh = |z: u8| (z + k) % phase::PERIOD;
        // only lane a's zone visible: the run after it (1..59 = 59 steps), centre 30
        assert_eq!(phase::search(zones(a_zone(k), |_| false)), Some(sh(30)), "a only, offset {k}");
        // only lane b's zone visible (at 20, 1 phase wide): the run that ends at it (21..19 wrapped, 63 steps), the
        // run is the only one; centre = start 21 + 31
        assert_eq!(
            phase::search(zones(|_| false, |p| p == sh(20))),
            Some(sh(52)),
            "b only, offset {k}"
        );
    }
    // lane b only with two zones: the longer run that ends at a zone of lane b (zones 10 and 40: runs 11..39, 41..9)
    assert_eq!(phase::search(zones(|_| false, |p| p == 10 || p == 40)), Some(57));
}

/// A phase bad on both lanes next to a zone of one lane: the run named by the lane's zone is taken at every offset,
/// not the longer run 29..59 (31 steps; the other pairing window of CH1 and CH2, 8 ns apart).
#[test]
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
fn phase_search_both_lane_phases_beside_a_one_lane_zone() {
    // (lane a bad, lane b bad) per phase of the unshifted scene; every other phase is clean
    let scenes: [(&str, fn(u8) -> [bool; 2]); 4] = [
        ("a alone 60..0, both at 28", |p| match p {
            60..=63 | 0 => [true, false],
            28 => [true, true],
            _ => [false; 2],
        }),
        ("both 60..0, b alone at 28", |p| match p {
            60..=63 | 0 => [true, true],
            28 => [false, true],
            _ => [false; 2],
        }),
        ("a alone 60..63, both at 0, b alone at 28", |p| match p {
            60..=63 => [true, false],
            0 => [true, true],
            28 => [false, true],
            _ => [false; 2],
        }),
        ("both 60..0, both at 28, b alone at 29", |p| match p {
            60..=63 | 0 | 28 => [true, true],
            29 => [false, true],
            _ => [false; 2],
        }),
    ];
    for (name, scene) in scenes {
        for k in 0..phase::PERIOD {
            // the scene rotated forward by k: phase p shows the unshifted phase p - k
            let got = phase::search(|p| scene((p + phase::PERIOD - k) % phase::PERIOD));
            assert_eq!(got, Some((14 + k) % phase::PERIOD), "{name}, offset {k}");
        }
    }
}

#[test]
fn phase_search_without_a_named_lane_takes_the_longest_run() {
    // every bad phase bad on both lanes, or none bad: today's rule
    assert_eq!(phase::search(|p| [p == 32; 2]), Some(0)); // run 33..31 wraps through 0
    assert_eq!(phase::search(|p| [(10..=20).contains(&p); 2]), Some(47)); // run 21..9 (53 long)
    assert_eq!(phase::search(|p| [p >= 60 || p == 0 || p == 32; 2]), Some(16));
    assert_eq!(phase::search(|p| [!(p == 5); 2]), Some(5));
    assert_eq!(phase::search(|p| [!(p == 63 || p == 0 || p == 1); 2]), Some(0));
    // lane a's zone shares its phases with lane b's: no phase of lane a alone, none of lane b alone
    assert_eq!(phase::search(|p| [matches!(p, 60..=63 | 0 | 32); 2]), Some(16));
}

#[test]
fn phase_search_all_or_none_clean() {
    assert_eq!(phase::search(|_| [true; 2]), None);
    assert_eq!(phase::search(|_| [false; 2]), Some(phase::FALLBACK));
}

#[test]
fn phase_glitch_limit() {
    // signed bytes: 12 and -12 inside, 13 / -13 / -128 outside; unit codes ff88 (lo -120), 0076, 2c00 (hi 44)
    assert_eq!(phase::glitches([0x0000, 0xfffe, 0x0c0c, 0xf4f4]), 0);
    assert_eq!(phase::glitches([0x0d00, 0x00f3, 0x8000]), 3);
    assert_eq!(phase::glitches([0xff88, 0x0076, 0x2c00, 0xffff]), 3);
}

/// STATUS reads TAKE_READY from poll `ready_after + 1` on (polls counted from the start); every FIFO word holds the sample
/// `a` of CH1 (low byte) and `b` of CH2 (high byte).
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

/// The scan window of the records (`phase::measure`): the display window of the scan setup, placed by its setup.
fn scan_window() -> (phase::ScanWindow, [(u8, u16); 3]) {
    let scan = phase::scan_setup(&Default::default());
    let mut rows = Rec::default();
    window::write(
        &mut rows,
        &start::display_window(&scan, &acquire::RecordView::RUNNING),
        scan.place(),
    );
    (phase::ScanWindow::of(&scan), rows.writes().try_into().expect("a window is three rows"))
}

#[test]
fn phase_measure_record() {
    let (win, rows) = scan_window();
    // The record contract: the FIFO word is {CH2, CH1}; one word per point
    let mut f = fifo(2, -120, 0);
    let mut waits = 0;
    // lane a all negative (-120: also a glitch), lane b zero: one glitch and one negative sample per word and lane a
    assert_eq!(
        phase::measure(&mut f, &mut test_claim(Scan), &win, 10, || waits += 1),
        Some(phase::Record {
            lane_glitches: [phase::WORDS as u32, 0],
            negative: [phase::WORDS as u16, 0]
        })
    );
    assert_eq!(waits, 2);
    // the take's own window rows first (the FPGA copies them at CMD_TAKE), then the take, the pops, the release
    let ops = f.ops();
    assert_eq!(ops[..3], rows.map(|r| ('w', r.0)));
    assert_eq!(f.writes()[..3], rows);
    assert_eq!(ops[3], ('w', CMD_TAKE));
    assert_eq!(ops.last(), Some(&('w', CMD_RELEASE)));
    assert_eq!(pops(&f), phase::WORDS);
    // never ready: no pops, still released
    let mut f = fifo(99, 0, 0);
    assert_eq!(phase::measure(&mut f, &mut test_claim(Scan), &win, 5, || {}), None);
    assert_eq!(pops(&f), 0);
    assert_eq!(f.ops().last(), Some(&('w', CMD_RELEASE)));
}

/// FIFO words count up from `next` (one per pop): CH1 the code k, CH2 the code k + 7 (a byte each, wrapping).
fn ramp(next: i8) -> RegFile<(Status, Words<impl FnMut(usize) -> u16>, Otherwise)> {
    let word = move |k: usize| {
        let a = next.wrapping_add(k as i8);
        u16::from(a as u8) | u16::from(a.wrapping_add(7) as u8) << 8
    };
    RegFile::with((Status::ready(regs::status::TAKE_READY), Words::new(word), Otherwise(0xDEAD)))
}

/// SCPI screen record: take, READY, n pops (one point each in a DUAL window), exactly `points` codes, point k = sample
/// k*n/points of the asked channel, released.
#[test]
fn screen_points_resample_the_record() {
    for (n, points) in [(1000, 600), (600, 600), (300, 600), (8, 600), (1, 3)] {
        let mut b = ramp(-100);
        let mut got = Vec::new();
        window::take(&mut b, &mut crate::readout::test_claim(crate::readout::Holder::Console));
        assert!(window::ready(&mut b));
        let win = window::Window { mode: window::Mode::Pass, win_start: 0, win_len: n as u16 };
        window::screen_points_cut(&mut b, 1, false, &win, (0, n as u32), points, 0, 0, |c| {
            got.push(c);
        });
        assert_eq!(pops(&b), n, "{n}");
        assert_eq!(got.len(), points, "{n}");
        for (k, c) in got.iter().enumerate() {
            // CH2 = the high byte = the code of CH1 + 7
            assert_eq!(
                i64::from(*c),
                ((-100 + 7 + (k * n / points) as i64 + 128).rem_euclid(256)) - 128,
                "{n} {k}"
            );
        }
        assert_eq!(b.ops().first(), Some(&('w', CMD_TAKE)));
        assert_eq!(b.ops().last(), Some(&('w', CMD_RELEASE)));
    }
    // CH1 = the low byte
    let mut b = ramp(0);
    let mut got = Vec::new();
    window::screen_points_cut(
        &mut b,
        0,
        false,
        &window::Window { mode: window::Mode::Pass, win_start: 0, win_len: 4 },
        (0, 4),
        600,
        0,
        0,
        |c| got.push(c),
    );
    assert_eq!(pops(&b), 4);
    assert_eq!(got[..150], [0i8; 150]);
    assert_eq!((got[150], got[599]), (1, 3));
    // READY comes on the 10th poll; release without pops
    let mut f = fifo(9, 1, 1);
    window::take(&mut f, &mut crate::readout::test_claim(crate::readout::Holder::Console));
    assert_eq!((0..10).filter(|_| !window::ready(&mut f)).count(), 9);
    window::release(&mut f);
    assert_eq!(f.ops().last(), Some(&('w', CMD_RELEASE)));
}

#[test]
fn phase_measure_mixed_needs_both_signs_on_both_lanes() {
    // device samples at GND: 0 / -2 alternate = 256 negative, 256 other of the 512 per lane
    let win = scan_window().0;
    let mut f = eye(0, 0);
    phase::apply(&mut f, phase::FALLBACK);
    assert_eq!(
        phase::measure(&mut f, &mut test_claim(Scan), &win, 10, || {}),
        Some(phase::Record { lane_glitches: [0; 2], negative: [256, 256] })
    );
    // lane b all 0000 (not flipping): not mixed, even without glitches
    let mut f = eye(0, u32::MAX);
    phase::apply(&mut f, phase::FALLBACK);
    assert_eq!(
        phase::measure(&mut f, &mut test_claim(Scan), &win, 10, || {}),
        Some(phase::Record { lane_glitches: [0; 2], negative: [256, 0] })
    );
}

/// Device eye model: CH1 (lane a) glitches at 60..63 and 0..1, CH2 (lane b) at 30..34 (its glitch words
/// 2c00 replace the negative ones: unmixed but dirty); lane b sits at 0000
/// (no flip, so no glitch either) in the records `unsettled` covers; READY never comes when `ready` is false.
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
    /// Low-duty lane b (device CH2): flipping words of lane b in record r (the rest 0000); None = every other word.
    b_flips: Option<fn(u32) -> u32>,
    /// Lane b's flipping words from the OFFSET_CH2 value written (centring model); overrides `b_flips` once written.
    b_by_dac: Option<fn(u16) -> u32>,
    ofs_b: Option<u16>,
    /// Lane b reads all negative (below the flip) instead of all zero while `unsettled` covers the record.
    unsettled_negative: bool,
    /// From this record on lane a glitches at every phase (a large input: no clean phase; the settle at FALLBACK
    /// comes first).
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
        match reg {
            crate::regs::addr::CAP_PHASE => self.target = value,
            regs::addr::OFFSET_CH2 => self.ofs_b = Some(value),
            crate::regs::addr::CMD_CAP_PHASE => {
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
    claim: &mut crate::readout::Claim,
    polls: u32,
    wait: impl FnMut(),
) -> phase::Scan {
    calibrate_traced(bus, claim, polls, u32::MAX, wait, &mut phase::Trace::default())
}

/// `calibrate_short` with a total poll budget, filling `trace`.
fn calibrate_traced<B: Bus>(
    bus: &mut B,
    claim: &mut crate::readout::Claim,
    polls: u32,
    budget: u32,
    wait: impl FnMut(),
    trace: &mut phase::Trace,
) -> phase::Scan {
    let cx = phase::ScanCtx {
        window: phase::ScanWindow::of(&phase::scan_setup(&Default::default())),
        polls,
        trace,
        log: &mut |_, _| {},
        ofs: None,
    };
    phase::calibrate(bus, claim, budget, wait, cx)
}

#[test]
fn phase_calibrate_settled() {
    // clean runs 2..29 (28) and 35..59 (25): centre 15
    let mut e = eye(0, 0);
    assert_eq!(calibrate_short(&mut e, &mut test_claim(Scan), 10, || {}), phase::Scan::Centre(15));
    // settle (3 records) + 2 per phase
    assert_eq!(e.records, phase::SETTLED_RUN + 2 * u32::from(phase::PERIOD));
}

#[test]
fn phase_calibrate_takes_the_window_after_lane_a_when_it_is_the_shorter() {
    // lane b's zone at 24..=26: runs 2..23 (22 steps, after lane a's zone 60..1) and 27..59 (33 steps). The longest-run
    // rule took 43 (the window that draws CH2 one ADC sample ahead of CH1 on the unit); the scan takes 12, with
    // the records of the default scan: the lanes' side costs no record
    let mut e = eye(0, 0);
    e.zone_b = 24..=26;
    assert_eq!(calibrate_short(&mut e, &mut test_claim(Scan), 10, || {}), phase::Scan::Centre(12));
    assert_eq!(e.records, phase::SETTLED_RUN + 2 * u32::from(phase::PERIOD));
    // lane b's zone not visible at all: the run after lane a's zone (2..59), centre 30
    let mut e = eye(0, 0);
    e.zone_b = 100..=100;
    assert_eq!(calibrate_short(&mut e, &mut test_claim(Scan), 10, || {}), phase::Scan::Centre(30));
    assert_eq!(e.records, phase::SETTLED_RUN + 2 * u32::from(phase::PERIOD));
}

#[test]
fn phase_calibrate_waits_for_the_lanes_to_flip() {
    // seen on the device after SLOT: CH2 not flipping for a while. Without the settle wait its zone 30..34 stays invisible and
    // the run 2..59 gives 30, next to it.
    let mut e = eye(0, 50);
    assert_eq!(calibrate_short(&mut e, &mut test_claim(Scan), 10, || {}), phase::Scan::Centre(15));
    assert_eq!(e.records, 50 + phase::SETTLED_RUN + 2 * u32::from(phase::PERIOD));
    // a short dropout during the scan is retried
    let mut e = eye(40, 42);
    assert_eq!(calibrate_short(&mut e, &mut test_claim(Scan), 10, || {}), phase::Scan::Centre(15));
}

#[test]
fn phase_check_judges_a_stored_phase() {
    // a stored phase whose +-CHECK_MARGIN neighbours are inside the clean run = Clean; the
    // phase or a neighbour in CH1's zone (60..63, 0..1) or CH2's (30..34) = Glitch; settle + 3 x
    // (discard + 1 judged record) when clean (the unit eye flips both ways per record)
    let mut t = phase::Trace::default();
    let check = |e: &mut Eye, p: u8, t: &mut phase::Trace| {
        phase::check_logged(
            e,
            &mut test_claim(Scan),
            phase::CheckBudget { centre: u32::MAX, verdict: u32::MAX },
            || {},
            phase::ScanCtx {
                window: scan_window().0,
                polls: 10,
                trace: t,
                log: &mut |_, _| {},
                ofs: None,
            },
            p,
        )
    };
    let mut e = eye(0, 0);
    assert_eq!(check(&mut e, 12, &mut t), phase::Check::Clean);
    assert_eq!((e.records, t.attempts, t.void_phase), (phase::SETTLED_RUN + 6, 1, None));
    // 0, 62, 32, 33: the phase glitches; 6 (-8 = 62), 24 (+8 = 32), 40 (-8 = 32): only a margin neighbour does
    for p in [0, 62, 32, 64 + 33, 6, 24, 40] {
        let mut e = eye(0, 0);
        assert_eq!(check(&mut e, p, &mut t), phase::Check::Glitch, "phase {p}");
    }
    // never settles (fresh configuration, input off GND): no verdict, bounded by SETTLE_RECORDS
    let mut e = eye(0, u32::MAX);
    assert_eq!(check(&mut e, 12, &mut t), phase::Check::Unproven);
    assert_eq!(
        (e.records, t.settle_records, t.void_phase),
        (phase::SETTLE_RECORDS, phase::SETTLE_RECORDS, None)
    );
    // settles, then lane b stops flipping at the phase: no verdict after RETRIES judged records, the phase named
    let stop = phase::SETTLED_RUN + 1;
    let mut e = eye(stop, u32::MAX);
    assert_eq!(check(&mut e, 12, &mut t), phase::Check::Unproven);
    assert_eq!((e.records, t.void_phase), (stop + phase::RETRIES, Some(12)));
    // READY never comes: no verdict
    let mut e = eye(0, 0);
    e.ready = false;
    assert_eq!(check(&mut e, 12, &mut t), phase::Check::Unproven);
    assert!(t.no_ready);
}

/// A lane stuck on one sign proves nothing, whichever sign: lane b all negative (below the flip) after the settle
/// gives no verdict at the judged phase, as all-positive does.
#[test]
fn phase_check_lane_stuck_negative_is_unproven() {
    let mut t = phase::Trace::default();
    let stop = phase::SETTLED_RUN + 1;
    let mut e = eye(stop, u32::MAX);
    e.unsettled_negative = true;
    let verdict = phase::check_logged(
        &mut e,
        &mut test_claim(Scan),
        phase::CheckBudget { centre: u32::MAX, verdict: u32::MAX },
        || {},
        phase::ScanCtx {
            window: scan_window().0,
            polls: 10,
            trace: &mut t,
            log: &mut |_, _| {},
            ofs: None,
        },
        12,
    );
    assert_eq!(verdict, phase::Check::Unproven);
    assert_eq!((e.records, t.void_phase), (stop + phase::RETRIES, Some(12)));
}

/// The phase that gave no verdict is reported inside 0..PERIOD: the stored phase 60 judges 60, 52 and 4 (= 60 + 8
/// wrapped, no bad zone of lane a); lane b stops flipping before the third.
#[test]
fn phase_check_void_phase_wraps_past_the_period() {
    let mut t = phase::Trace::default();
    let mut e = eye(phase::SETTLED_RUN + 5, u32::MAX); // phase q_k: discarded record SR + 2k, judged SR + 2k + 1
    e.zone_a = false;
    let verdict = phase::check_logged(
        &mut e,
        &mut test_claim(Scan),
        phase::CheckBudget { centre: u32::MAX, verdict: u32::MAX },
        || {},
        phase::ScanCtx {
            window: scan_window().0,
            polls: 10,
            trace: &mut t,
            log: &mut |_, _| {},
            ofs: None,
        },
        60,
    );
    assert_eq!(verdict, phase::Check::Unproven);
    assert_eq!(t.void_phase, Some(4));
}

#[test]
fn phase_calibrate_unsettled_is_bounded() {
    // never flips: one attempt ends after SETTLE_RECORDS; a settle timeout is not retried (it would repeat)
    let mut e = eye(0, u32::MAX);
    assert_eq!(calibrate_short(&mut e, &mut test_claim(Scan), 10, || {}), phase::Scan::Unsettled);
    assert_eq!(e.records, phase::SETTLE_RECORDS);
    // stops flipping mid-scan: the attempt is void after RETRIES, the rest of its phases are not measured; the retry
    // then times out in its settle wait
    let stop = phase::SETTLED_RUN + 2 * 8 + 1; // records 0..SETTLED_RUN-1 settle, phase p = SR + 2p (discarded), SR + 2p + 1 judged
    let mut e = eye(stop, u32::MAX);
    assert_eq!(calibrate_short(&mut e, &mut test_claim(Scan), 10, || {}), phase::Scan::Unsettled);
    assert_eq!(e.records, stop + phase::RETRIES + phase::SETTLE_RECORDS);
}

#[test]
fn phase_calibrate_trace_names_the_failing_stage() {
    // PHASE? reports how the scan went
    let mut t = phase::Trace::default();
    let mut e = eye(0, 50);
    assert_eq!(
        calibrate_traced(&mut e, &mut test_claim(Scan), 10, u32::MAX, || {}, &mut t),
        phase::Scan::Centre(15)
    );
    assert_eq!(
        t,
        phase::Trace {
            attempts: 1,
            settle_records: 50 + phase::SETTLED_RUN,
            no_ready: false,
            void_phase: None,
            budget_out: false,
            centre_budget_out: false,
            trim_milli: [0, 0],
            centre_steps: 0
        }
    );
    // never flips: both attempts time out in the settle wait
    let mut e = eye(0, u32::MAX);
    assert_eq!(
        calibrate_traced(&mut e, &mut test_claim(Scan), 10, u32::MAX, || {}, &mut t),
        phase::Scan::Unsettled
    );
    assert_eq!(
        t,
        phase::Trace {
            attempts: 1,
            settle_records: phase::SETTLE_RECORDS,
            no_ready: false,
            void_phase: None,
            budget_out: false,
            centre_budget_out: false,
            trim_milli: [0, 0],
            centre_steps: 0
        }
    );
    // stops flipping at phase 8's judged record: attempt 1 void at phase 8, attempt 2 times out in the settle wait
    let mut e = eye(phase::SETTLED_RUN + 2 * 8 + 1, u32::MAX);
    assert_eq!(
        calibrate_traced(&mut e, &mut test_claim(Scan), 10, u32::MAX, || {}, &mut t),
        phase::Scan::Unsettled
    );
    assert_eq!(
        t,
        phase::Trace {
            attempts: 2,
            settle_records: phase::SETTLE_RECORDS,
            no_ready: false,
            void_phase: None,
            budget_out: false,
            centre_budget_out: false,
            trim_milli: [0, 0],
            centre_steps: 0
        }
    );
    // a void scan whose retry settles and finds the centre: the trace shows attempt 2, no void
    let mut e =
        eye(phase::SETTLED_RUN + 2 * 8 + 1, phase::SETTLED_RUN + 2 * 8 + 1 + phase::RETRIES + 5);
    assert_eq!(
        calibrate_traced(&mut e, &mut test_claim(Scan), 10, u32::MAX, || {}, &mut t),
        phase::Scan::Centre(15)
    );
    assert_eq!(t.attempts, 2);
    assert_eq!(t.void_phase, None);
    // no READY: one record, no retry (only a voided scan is retried); the trace says noready
    let mut e = eye(0, 0);
    e.ready = false;
    let mut waits = 0;
    assert_eq!(
        calibrate_traced(&mut e, &mut test_claim(Scan), 10, u32::MAX, || waits += 1, &mut t),
        phase::Scan::Unsettled
    );
    assert_eq!((e.records, waits), (1, 10));
    assert_eq!(
        t,
        phase::Trace {
            attempts: 1,
            settle_records: 1,
            no_ready: true,
            void_phase: None,
            budget_out: false,
            centre_budget_out: false,
            trim_milli: [0, 0],
            centre_steps: 0
        }
    );
    // slow records (READY after 7 polls each, like forced records without trigger edges): the total budget ends the
    // calibrate (watchdog bound), not the record count
    let mut e = eye(0, u32::MAX);
    e.ready_after = 7;
    let mut waits = 0u32;
    assert_eq!(
        calibrate_traced(&mut e, &mut test_claim(Scan), 10, 100, || waits += 1, &mut t),
        phase::Scan::Unsettled
    );
    assert_eq!(waits, 100);
    assert!(t.budget_out && t.no_ready && t.attempts == 1);
}

#[test]
fn phase_calibrate_low_duty_lane_is_judged_over_records() {
    // device: CH2 at GND shows 7..80 negative samples of 512 per record (14..160 of 1024 by the old double count).
    // Records alternating 20 / 40 negative (a flipping word = one negative sample) dip under MIN_SIGN (32) one by one
    // but flip on: the summed records find the unit-eye centre.
    let mut e = eye(0, 0);
    e.b_flips = Some(|r| if r % 2 == 0 { 20 } else { 40 });
    let mut t = phase::Trace::default();
    let mut log: Vec<(u8, [u16; 2])> = Vec::new();
    let scan = phase::calibrate(
        &mut e,
        &mut test_claim(Scan),
        u32::MAX,
        || {},
        phase::ScanCtx {
            window: scan_window().0,
            polls: 10,
            trace: &mut t,
            log: &mut |p, r| log.push((p, r.negative)),
            ofs: None,
        },
    );
    assert_eq!(scan, phase::Scan::Centre(15));
    assert_eq!((t.attempts, t.settle_records, t.void_phase), (1, phase::SETTLED_RUN, None));
    assert!(log.iter().any(|&(_, n)| n[1] == 20) && log.iter().any(|&(_, n)| n[1] == 40));
    // a lane with 1 negative sample per record (SETTLE_SIGN is 2) does not flip enough to settle: no scan on it
    let mut e = eye(0, 0);
    e.b_flips = Some(|_| 1);
    assert_eq!(
        calibrate_traced(&mut e, &mut test_claim(Scan), 10, u32::MAX, || {}, &mut t),
        phase::Scan::Unsettled
    );
    assert_eq!(t.settle_records, phase::SETTLE_RECORDS);
}

#[test]
fn phase_centre_moves_a_lane_onto_the_flip() {
    // lane b at 2 negative samples per record (2 flipping words) at the scan setup's DAC 1000; every DAC code
    // lower adds 20 flipping words (span 3000: 20 DAC codes per code of trace). Centring trims it down until >= 20 %
    // of the 512 samples are negative (CENTRED 103); lane a (256) is left alone; the scan then finds the unit-eye centre in one attempt.
    let ofs = phase::Offsets { dac: [2000, 1000], span: [3000, 3000] };
    assert_eq!((ofs.trimmed(1, -1000), ofs.trimmed(1, 500), ofs.trimmed(0, 0)), (980, 1010, 2000));
    let mut e = eye(0, 0);
    e.b_flips = Some(|_| 2);
    e.b_by_dac = Some(|d| (2 + 20 * u32::from(1000 - d.min(1000))).min(256));
    let mut t = phase::Trace::default();
    let scan = phase::calibrate(
        &mut e,
        &mut test_claim(Scan),
        u32::MAX,
        || {},
        phase::ScanCtx {
            window: scan_window().0,
            polls: 10,
            trace: &mut t,
            log: &mut |_, _| {},
            ofs: Some(&ofs),
        },
    );
    assert_eq!(scan, phase::Scan::Centre(15));
    assert_eq!((t.attempts, t.void_phase, t.trim_milli[0]), (1, None, 0));
    assert!(t.trim_milli[1] <= -500 && t.centre_steps >= 1, "{t:?}");
    let d = ofs.trimmed(1, t.trim_milli[1]);
    assert!((2 + 20 * u32::from(1000 - d)) >= phase::CENTRED, "dac {d}");
    // without centring the same lane never settles (1 negative sample per record < SETTLE_SIGN)
    let mut e = eye(0, 0);
    e.b_flips = Some(|_| 1);
    assert_eq!(
        phase::calibrate(
            &mut e,
            &mut test_claim(Scan),
            u32::MAX,
            || {},
            phase::ScanCtx {
                window: scan_window().0,
                polls: 10,
                trace: &mut t,
                log: &mut |_, _| {},
                ofs: None
            }
        ),
        phase::Scan::Unsettled
    );
    // a lane whose trace sits below the flip (all negative) is moved up
    let mut e = eye(0, 0);
    e.b_by_dac = Some(|d| if d >= 1010 { 256 } else { 512 });
    e.ofs_b = Some(1000);
    let scan = phase::calibrate(
        &mut e,
        &mut test_claim(Scan),
        u32::MAX,
        || {},
        phase::ScanCtx {
            window: scan_window().0,
            polls: 10,
            trace: &mut t,
            log: &mut |_, _| {},
            ofs: Some(&ofs),
        },
    );
    assert!(t.trim_milli[1] >= 500, "{t:?} {scan:?}");
}

/// Overshoot of the centring: DAC 1000 reads all positive, 990 all negative, 995 half and half. The first step (-500
/// milli-codes = DAC 990) overshoots, the second goes back by the halved step (+250): trim -250, in 2 steps.
#[test]
fn phase_centre_halves_the_step_after_an_overshoot() {
    let ofs = phase::Offsets { dac: [2000, 1000], span: [3000, 3000] };
    assert_eq!((ofs.trimmed(1, -500), ofs.trimmed(1, -250)), (990, 995));
    let mut e = eye(0, 0);
    e.ofs_b = Some(1000);
    e.b_by_dac = Some(|d| match d {
        1000.. => 0,
        995..=999 => 256,
        _ => 512,
    });
    let mut t = phase::Trace::default();
    let scan = phase::calibrate(
        &mut e,
        &mut test_claim(Scan),
        u32::MAX,
        || {},
        phase::ScanCtx {
            window: scan_window().0,
            polls: 10,
            trace: &mut t,
            log: &mut |_, _| {},
            ofs: Some(&ofs),
        },
    );
    assert_eq!(scan, phase::Scan::Centre(15));
    assert_eq!((t.trim_milli, t.centre_steps), ([0, -250], 2), "{t:?}");
}

#[test]
fn phase_calibrate_logs_every_record_with_its_phase() {
    // per-lane scan log: every record reaches the log, settle records at FALLBACK, then each phase's
    // discarded + judged record at that phase; lane b's negative count shows its side of GND (0 while not flipping)
    let mut t = phase::Trace::default();
    let mut e = eye(0, 50);
    let mut log: Vec<(u8, [u16; 2])> = Vec::new();
    let scan = phase::calibrate(
        &mut e,
        &mut test_claim(Scan),
        u32::MAX,
        || {},
        phase::ScanCtx {
            window: scan_window().0,
            polls: 10,
            trace: &mut t,
            log: &mut |p, r| log.push((p, r.negative)),
            ofs: None,
        },
    );
    assert_eq!(scan, phase::Scan::Centre(15));
    assert_eq!(log.len() as u32, e.records);
    assert_eq!(log[0], (phase::FALLBACK, [256, 0]));
    assert_eq!(log[50], (phase::FALLBACK, [256, 256]));
    let settle = (50 + phase::SETTLED_RUN) as usize;
    assert!(log[..settle].iter().all(|&(p, _)| p == phase::FALLBACK));
    assert_eq!((log[settle].0, log[settle + 1].0, log[settle + 2].0), (0, 0, 1));
    assert_eq!(log.last().unwrap().0, phase::PERIOD - 1);
}

/// Cold power-on model (unit): lane b sits off the flip until the centring trims it down 4 x 500 milli-codes
/// (DAC 1000 -> 960), every record costs 10 polls (cold records are slower). Centring = 5 x CENTRE_SETTLE records,
/// settle SETTLED_RUN, 3 phases x 2 records: 86 records.
fn cold_eye() -> (Eye, phase::Offsets) {
    let ofs = phase::Offsets { dac: [2000, 1000], span: [3000, 3000] };
    let mut e = eye(0, 0);
    e.ready_after = 10;
    e.ofs_b = Some(1000);
    e.b_by_dac = Some(|d| if d <= 960 { 128 } else { 2 });
    (e, ofs)
}

/// Polls of the cold model's settle + 3 judged phases: 26 records x 10, + 1 (the last record's READY needs its 11th
/// STATUS read inside the record's poll allowance).
const COLD_VERDICT_POLLS: u32 = (phase::SETTLED_RUN + 6) * 10 + 1;

#[test]
fn phase_check_cold_centring_keeps_the_verdict_budget() {
    // One shared budget sized for settle + judge was spent by a 4-step centring -> Unproven (budget, void at
    // the stored phase). Per-stage budgets: the centring has its own, the verdict still gets all of its polls.
    let (mut e, ofs) = cold_eye();
    let mut t = phase::Trace::default();
    let budget =
        phase::CheckBudget { centre: phase::CENTRE_RECORDS_MAX * 10, verdict: COLD_VERDICT_POLLS };
    let mut waits = 0u32;
    let c = phase::check_logged(
        &mut e,
        &mut test_claim(Scan),
        budget,
        || waits += 1,
        phase::ScanCtx {
            window: scan_window().0,
            polls: 20,
            trace: &mut t,
            log: &mut |_, _| {},
            ofs: Some(&ofs),
        },
        12,
    );
    assert_eq!(c, phase::Check::Clean, "{t:?}");
    assert_eq!(
        (t.centre_steps, t.trim_milli, t.settle_records),
        (4, [0, -2000], phase::SETTLED_RUN)
    );
    assert!(!t.budget_out && !t.centre_budget_out && t.void_phase.is_none(), "{t:?}");
    assert_eq!((e.records, waits), (86, 860));
}

#[test]
fn phase_check_out_of_budget_stays_unproven() {
    // the verdict budget truly runs out (one record short of the 3 judged phases): Unproven, budget, the stored phase
    // named, as on the unit
    let (mut e, ofs) = cold_eye();
    let mut t = phase::Trace::default();
    let budget = phase::CheckBudget {
        centre: phase::CENTRE_RECORDS_MAX * 10,
        verdict: COLD_VERDICT_POLLS - 10,
    };
    let c = phase::check_logged(
        &mut e,
        &mut test_claim(Scan),
        budget,
        || {},
        phase::ScanCtx {
            window: scan_window().0,
            polls: 20,
            trace: &mut t,
            log: &mut |_, _| {},
            ofs: Some(&ofs),
        },
        12,
    );
    assert_eq!(c, phase::Check::Unproven, "{t:?}");
    assert!(t.budget_out && !t.centre_budget_out && t.void_phase == Some(20), "{t:?}");
    // the settle wait cannot finish: Unproven, budget, no phase judged
    let (mut e, ofs) = cold_eye();
    let budget = phase::CheckBudget {
        centre: phase::CENTRE_RECORDS_MAX * 10,
        verdict: (phase::SETTLED_RUN - 1) * 10,
    };
    let c = phase::check_logged(
        &mut e,
        &mut test_claim(Scan),
        budget,
        || {},
        phase::ScanCtx {
            window: scan_window().0,
            polls: 20,
            trace: &mut t,
            log: &mut |_, _| {},
            ofs: Some(&ofs),
        },
        12,
    );
    assert_eq!(c, phase::Check::Unproven, "{t:?}");
    assert!(t.budget_out && t.void_phase.is_none(), "{t:?}");
    // the centring's budget runs out after 2 of its 4 steps: reported apart (centrebudget); lane b, still off the
    // flip, never settles and the verdict budget ends the check: Unproven, bounded by centre + verdict polls
    let (mut e, ofs) = cold_eye();
    let budget =
        phase::CheckBudget { centre: 3 * phase::CENTRE_SETTLE * 10, verdict: COLD_VERDICT_POLLS };
    let mut waits = 0u32;
    let c = phase::check_logged(
        &mut e,
        &mut test_claim(Scan),
        budget,
        || waits += 1,
        phase::ScanCtx {
            window: scan_window().0,
            polls: 20,
            trace: &mut t,
            log: &mut |_, _| {},
            ofs: Some(&ofs),
        },
        12,
    );
    assert_eq!(c, phase::Check::Unproven, "{t:?}");
    assert!(t.centre_budget_out && t.budget_out && t.centre_steps == 2, "{t:?}");
    assert_eq!(waits, budget.centre + budget.verdict);
}

#[test]
fn phase_calibrate_no_clean_and_all_clean() {
    let mut e = eye(0, 0);
    e.zone_a = false;
    // CH2 zone only: run 35..29 (59 long, wraps) -> centre 35 + 29 = 64 -> 0
    assert_eq!(calibrate_short(&mut e, &mut test_claim(Scan), 10, || {}), phase::Scan::Centre(0));
    // every phase bad after the settle: no clean phase, the scan is complete and not void
    let mut e = eye(0, 0);
    e.all_bad_from = Some(phase::SETTLED_RUN);
    let mut t = phase::Trace::default();
    assert_eq!(
        calibrate_traced(&mut e, &mut test_claim(Scan), 10, u32::MAX, || {}, &mut t),
        phase::Scan::NoClean
    );
    assert_eq!((t.attempts, t.void_phase), (1, None));
    assert_eq!(e.records, phase::SETTLED_RUN + 2 * u32::from(phase::PERIOD));
    // no zone visible in either lane: every phase clean, the fallback phase
    let mut e = eye(0, 0);
    e.zone_a = false;
    e.zone_b = 100..=100;
    assert_eq!(
        calibrate_short(&mut e, &mut test_claim(Scan), 10, || {}),
        phase::Scan::Centre(phase::FALLBACK)
    );
    assert_eq!(e.records, phase::SETTLED_RUN + 2 * u32::from(phase::PERIOD));
}

#[test]
fn phase_apply_writes_target_then_strobe() {
    let mut r = Rec::default();
    phase::apply(&mut r, 48);
    assert_eq!(r.writes(), vec![(CAP_PHASE, 0x110), (CMD_CAP_PHASE, 1)]);
}

#[test]
fn phase_scan_setup_flips_at_gnd() {
    // the scan must run where GND flips mid-scale (1 V/div), not in RANGE_MAX; nothing else of the user setup is taken over.
    let mut user = start::Setup::default();
    user.ch[1].on = false;
    user.ch[0].range = fe::RANGE_MAX;
    user.ch[0].pos = 40;
    user.tb = 3;
    user.sweep = Sweep::Single;
    user.trig_level_px = 17;
    user.mode = crate::start::AcqMode::Peak;
    let s = phase::scan_setup(&user);
    assert!(
        s.ch.iter().all(|c| c.on && c.range == 10 && c.pos == 0 && c.coupling == fe::Coupling::Dc)
    );
    assert_eq!((s.tb, s.sweep, s.trig_level_px), (15, Sweep::Auto, 0));
    assert!(
        !s.mode.is_peak() && !s.acq().peak_active(),
        "the scan reads Sample records, not the user's Peak"
    );
}

/// The scan setup is the default one (one Auto record at GND, no segments, no low-pass, edge
/// trigger without holdoff, CH1 source) whatever the user setup; only the bandwidth limit is the
/// user's (the scan calibrates through that front end path, `ScanHost::cal(bw_limit)`).
#[test]
fn phase_scan_setup_ignores_every_user_field_but_the_bandwidth_limit() {
    use crate::acq::{Depth, Slope, TrigKind, TrigQual};
    let ch =
        fe::Channel { on: false, coupling: fe::Coupling::Ac, range: 3, pos: -40, invert: true };
    let mut user = start::Setup {
        ch: [ch; 2],
        bw_limit: [false; 2],
        tb: 3,
        depth: Depth::K8,
        trig_source: 1,
        slope: Slope::Falling,
        sweep: Sweep::Single,
        trig_level_px: -17,
        h_pos_ps: 123_000_000,
        trig_ac: true,
        trig_qual: TrigQual {
            kind: TrigKind::Timeout,
            shorter: true,
            time: 5,
            band: 2,
            holdoff: 9,
            ..TrigQual::default()
        },
        xy: true,
        mode: crate::start::AcqMode::Peak,
        rec_split: start::RecSplit::some(77),
        seg_lp: 0,
    };
    user.set_segments(4);
    user.set_lp(4);
    assert_ne!(user, start::Setup::default());
    assert_eq!(phase::scan_setup(&user), phase::scan_setup(&start::Setup::default()));
    assert_eq!(phase::scan_setup(&start::Setup::default()).bw_limit, [false; 2]);
    user.bw_limit = [true, false];
    assert_eq!(phase::scan_setup(&user).bw_limit, [true, false]);
}

/// Scope features only on the image of the map the fw is built from: 0xBE = 0x53C4 (interface v3
/// with the owner map) AND map_rev (0x04, [15:8] major, [7:0] minor) = the generated MAP_REV_V3;
/// every other image (the map before it 0x53C3 with map_rev 4-12, older layouts 0x53C2 / 0x53C1,
/// the original FPGA's image 0x5307, its bit 13/14-swapped read, bus idle/float values) or another
/// map revision is refused (image::Loaded::state Mismatch).
/// Loaded::read reads 0x04 only on the v3 image ID.
#[test]
fn scope_image_refuses_all_but_v3_of_this_map_rev() {
    let (id, rev) = (regs::IMAGE_ID_V3, regs::MAP_REV_V3);
    assert_eq!((id, rev), (0x53C4, 0x0300));
    let kind_of = |id: u16, rev: u16, kind: u16| {
        RegFile::with((
            Answers::new(&[(FPGA_READY, 1), (IMAGE_ID, id), (MAP_REV, rev), (IMAGE_KIND, kind)]),
            Otherwise(0xDEAD),
        ))
    };
    let fpga = |id: u16, rev: u16| kind_of(id, rev, regs::image_kind::PRODUCT);
    let state = |id, rev| image::Loaded::read(&mut fpga(id, rev)).state();
    assert_eq!(state(id, rev), image::ImageState::Match);
    for kind in [0, 4, 0xFFFF] {
        assert_eq!(
            image::Loaded::read(&mut kind_of(id, rev, kind)).state(),
            image::ImageState::Mismatch,
            "image kind {kind:#06x}"
        );
    }
    for old in (4..=12).chain([rev]) {
        assert_eq!(state(0x53C3, old), image::ImageState::Mismatch, "old image, map_rev {old}");
    }
    for other in [0, 12, rev + 1, rev - 1, rev + 0x100, rev - 0x100, 0xFFFF] {
        assert_eq!(state(id, other), image::ImageState::Mismatch, "map_rev {other:#06x}");
    }
    for other in [0x53C2u16, 0x53C1, 0x5307, 0x3307, 0x33C4, 0x0000, 0xFFFF] {
        assert_eq!(state(other, rev), image::ImageState::Mismatch, "{other:#06x}");
    }
    let mut v3 = fpga(id, rev);
    assert_eq!(
        (image::Loaded::read(&mut v3).map_rev, v3.ops()),
        (
            rev,
            std::vec![
                ('r', FPGA_READY),
                ('r', IMAGE_ID),
                ('r', MAP_REV),
                ('r', BUILD),
                ('r', IMAGE_KIND)
            ]
        )
    );
    for foreign in [0x53C3, 0x5307] {
        let mut old = fpga(foreign, 7);
        assert_eq!(image::Loaded::read(&mut old).map_rev, 0, "map_rev not read on a foreign image");
        assert_eq!(old.ops(), [('r', FPGA_READY), ('r', IMAGE_ID)]);
    }
}

/// The write gate (`image::Gated`) behind an image that answers `id` / `rev`, after a reload from the matching image: `before`
/// ran on the matching one, the result = the writes of `after`.
fn writes_after_reload(
    id: u16,
    rev: u16,
    before: impl FnOnce(&mut image::Gated<RegFile<(Answers, Otherwise)>>),
    after: impl FnOnce(&mut image::Gated<RegFile<(Answers, Otherwise)>>),
) -> Vec<(u8, u16)> {
    let rows = Answers::new(&[
        (FPGA_READY, 1),
        (IMAGE_ID, regs::IMAGE_ID_V3),
        (MAP_REV, regs::MAP_REV_V3),
        (IMAGE_KIND, regs::image_kind::PRODUCT),
    ]);
    let mut bus = image::Gated::new(RegFile::with((rows, Otherwise(0))));
    assert!(bus.load().is_match());
    before(&mut bus);
    bus.ungated().rows.0.answer(IMAGE_ID, id);
    bus.ungated().rows.0.answer(MAP_REV, rev);
    bus.load();
    bus.ungated().clear_log();
    after(&mut bus);
    bus.ungated().writes()
}

/// The images another register map answers with: the old image ID, an older and a newer major map revision.
const OTHER_MAPS: [(u16, u16); 3] = [
    (0x53C3, 12),
    (regs::IMAGE_ID_V3, regs::MAP_REV_V3 - 0x100),
    (regs::IMAGE_ID_V3, regs::MAP_REV_V3 + 0x100),
];

/// The gate over every row address: on another map only the rows of the image message and the reload trigger are written; a
/// bus that has not read an image yet is as closed; the matching image gets every write.
#[test]
fn another_map_gets_only_the_rows_of_the_image_message() {
    struct All(Vec<u8>, Option<[u16; 3]>);
    impl Bus for All {
        fn write_raw(&mut self, reg: u8, _: u16) {
            self.0.push(reg);
        }
        fn read_raw(&mut self, reg: u8) -> u16 {
            let [ready, id, rev] = self.1.unwrap_or([0; 3]);
            match reg {
                FPGA_READY => ready,
                IMAGE_ID => id,
                MAP_REV => rev,
                IMAGE_KIND => regs::image_kind::PRODUCT,
                _ => 0,
            }
        }
    }
    let rows = |answer: Option<[u16; 3]>| {
        let mut bus = image::Gated::new(All(Vec::new(), answer));
        if answer.is_some() {
            bus.load();
        }
        (0..=255u8).for_each(|r| bus.write_raw(r, 1));
        core::mem::take(&mut bus.ungated().0)
    };
    let mut message = vec![OVERLAY_DATA, OVERLAY_PTR, BACKLIGHT, IMAGE_ID];
    message.extend(regs::PALETTE.iter().map(|p| p.addr()));
    message.sort_unstable();
    for (id, rev) in OTHER_MAPS {
        assert_eq!(rows(Some([1, id, rev])), message, "image {id:04X} map_rev {rev:04X}");
    }
    assert_eq!(rows(Some([0, regs::IMAGE_ID_V3, regs::MAP_REV_V3])), message, "no image answers");
    assert_eq!(rows(None), message, "before the first read");
    assert_eq!(
        rows(Some([1, regs::IMAGE_ID_V3, regs::MAP_REV_V3])).len(),
        256,
        "the matching image"
    );
}

/// The jobs that write without reading the image, on another map after a reload: the trace frame's clear upload once the setup
/// is gone, the REF layer, the acquisition start / stop / force, takes and the window, the generator table, the front end's
/// DMM row, the capture phase, the progress bar and the sleep row. On the matching image each of them writes.
#[test]
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
fn a_running_job_writes_nothing_to_another_map() {
    use image::Gated;
    type Fpga = Gated<RegFile<(Answers, Otherwise)>>;
    let cal = crate::fe::Cal::parse(crate::test_record::TABLE).unwrap();
    let setup = start::Setup::default();
    let jobs: [(&str, &dyn Fn(&mut Fpga)); 12] = [
        ("ref upload", &|b| {
            refwave::upload(b, 0, 0, [0x8080u16; 300]);
        }),
        ("ref hide", &|b| {
            refwave::hide(b, 1, 0);
        }),
        ("ref clear", &|b| refwave::clear(b)),
        ("start", &|b| {
            start::start(b, &cal, &setup);
        }),
        ("stop", &|b| start::stop(b, &setup)),
        ("force", &|b| start::force(b)),
        ("release", &|b| window::release(b)),
        ("rewindow", &|b| window::rewindow(b)),
        ("generator stop", &|b| gen::stop(b)),
        ("dmm aux", &|b| fe::write_dmm_aux(b, true, true)),
        ("phase", &|b| phase::apply(b, 3)),
        ("progress and sleep", &|b| {
            glass::display::progress(b, Some(5));
            b.set(regs::SLEEP, 1);
        }),
    ];
    for (name, job) in jobs {
        for (id, rev) in OTHER_MAPS {
            assert_eq!(
                writes_after_reload(id, rev, |_| (), |b| job(b)),
                [],
                "{name} on {id:04X} map_rev {rev:04X}"
            );
        }
        assert!(
            !writes_after_reload(regs::IMAGE_ID_V3, regs::MAP_REV_V3, |_| (), |b| job(b))
                .is_empty(),
            "{name}: matching image"
        );
    }
    // the trace frame of the matching image, then the setup is gone
    for (id, rev) in OTHER_MAPS.into_iter().chain([(regs::IMAGE_ID_V3, regs::MAP_REV_V3)]) {
        let frame = core::cell::RefCell::new(spans::FrameUpload::new());
        let up = writes_after_reload(
            id,
            rev,
            |b| {
                frame.borrow_mut().start();
                frame.borrow_mut().finished(true);
                assert!(frame.borrow_mut().pass(b, true).uploaded);
            },
            |b| {
                frame.borrow_mut().pass(b, false);
            },
        );
        assert_eq!(
            up.is_empty(),
            id != regs::IMAGE_ID_V3 || rev != regs::MAP_REV_V3,
            "clear upload on {id:04X} map_rev {rev:04X}"
        );
    }
}

/// Register-write stimulus for the FPGA simulation: the fw's own host write lists per scenario,
/// replayed by the chip testbench / cosim. One line per op: `W rr vvvv` (hex register write), `T n`
/// (CMD_TAKE, poll READY, read TAKE_LEN, TAKE_START and TAKE_REF, pop n words of RECORD_FIFO,
/// release), `P n` (`T n` of a take that is already written), `R rr` (one register read), `D us`
/// (simulated wait); the replay list format of fpga/verify/v3stim. The window rows of a take stand
/// before it, n = its WIN_WORDS. Checked in under fpga/verify/v3stim/v3/<name>.lst (interface v3,
/// the `start` write path); a stale list fails, `V3STIM_WRITE=1` rewrites them. The lists directly
/// in fpga/verify/v3stim/ are of the older register layout and frozen (no generator left: start()
/// writes interface v3 only). The lists follow the calibration record `table`; the checked-in ones
/// follow the record of the authors' instrument.
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
fn v3stim_scenarios(table: &[u8]) -> Vec<(&'static str, Vec<String>)> {
    use crate::acq::Depth;
    use crate::start::{Setup, start};
    use crate::window::Window;
    use std::slice::from_ref;
    let cal = crate::fe::Cal::parse(table).unwrap();
    // the writes of `b` as lines
    let lines = |b: &Rec| -> Vec<String> {
        b.writes().iter().map(|(r, x)| format!("W {r:02x} {x:04x}")).collect()
    };
    // the FIFO words of the window `win` of a record of `s`; its rows; its rows and the take
    let words = |s: &Setup, win: &Window| win.words(s.place().single);
    let rows = |s: &Setup, win: &Window| -> Vec<String> {
        let mut b = Rec::default();
        window::write(&mut b, win, s.place());
        lines(&b)
    };
    let take = |s: &Setup, win: &Window| -> Vec<String> {
        let mut v = rows(s, win);
        v.push(format!("T {}", words(s, win)));
        v
    };
    let ops = |setup: &Setup, takes: &[Window]| -> Vec<String> {
        let mut b = Rec::default();
        start(&mut b, &cal, setup);
        let mut v = lines(&b);
        v.extend(takes.iter().flat_map(|win| take(setup, win)));
        v
    };
    let disp = |s: &Setup| window::take_window(&Window::at(&s.acq(), s.h_pos_ps));
    let base = Setup::default();
    let single =
        Setup { tb: 3, ch: [base.ch[0], crate::fe::Channel { on: false, ..base.ch[1] }], ..base };
    let zip = Setup { tb: 20, ..base };
    let deep = Setup { depth: Depth::S16K, ..base };
    let hpos = Setup { h_pos_ps: i64::MAX / 4, ..base };
    // peak: the fw's own PEAK start (Setup peak, Acq::peak_active at 500 us/div 4K), no re-written acq group
    let peak = Setup { mode: crate::start::AcqMode::Peak, ..base };
    assert!(peak.acq().peak_active());
    let rec_w = crate::take::record_window(1000);
    let rec_full = crate::take::record_window(4000);
    // system row (register 0x10): APPLY writes (acq group, sample reload x 2) without
    // an ARM: the running records keep the old settings (take 2 = old rate); the next CMD_ARM
    // applies them (take 3 = new rate).
    let b_regs = base.acq().regs();
    let mut k2_w = Rec::default();
    crate::acq::AcqRegs { sample_div: b_regs.sample_div.max(1) * 2, ..b_regs }.write(&mut k2_w);
    let mut k2 = ops(&base, &[rec_w]);
    k2.extend(k2_w.writes().iter().map(|(r, x)| format!("W {r:02x} {x:04x}")));
    k2.extend(take(&base, &rec_w));
    k2.push(format!("W {:02x} 0000", crate::regs::addr::CMD_ARM));
    k2.extend(take(&base, &rec_w));
    // system row roll (roll review; truth ROLL): AUTO at 50 ms/div = ROLL 1 from start(). Two takes
    // while the roll record fills (take_len grows); stop() with a STATUS read right after its RUN 0
    // write (STOPPED at once); two held takes (equal take_len and data); resume() (stop release: a
    // new roll record, take_len small again); ROLL 0 written without an arm or run edge (the FPGA
    // facade holds it back, the running roll record goes on).
    let roll = Setup { tb: crate::acq::ROLL_FROM_TB, ..base };
    assert!(roll.roll());
    let roll_take = take(&roll, &Window::roll(&roll.acq()));
    let gap = "D 3000".to_string(); // us: >= 15 elements at 50 ms/div (200 us per element)
    // the take after a record start (start(), resume()) waits 10 ms = 50 elements
    let start_gap = "D 10000".to_string();
    let w = |v: &mut Vec<String>, rec: &Rec, read_after_run: bool| {
        for &(r, x) in rec.writes().iter() {
            v.push(format!("W {r:02x} {x:04x}"));
            if read_after_run && r == crate::regs::addr::RUN {
                v.push(format!("R {:02x}", crate::regs::addr::STATUS));
            }
        }
    };
    let mut rl = ops(&roll, &[]);
    rl.extend([&roll_take[..], from_ref(&start_gap), &roll_take].concat());
    let mut stop_w = Rec::default();
    crate::start::stop(&mut stop_w, &roll);
    w(&mut rl, &stop_w, true);
    rl.extend([&roll_take[..], from_ref(&gap), &roll_take].concat());
    let mut resume_w = Rec::default();
    crate::start::resume(&mut resume_w);
    w(&mut rl, &resume_w, false);
    rl.extend([&roll_take[..], from_ref(&start_gap), &roll_take].concat());
    rl.extend([format!("W {:02x} 0000", crate::regs::addr::ROLL), gap.clone()]);
    rl.extend_from_slice(&roll_take);
    // deep-depth (truth DEEP32 RATE + MONO): K32 dual (one ring, the whole store), one display
    // take, then one raw record take of 2048 pops centred on element 16384 (a continuous ramp
    // across it, rate per the reload; the record centre = the trigger element)
    let k32 = Setup { depth: Depth::K32, ..base };
    let d32 = ops(
        &k32,
        &[
            disp(&k32),
            Window { mode: crate::window::Mode::Pass, win_start: 16384 - 1024, win_len: 2048 },
        ],
    );
    // PRE 16384 + the trigger element + POST 16383 = 32768 elements, RING_LOG2 0; the raw window from trigger - 1024
    for want in ["W 16 4000", "W 18 3fff", "W 1b 0000", "W 50 fc00", "T 2048"] {
        assert!(d32.iter().any(|l| l == want), "K32 list: {want}");
    }
    // deep-depth (truth DEEP64 RATE + MONO): K64 = CH1 only at 1 ms/div = 5 MSa/s packed SINGLE
    // (reload 24) over the whole store; one display take, then one raw record take of 2048 samples
    // centred on sample 32768 (element 16384) = the record centre = the trigger element; two
    // samples in a FIFO word
    let k64 = Setup { depth: Depth::K64, tb: 16, ..single };
    let d64 = ops(
        &k64,
        &[
            disp(&k64),
            Window { mode: crate::window::Mode::Pass, win_start: 32768 - 1024, win_len: 2048 },
        ],
    );
    for want in
        ["W 16 4000", "W 18 3fff", "W 1b 0000", "W 22 0001", "W 20 0018", "W 50 fc00", "T 1024"]
    {
        assert!(d64.iter().any(|l| l == want), "K64 list: {want}");
    }
    //  (truth TRIGPOS + CENTRE): falling trigger on the default ramp (sh 11, no '# ramp' header:
    //  the
    // sawtooth wrap = a one-sample drop every 2^19 core clocks), Normal sweep; take 0 = the display
    // take (INTERP: its interp_source PASS take), take 1 = a PASS window of 1000 samples from
    // trig_sample - 500. Header lines (replay ignores them): '# centre mode M ratio R win_len N tb
    // T' (the display window; INTERP: the interpolated window, ratio = outputs per sample). The tb
    // per list = the slowest one whose window has the list's (Fmt, Mode) and whose ramp period
    // exceeds twice the longest take (one wrap per take = the trigger); centre_hpos also needs
    // h_pos = +2 div unclamped. centre_hpos_min / centre_hpos_max: K4 DUAL at tb 13 (zip 10) with
    // h_pos at the end of `Window::h_range_ps` where POST is the minimum / maximum (the recorder's
    // two extreme splits); take 1 = the PASS window of 1000 samples clamped into the record (the
    // trigger lies at the record's edge), extra headers '# hpos ...', '# centre target C|none'.
    use crate::acq::{Acq, Slope, TIMEBASES};
    use crate::window::{Fmt, Mode};
    let falling = Setup { slope: Slope::Falling, sweep: Sweep::Normal, ..base };
    let falling_ch1 =
        Setup { ch: [base.ch[0], crate::fe::Channel { on: false, ..base.ch[1] }], ..falling };
    // samples per ramp period: 2^19 core clocks at 125 MHz x the sample rate
    let ramp_period = |a: &Acq| (1u64 << 19) as f64 * a.rate_milli_sps() as f64 / 125e9;
    let kind = |m: Mode| match m {
        Mode::Pass => "pass",
        Mode::Zip(_) => "zip",
        Mode::Interp(_) => "interp",
    };
    // `fixed`: that tb instead of the search (centre_peak_zip, the ramp wraps ~1.4 times per display
    // take there; the first wrap in it is the trigger one, the PASS take of 1000 samples holds one wrap)
    #[derive(Clone, Copy, PartialEq)]
    enum Hp {
        Centre,
        Div2,
        PostMin,
        PostMax,
    }
    let centre = |name: &'static str,
                  s: Setup,
                  fmt: Fmt,
                  mode: &str,
                  hp: Hp,
                  fixed: Option<u8>|
     -> (&'static str, Vec<String>) {
        let hpos = hp == Hp::Div2;
        let with_tb = |tb: u8| {
            let mut s = Setup { tb, ..s };
            match hp {
                Hp::Centre => {}
                Hp::Div2 => s.h_pos_ps = 2 * crate::acq::tb_ns(s.acq().tb_index()) as i64 * 1000, // +2 div: trigger right of centre
                Hp::PostMin | Hp::PostMax => {
                    // the h_range end whose record has the smallest / largest POST (the other end = the opposite)
                    let (lo, hi) = Window::h_range_ps(&s.acq());
                    let post = |h: i64| Setup { h_pos_ps: h, ..s }.acq().regs().post;
                    let (at_min, at_max) = if post(lo) < post(hi) { (lo, hi) } else { (hi, lo) };
                    s.h_pos_ps = if hp == Hp::PostMin { at_min } else { at_max };
                }
            }
            s
        };
        let fits = |s: &Setup| {
            let a = s.acq();
            let w = Window::at(&a, s.h_pos_ps);
            let shift = f64::from(Window::of(&a).first() - w.first());
            Fmt::of(&a) == fmt
                && kind(w.mode) == mode
                && ramp_period(&a) > 2.0 * f64::from(w.span().max(1000))
                && (!hpos
                    || (shift - s.h_pos_ps as f64 * a.rate_milli_sps() as f64 / 1e15).abs() <= 1.0)
        };
        let s = match fixed {
            Some(tb) => {
                let s = with_tb(tb);
                let a = s.acq();
                assert!(
                    Fmt::of(&a) == fmt && kind(Window::at(&a, s.h_pos_ps).mode) == mode,
                    "{name}: tb {tb} not {fmt:?} {mode}"
                );
                assert!(ramp_period(&a) > 1000.0, "{name}: one wrap per PASS take");
                s
            }
            None => (0..TIMEBASES as u8).rev().map(with_tb).find(fits).unwrap_or_else(|| {
                panic!("{name}: no tb with {fmt:?} {mode} and one ramp wrap per take")
            }),
        };
        let a = s.acq();
        let w = Window::at(&a, s.h_pos_ps);
        assert!(
            !s.roll()
                && w == crate::start::display_window(&s, &crate::acquire::RecordView::RUNNING),
            "{name}: the fw display window"
        );
        let t = a.trig_sample();
        let ratio = w.interp_source().map_or(w.ratios().0, |(_, i)| i);
        let depth = a.depth.samples() as i32;
        let start1 = (t - 500).clamp(0, depth - 1000); // the PASS take inside the record (the trigger at its edge)
        let mut v = vec![format!(
            "# centre mode {} ratio {ratio} win_len {} tb {}",
            kind(w.mode),
            w.win_len,
            s.tb
        )];
        if matches!(hp, Hp::PostMin | Hp::PostMax) {
            let r = a.regs();
            assert!(
                Fmt::of(&a) == Fmt::Dual
                    && ratio == 10
                    && kind(w.mode) == "zip"
                    && start1 + 1000 <= depth,
                "{name}"
            );
            assert!(
                u32::from(r.pre) + 1 + u32::from(r.post) == a.depth.samples(),
                "{name}: PRE, the trigger element and POST are the record"
            );
            assert!(start1 <= t && t < start1 + 1000, "{name}: trigger in the PASS take");
            v.push(format!(
                "# hpos h_pos_ps {} post {} pre {} split {}",
                s.h_pos_ps, r.post, r.pre, a.split
            ));
            // the trigger marker column of the display take (Window::at): none where the trigger precedes the first shown
            // point (no wrap to see in take 0)
            let rel = t - w.first();
            let target = if rel >= 1 && rel < w.span() as i32 {
                format!("{:.2}", f64::from(rel) * 300.0 / f64::from(w.span()))
            } else {
                "none".into()
            };
            v.push(format!("# centre target {target}"));
        }
        v.extend(ops(
            &s,
            &[
                window::take_window(&w),
                Window { mode: Mode::Pass, win_start: start1, win_len: 1000 },
            ],
        ));
        (name, v)
    };
    let k4 = |s: Setup| Setup { depth: Depth::K4, ..s };
    // (truth LANE): SINGLE at 250 MSa/s (K4, CH1 falling, Normal), the same edge once on pair
    // sample 0 and once on pair sample 1. Stimulus (v3stim_lists header, cosim_top.v ramp): sh 0 =
    // one ramp code per core clock; lane_single_s0 bofs 0: a = b = code k, merged stream x[n] = n /
    // 2 (wrap 255 -> 0 on slot 0 = group a); lane_single_s1 bofs 1: b = k + 1, x[n] = (n + 1) / 2 =
    // the s0 stream one sample earlier (wrap on slot 1 = group b; trigger stage 1: SINGLE slot0 =
    // group a, slot1 = group b, hysteresis over slot 0 then slot 1). Same writes in both lists: 2
    // PASS takes of 1000 samples (500 words) from trig_sample - 500. The window counts from the
    // trigger sample, whichever of the two it is: the trigger is sample 500 of the take in both
    // lists.
    let lane_single = |name: &'static str| -> (&'static str, Vec<String>) {
        let s = (0..TIMEBASES as u8)
            .map(|tb| Setup { tb, ..k4(falling_ch1) })
            .find(|s| {
                let a = s.acq();
                Fmt::of(&a) == Fmt::Single && a.rate_milli_sps() == 250_000_000_000
            })
            .expect("a SINGLE 250 MSa/s K4 time base");
        let a = s.acq();
        let t = a.trig_sample();
        let start1 = t - 500;
        assert!(
            start1 >= 0 && start1 + 1000 <= a.depth.samples() as i32,
            "{name}: PASS take in the record"
        );
        let pass = Window { mode: Mode::Pass, win_start: start1, win_len: 1000 };
        let mut v = vec![format!("# tb {}", s.tb)];
        v.extend(ops(&s, &[pass, pass]));
        (name, v)
    };
    //  (truth SEGCOUNT / SEGPOS / SEGTIME / SEGREWIN): a segmented record on the real
    // recorder + readout pair. The PASS centre list of `s` with the Segments choice `choice`
    // (start() writes SEQUENCE 1, RING_LOG2 = choice and SEG_SEL = the newest segment,
    // start::start): take 0 / 1 = run-mode takes during the fill (the newest finished segment;
    // CENTRE / TRIGPOS), then a wait for the whole sequence (every segment = one triggered record
    // of the default ramp, ceil((depth + 64) / ramp period) + 1 periods each at most), the
    // SEG_COUNT read, and per segment of `sels` its SEG_TIME rows (0x54-0x56) and a hold take of
    // the same PASS window (the SEG_SEL write of start::select_segment; the take's CMD_TAKE drops
    // the previous claim as its release). `rewin`: then a raw claim of the last segment (CMD_TAKE,
    // READY in STATUS), one re-window (window::rewindow, 0x5B) inside it to the 32 samples from
    // trig_sample - 100, popped by RECORD_FIFO row reads, STATUS read after it, released
    // (window::release). Headers: '# seg segments N sels k..', '# seg rewindow off O len L' (O =
    // offset in the last hold take).
    const RAMP_PERIOD_US: f64 = (1u64 << 19) as f64 / 125.0; // default ramp (sh 11): 2^19 core clocks of 8 ns
    let seg = |name: &'static str,
               s: Setup,
               fmt: Fmt,
               choice: u8,
               sels: &[u8],
               rewin: bool|
     -> (&'static str, Vec<String>) {
        let s = Setup { seg_lp: choice, ..s };
        let (_, mut v) = centre(name, s, fmt, "pass", Hp::Centre, None);
        let tb: u8 = v[0].rsplit(' ').next().unwrap().parse().unwrap(); // '# centre mode .. tb T'
        let s = Setup { tb, ..s };
        let a = s.acq();
        let segments = a.segments();
        assert_eq!(segments, 1 << choice, "{name}: segments of choice {choice}");
        assert!(
            sels.iter().all(|&k| u32::from(k) < segments) && u32::from(sels[0]) == segments - 1,
            "{name}: sels {sels:?}"
        );
        let has = |v: &[String], l: String| v.contains(&l);
        assert!(
            has(&v[..], format!("W {RING_LOG2:02x} {choice:04x}"))
                && has(&v[..], format!("W {SEQUENCE:02x} 0001")),
            "{name}: a sequence of 2^choice rings"
        );
        assert!(
            has(&v[..], format!("W {:02x} {:04x}", crate::regs::addr::SEG_SEL, segments - 1)),
            "{name}: SEG_SEL newest"
        );
        let t = a.trig_sample();
        let per_seg = (f64::from(a.depth.samples() + 64) / ramp_period(&a)).ceil() + 1.0;
        let wait_us = (f64::from(segments) * per_seg * RAMP_PERIOD_US).ceil() as u64;
        let sel_list: Vec<String> = sels.iter().map(|k| k.to_string()).collect();
        v.insert(1, format!("# seg segments {segments} sels {}", sel_list.join(" ")));
        v.push(format!("D {wait_us}"));
        v.push(format!("R {:02x}", crate::regs::addr::SEG_COUNT));
        for &k in sels {
            v.push(format!("W {:02x} {k:04x}", crate::regs::addr::SEG_SEL));
            for r in 0..3u8 {
                v.push(format!("R {:02x}", crate::regs::addr::SEG_TIME_LO + r));
            }
            v.extend(take(&s, &Window { mode: Mode::Pass, win_start: t - 500, win_len: 1000 }));
        }
        if rewin {
            v.insert(2, "# seg rewindow off 400 len 32".into());
            v.push(format!("W {CMD_TAKE:02x} 0001"));
            v.push("D 200".into());
            v.push(format!("R {:02x}", crate::regs::addr::STATUS));
            let part = Window { mode: Mode::Pass, win_start: t - 100, win_len: 32 };
            v.extend(rows(&s, &part));
            let mut rw = Rec::default();
            crate::window::rewindow(&mut rw);
            v.extend(lines(&rw));
            v.push("D 200".into());
            v.push(format!("R {:02x}", crate::regs::addr::STATUS));
            v.extend((0..words(&s, &part)).map(|_| format!("R {RECORD_FIFO:02x}")));
            let mut rl = Rec::default();
            crate::window::release(&mut rl);
            v.extend(rl.writes().iter().map(|(r, x)| format!("W {r:02x} {x:04x}")));
            assert_eq!(
                v.iter().filter(|l| l.starts_with("W 5b ")).count(),
                1,
                "{name}: one re-window"
            );
        }
        (name, v)
    };
    let seg_dual = seg("seg_dual", k4(falling), Fmt::Dual, 3, &[7, 0, 5], true);
    let seg_single = seg("seg_single", k4(falling_ch1), Fmt::Single, 2, &[3, 1, 0], false);
    // (truth TQPOS / TQHOLD): one list per non-edge trigger type with a non-zero holdoff, Normal
    // sweep, CH1 source, on a fast cosim ramp (header '# ramp sh N'; SINGLE runt: '# ramp binv 1' =
    // ADC b = ~ramp, so the SINGLE stream a, b, a, b holds a runt). Every type fires once per ramp
    // period at a fixed phase after the ramp wrap (`tq_window`); the K4 record is segmented (4
    // segments) so the SEG_TIME rows give the spacing of consecutive triggers: holdoff H < spacing
    // <= H + one ramp period (the trigger spec, holdoff; H above the segment
    // re-arm, so the holdoff is the binding gap). List: start() (segments 2 = 4), a PASS window
    // over the whole record, one run take (the newest finished segment), the sequence wait,
    // SEG_COUNT, then per segment k of 3, 0, 1, 2: SEG_SEL k, its SEG_TIME rows, a hold take. No
    // headers.
    use crate::acq::{TrigKind, TrigQual};
    // The trigger spec: clocks after the ramp wrap (raw -128) where the type's event lies, for a
    // rising sawtooth of 2^sh clocks per code (first clock at code x: (x + 128) << sh); None = the
    // type does not fire on this stimulus. `binv`: SINGLE stream (a, -1 - a) (cosim ADC b = ~ramp).
    let tq_window = |r: &crate::acq::TrigRegs, sh: u32, binv: bool| -> Option<(u32, u32)> {
        let (hi, lo) = (i32::from(r.hi as u8 as i8), i32::from(r.lo as u8 as i8));
        let c = |x: i32| ((x + 128) as u32) << sh;
        let (kind, shorter, falling) = (r.kind & 7, r.kind & 8 != 0, r.slope & 1 == 1);
        let cond = |elapsed: u32| if shorter { elapsed < r.time } else { elapsed > r.time };
        match (kind, falling, binv) {
            // pulse width, falling = a low pulse: from the wrap (state 1 -> 0 at <= lo) back to idle at >= hi
            (1, true, false) => cond(c(hi)).then_some((c(hi), c(hi))),
            // timeout, rising: idle (low) from the wrap (edge to idle) until >= hi; fires once the time has passed
            // (or at the first armed / holdoff-free clock after it, in the same idle stay)
            (2, false, false) => (r.time < c(hi)).then_some((r.time, c(hi) - 1)),
            // runt, rising, SINGLE (a, -1 - a): both samples mid while lo < a < -1 - lo; the stretch ends at a = -1 - lo
            // (b = lo: back to idle) without reaching hi (-2 - lo < hi), depth: the peak -2 - lo >= lo + 4 (RUNT_DEPTH)
            (3, false, true) => {
                (-2 - lo < hi && -2 - lo >= lo + 4).then_some((c(-1 - lo), c(-1 - lo)))
            }
            // slope, rising: from the last idle sample (code lo + 1 = first above lo) to the first active one (>= hi)
            (4, false, false) => cond(c(hi) - c(lo + 1)).then_some((c(hi), c(hi))),
            // window, falling: the inside set = the first sample in [lo + 4, hi - 4] on the rising ramp
            (5, true, false) => (hi - lo >= 8).then_some((c(lo + 4), c(lo + 4))),
            _ => panic!("no docs/33 rule derived for type {kind} falling {falling} binv {binv}"),
        }
    };
    let tq = |name: &'static str, s: Setup, sh: u32, binv: bool| -> (&'static str, Vec<String>) {
        use fpga_model::trigger::{TrigModel, TrigRows, TrigSettings};
        let s = Setup { sweep: Sweep::Normal, depth: Depth::K4, seg_lp: 2, ..s };
        let a = s.acq();
        let r = s.trig().regs();
        let ar = a.regs();
        let single = ar.interleave;
        assert_eq!(single, binv, "{name}: binv = the SINGLE runt list");
        let segments = a.segments();
        assert_eq!(segments, 4, "{name}");
        let period = 256u32 << sh; // ramp period in clocks
        let (w0, w1) = tq_window(&r, sh, binv)
            .unwrap_or_else(|| panic!("{name}: does not fire by docs/33 §2.1"));
        // the fpga trigger model on the same rows and stimulus agrees (holdoff 0: one event per period; then the holdoff)
        let ramp = |t: u32| (((t >> sh) & 0xFF) as i32 - 128) as i8;
        let set = |h: u32| {
            let rows = TrigRows {
                type_word: r.kind,
                time: r.time,
                holdoff: h,
                source: r.source,
                slope: r.slope,
                hi: [r.hi, r.hi],
                lo: [r.lo, r.lo],
            };
            TrigSettings::from_rows(rows, single)
        };
        let run = |h: u32, n: u32| {
            let (mut m, st) = (TrigModel::new(), set(h));
            let (mut ev, mut rearm) = (vec![], 0u32);
            // one event per arm rise: arm drops for 4 clocks after each event (the recorder's
            // re-arm)
            for t in 0..n {
                let x = ramp(t);
                if let Some(e) =
                    m.clock(&st, x, if binv { !x } else { x }, t >= 16 && t >= rearm, false, t == 0)
                {
                    assert!(!e.forced, "{name}");
                    ev.push(e.idx);
                    rearm = t + 4;
                }
            }
            ev
        };
        assert!(4 * period < 1 << 17, "{name}: beat idx unwrapped");
        let ev = run(0, 4 * period);
        assert!(
            ev.len() >= 3 && ev[1..].iter().all(|&i| (w0..=w1).contains(&(i % period))),
            "{name}: model {ev:?} vs {w0}..{w1}"
        );
        // spc = samples per clock (DUAL: one per reload interval; SINGLE: two)
        let spc = f64::from(1 + u32::from(single)) / f64::from(ar.v3_sample_reload() + 1);
        let depth = a.depth.samples() as i32;
        let t = a.trig_sample();
        assert!(
            (f64::from(w1) * spc) as i32 + 8 < t,
            "{name}: the wrap before the trigger lies in the record"
        );
        let per_seg = (f64::from(depth + 64) / (f64::from(period) * spc)).ceil() as u32 + 1;
        assert!(
            r.holdoff > per_seg * period,
            "{name}: holdoff {} above the segment re-arm {} periods",
            r.holdoff,
            per_seg
        );
        let hev = run(r.holdoff, 4 * r.holdoff.max(4 * period));
        assert!(hev.len() >= 3, "{name}: holdoff model events {hev:?}");
        for p in hev.windows(2) {
            let d = (p[1] + (1 << 17) - p[0]) % (1 << 17);
            assert!(
                d > r.holdoff && d <= r.holdoff + period,
                "{name}: holdoff model spacing {d} {hev:?}"
            );
        }
        let sels = [3u8, 0, 1, 2];
        let whole = Window { mode: Mode::Pass, win_start: 0, win_len: depth as u16 };
        let mut v = Vec::<String>::new();
        v.extend(ops(&s, &[whole]));
        for (row, val) in [(0x35u8, r.hi), (0x36, r.lo), (0x32, r.slope), (0x3F, r.kind)] {
            assert!(
                v.iter().any(|l| *l == format!("W {row:02x} {val:04x}")),
                "{name}: truth.py reads row {row:#x}"
            );
        }
        let wait_clk = (per_seg + 1) * period + (segments - 1) * (r.holdoff + period);
        v.push(format!("D {}", (u64::from(wait_clk) * 8).div_ceil(1000) + 50));
        v.push(format!("R {:02x}", crate::regs::addr::SEG_COUNT));
        for k in sels {
            v.push(format!("W {:02x} {k:04x}", crate::regs::addr::SEG_SEL));
            for i in 0..3u8 {
                v.push(format!("R {:02x}", crate::regs::addr::SEG_TIME_LO + i));
            }
            v.extend(take(&s, &whole));
        }
        (name, v)
    };
    let fast = Setup { tb: 3, ..base };
    let q = |kind, shorter, time: u8, band, holdoff| TrigQual {
        kind,
        shorter,
        time,
        band,
        holdoff,
        ..TrigQual::EDGE
    };
    // time / holdoff indices (acq::trig_time_ns): 6 = 2 us, 7 = 5 us; holdoff 11 = 50 us, 12 = 100 us, 13 = 200 us
    let tq_pulse = tq(
        "trig_pulse",
        Setup { slope: Slope::Falling, trig_qual: q(TrigKind::Pulse, false, 7, 0, 12), ..fast },
        3,
        false,
    );
    let tq_timeout = tq(
        "trig_timeout",
        Setup { trig_level_px: -40, trig_qual: q(TrigKind::Timeout, false, 6, 0, 13), ..fast },
        3,
        false,
    );
    let tq_runt =
        tq("trig_runt", Setup { trig_qual: q(TrigKind::Runt, false, 0, 0, 11), ..single }, 2, true);
    let tq_slope = tq(
        "trig_slope",
        Setup { trig_level_px: -20, trig_qual: q(TrigKind::Slope, true, 7, 2, 12), ..fast },
        3,
        false,
    );
    let tq_window_l = tq(
        "trig_window",
        Setup { slope: Slope::Falling, trig_qual: q(TrigKind::Window, false, 0, 1, 12), ..fast },
        3,
        false,
    );
    // process-cut (truth none_rows): the item-5 (a) NONE rows, each read or driven by the fpgamap
    // function the fw uses for it; the bus log of that function becomes the list ('w' = W, 'r' =
    // R). Lists 'row_*' (default ramp sh 11 unless a '# ramp' header says otherwise).
    let calls = |f: &mut dyn FnMut(&mut RegFile<(Answers, Otherwise)>)| -> Vec<String> {
        // events polls (events::EventCounts::poll) read the answer events::DEFINED (every defined
        // bit may be set), so the generated clear write covers each bit the FPGA
        // could have set: the next poll sees only events of the steps in between. A taken record is
        // the one of row_take_short: from ring element 0, its trigger element 16384, stopped 53 ms
        // = 26500 elements of 2 us after its start
        let answers = [
            (EVENTS, crate::events::DEFINED),
            (TAKE_LEN, 26500),
            (TAKE_START, 0),
            (TAKE_REF, regs::take_ref::TAKE_TRIGGERED | 16384),
        ];
        let mut b = RegFile::with((Answers::new(&answers), Otherwise(0)));
        f(&mut b);
        b.log()
            .iter()
            .map(
                |&(op, r, x)| {
                    if op == 'w' { format!("W {r:02x} {x:04x}") } else { format!("R {r:02x}") }
                },
            )
            .collect()
    };
    let poll = |b: &mut RegFile<(Answers, Otherwise)>| {
        crate::events::EventCounts::new().poll(b, &crate::readout::ReadOut::new());
    };
    // row_status_events: STATUS 0x0E [1] done_any / [2] trig_wait (window::ready reads the whole word), events 0x0F
    // [0] record done (poll 1 after the take), [3] fifo underrun (poll 2 = none before, poll 3 after one pop past the
    // release)
    let mut se = ops(&base, &[disp(&base)]);
    se.extend(calls(&mut |b| {
        crate::window::ready(b);
        poll(b);
        poll(b);
        b.pop(crate::regs::RECORD_FIFO);
        poll(b);
    }));
    // row_trig_mean: trig_mean 0x3D/0x3E (Acquire::read_trig_means) after two mean periods (2^22
    // clocks = 33.6 ms each, trigger mean_bits) and trig_wait (Acquire::read_trig_state)
    let mut tm = ops(&base, &[]);
    tm.push("D 80000".into());
    tm.extend(calls(&mut |b| {
        let mut a = crate::acquire::Acquire::new();
        a.read_trig_means(b);
        a.read_trig_state(b);
    }));
    // row_cmd_force ('# ramp on 0': flat input, no edge): Normal at tb 3; STATUS before the force
    // (no record; trig_wait = 1 inside the power-up timeout, trigger trig_wait), the shadow run's
    // one take (window::take, scope-core take.rs: taken before the record it reads),
    // acquire::force_trigger (0x30), STATUS after (done_any), then the pops of that pending take
    // ('P'). A run-mode take answers only a record DONE after it (the record contract, NEXT: a take
    // after the forced record waits for a second trigger, none on a flat input)
    let normal = Setup { sweep: Sweep::Normal, ..single };
    let mut cf = ops(&normal, &[]);
    cf.push("D 2000".into());
    cf.extend(calls(&mut |b| {
        crate::window::ready(b);
        window::write(b, &disp(&normal), normal.place());
        crate::window::take(b, &mut test_claim(Scan));
        crate::acquire::force_trigger(b);
    }));
    cf.push("D 2000".into());
    cf.extend(calls(&mut |b| {
        crate::window::ready(b);
    }));
    cf.push(format!("P {}", words(&normal, &disp(&normal))));
    // row_ref_ptr: refwave::upload of slot 3 (span_ptr lane 6, 300 words: the port wraps to lane 3,
    // no overrun), events poll; then a span_ptr beyond the lane (lane 6 column 300, the register
    // map event [4] stream overrun) and a poll
    let rp = calls(&mut |b| {
        crate::refwave::upload(b, 0, 3, (0..300u16).map(|i| i << 8 | (255 - i % 256)));
        poll(b);
        b.set_ptr(crate::regs::SPAN_PTR, 6 << 9 | 300);
        poll(b);
    });
    // row_span3 (truth SPAN3EVENT; the LCD-pin checks of this list moved to the ui_* lists): one
    // word per lane at column 150 via span_ptr {lane [11:9], column [8:0]} + span_data {top,
    // bottom}, cmd_span_swap, wait for a frame start, an events read, span_ptr lane 7 (an absent
    // lane = stream overrun) and a second read
    let span3 = {
        use crate::regs::addr;
        let word = |top: i8, bottom: i8| u16::from(top as u8) << 8 | u16::from(bottom as u8);
        let mut v: Vec<String> = Vec::new();
        for (lane, top, bottom) in [(0u16, 60i8, 50i8), (1, 30, 10), (2, 40, 20)] {
            v.push(format!("W {:02x} {:04x}", addr::SPAN_PTR, lane << 9 | 150));
            v.push(format!("W {:02x} {:04x}", addr::SPAN_DATA, word(top, bottom)));
        }
        v.extend([
            format!("W {:02x} 0001", addr::CMD_SPAN_SWAP),
            "D 17000".into(),
            format!("R {:02x}", addr::EVENTS),
            format!("W {:02x} {:04x}", addr::SPAN_PTR, 7u16 << 9),
            "D 5".into(),
            format!("R {:02x}", addr::EVENTS),
        ]);
        v
    };
    // row_stats: stats_regs snap + read of both channels (fw measure path) on the DUAL ramp, from
    // the second counter window (302-369 ms) after the first edge levels (7 ticks = 235 ms from
    // power-up): the levels load in the middle of a rise of this ramp (code 0), which is not
    // counted, so the first window holds one event less
    let mut st = ops(&base, &[]);
    st.push("D 400000".into());
    st.extend(calls(&mut |b| {
        crate::stats_regs::snap_stats(b);
        crate::stats_regs::read_stats(b, 0);
        crate::stats_regs::read_stats(b, 1);
    }));
    // row_take_short (process-cut, truth TAKESHORT; the register map 0x14 stop_req, 0x5C
    // take_start, 0x5D take_ref): K32 DUAL deep record at tb 18 (500 kSa/s: pre / post 16384 /
    // 16383 elements = 32.8 ms each, the ramp sh 11 crosses the level once per 4.2 ms) stopped by
    // start::stop 53 ms after the start's arm, i.e. after its trigger (<= 32.8 + 4.2 ms) and about
    // half-way through its post part: the recorder ends it as DONE as far as written. The fw's held
    // screen read-out: window::take, start::screen_part (TAKE_REF 0x5D, TAKE_LEN 0x5A, TAKE_START
    // 0x5C) inside the claim, then the pops ('P'). Then start::resume and the next (complete)
    // record the same way: PRE + 1 + POST elements.
    let cut = Setup { depth: Depth::K32, tb: 18, ..base };
    assert!(cut.acq().deep() && !cut.roll(), "a non-roll deep record");
    let held = crate::acquire::RecordView { stopped: true, gen: 0, gain: [1024; 2] };
    let mut ts = ops(&cut, &[]);
    ts.push("D 53000".into());
    let stop_ops = calls(&mut |b| crate::start::stop(b, &cut));
    assert_eq!(
        stop_ops[0],
        format!("W {:02x} 0001", crate::regs::addr::STOP_REQ),
        "deep: STOP_REQ 1 first (start::stop)"
    );
    ts.extend(stop_ops);
    ts.push("D 100".into());
    let cut_take = |b: &mut RegFile<(Answers, Otherwise)>| {
        window::write(b, &disp(&cut), cut.place());
        crate::window::take(b, &mut test_claim(Scan));
    };
    ts.extend(calls(&mut |b| cut_take(b)));
    ts.push("D 2000".into());
    ts.extend(calls(&mut |b| {
        assert!(
            crate::start::screen_part(b, &cut, &held, &mut cut.place()).is_some(),
            "stopped after its trigger"
        );
    }));
    ts.push(format!("P {}", words(&cut, &disp(&cut))));
    ts.extend(calls(&mut |b| {
        crate::start::resume(b);
        cut_take(b);
    }));
    ts.push("D 100000".into());
    ts.extend(calls(&mut |b| {
        assert!(
            crate::start::screen_part(
                b,
                &cut,
                &crate::acquire::RecordView::RUNNING,
                &mut cut.place()
            )
            .is_some()
        );
    }));
    ts.push(format!("P {}", words(&cut, &disp(&cut))));
    let cut_reads: Vec<&String> = ts.iter().filter(|l| l.starts_with("R ")).collect();
    assert_eq!(
        cut_reads,
        ["R 5d", "R 5a", "R 5c", "R 5d", "R 5a", "R 5c"],
        "TAKE_REF, TAKE_LEN, TAKE_START per record"
    );
    // process-cut gen rows (truth gen_rows GENTABLE / GENBURST / GENMANUAL): the arbitrary-wave
    // file upload (gen::Upload start / sample / finish, the files::arb path) of an 8-level
    // staircase (level j = 1000 + 2000 j on table samples 1024 j .. 1024 j + 1023: each level step
    // is a clean jump, so the DAC plays exact plateaus; point 0 = the lowest level, distinct from
    // every other one and from the mid code), played at 125 MHz / 128 (phase step 2^33 exactly, 128
    // DAC clocks per cycle, 16 per level). 'S n gap_ns' = n DAC samples (replay probe1) every
    // gap_ns.
    let gcal = crate::gen::GenCal::parse(table).unwrap();
    let g = crate::gen::Gen {
        shape: crate::gen::Shape::File(1),
        f_uhz: 976_562_500_000,
        ampl_mv: 2000,
        ..crate::gen::Gen::default()
    };
    assert_eq!(crate::gen::phase_step(g.f_uhz), 1 << 33, "128 DAC clocks per cycle");
    let level = |i: usize| 1000 + 2000 * (i / 1024) as u16;
    let upload = || {
        let mut v = calls(&mut |b| {
            let mut u = crate::gen::Upload::new();
            u.start(b);
            for i in 0..crate::gen::TABLE_LEN {
                u.sample(b, i, level(i));
            }
            u.finish(b, &gcal, &g, true, &mut crate::gen::Applied::default());
        });
        v.push("D 2".into()); // us: the settings applied and the phase restarted
        v
    };
    // row_gen_table: plain playback (gen_mode power-up 0), 2.4 cycles at every DAC clock
    let mut gtab = upload();
    gtab.push("S 300 8".into());
    // row_gen_burst: gen::mod_hw Burst, count 3, period 5 us = 625 DAC clocks (> burst_min_clocks
    // 385): 3 cycles (384 clocks) from phase 0 then idle at the point-0 level, repeating every 625
    // clocks (the first about one period after the gen_mode write); sampled from 2 us after it for
    // 20.8 us = 3 complete bursts
    let mut m_auto = crate::gen_settings::GenMod::new();
    (m_auto.mode, m_auto.count) = (crate::gen_settings::ModMode::Burst, 3);
    m_auto.set_burst_period_us(5, g.f_uhz);
    assert_eq!(crate::gen::burst_min_clocks(3, g.f_uhz), 385);
    let mut gb = upload();
    gb.extend(calls(&mut |b| {
        assert_eq!(
            crate::gen::mod_hw(b, Some(&g), &m_auto, &mut crate::gen::Applied::default()),
            crate::gen::GEN_MODE_BURST
        );
    }));
    gb.push("D 2".into()); // us: the burst rows applied, the gate idle before the first sample
    gb.push("S 2600 8".into());
    // row_gen_manual: the same with the manual start (gen_mode [1]): no burst in 6.4 us (> one period: no automatic
    // start), then two gen::mod_trigger burst commands (one burst each, nothing more within 8 us)
    m_auto.set_manual(true);
    let m_man = m_auto;
    let mut gm = upload();
    gm.extend(calls(&mut |b| {
        assert_eq!(crate::gen::mod_hw(b, Some(&g), &m_man, &mut crate::gen::Applied::default()), 3);
    }));
    gm.push("D 2".into());
    gm.push("S 800 8".into());
    gm.extend(calls(&mut |b| assert!(crate::gen::mod_trigger(b, &m_man))));
    gm.push("S 1000 8".into());
    gm.extend(calls(&mut |b| assert!(crate::gen::mod_trigger(b, &m_man))));
    gm.push("S 1000 8".into());
    // (truth ser_rows SERHIT / SERMISS): the serial trigger through the chip. The generator plays
    // an arbitrary-wave table (the files::arb upload path, gen::Upload as row_gen_*) holding UART
    // frames (8N1, 115200 baud = the fastest menu baud, LSB first, idle high) laid on a bit grid of
    // the trigger's bit period T: one table cycle = `bits` bit cells (P = bits x T DAC clocks, 8192
    // / bits table samples per cell). 'A loop' (replay, cosim_top.v adc_loop) feeds the DAC back to
    // both ADC inputs, so CH1 carries the frames. Trigger = Normal, CH1, serial type with the
    // decode menu's UART rows: ser_uart = the fw's own start() path (one-byte rows); ser_uart2 =
    // the two-byte rows (trigger_rows: N 20, UART pair, K 1) written in place of the one-byte rows
    // of the same start(). Hit lists: K4 DUAL, a PASS window over the whole record, one take (it
    // completes only on a trigger); the table holds near-miss frames before the matching one in
    // every cycle. Miss lists: the same setup on a table without the matching message: STATUS after
    // >= 3 table cycles (no record done), then the row_cmd_force sequence (take, force, STATUS,
    // pops) proves the record ran and shows the frames it saw. Headers: '# ser uart period T frame
    // F want b1 [b2]', '# ser stim m1 m2 ..' (messages of the table, bytes joined by '+').
    use crate::decode_menu::{self as dm, DecodeItem};
    use crate::serial_rows::{SerialValue, bit_period, serial_rows, trigger_rows};
    let uart = DecodeItem::Baud.put(dm::with_protocol(dm::DEFAULT, dm::Protocol::Uart), 7);
    assert_eq!(dm::baud(uart), 115_200);
    let t_bit = bit_period(115_200);
    // one 8N1 frame as bit levels (start 0, data LSB first, stop 1)
    let frame = |b: u8| (0..10).map(move |k| k == 9 || (k > 0 && b >> (k - 1) & 1 != 0));
    // table cycle of `bits` cells: idle `lead` cells, then each message (bytes `gap` idle cells apart), `sep` idle cells
    // between messages, idle to the end
    let layout = |msgs: &[&[u8]], lead: usize, gap: usize, sep: usize, bits: usize| -> Vec<bool> {
        let mut v = vec![true; lead];
        for (j, m) in msgs.iter().enumerate() {
            for (i, &b) in m.iter().enumerate() {
                if i > 0 {
                    v.extend(std::iter::repeat_n(true, gap));
                }
                v.extend(frame(b));
            }
            if j + 1 < msgs.len() {
                v.extend(std::iter::repeat_n(true, sep));
            }
        }
        assert!(v.len() + 4 <= bits, "layout {} cells > {bits}", v.len());
        v.resize(bits, true);
        v
    };
    // table levels (14-bit table samples around the 8192 mid code, FPGA gen_stage)
    // and the generator setting: f = 125 MHz / (bits x T) (the table cycle), amplitude 2000 mV as
    // row_gen_*
    let (lo, hi) = (1000u16, 15383u16);
    let ser_gen = |bits: usize| crate::gen::Gen {
        shape: crate::gen::Shape::File(1),
        f_uhz: 125_000_000_000_000 / (bits as u64 * u64::from(t_bit)),
        ampl_mv: 2000,
        ..crate::gen::Gen::default()
    };
    let ser_upload = |cells: &[bool]| {
        let n = cells.len();
        let g = ser_gen(n);
        let mut v = calls(&mut |b| {
            let mut u = crate::gen::Upload::new();
            u.start(b);
            for i in 0..crate::gen::TABLE_LEN {
                u.sample(b, i, if cells[i * n / crate::gen::TABLE_LEN] { hi } else { lo });
            }
            u.finish(b, &gcal, &g, true, &mut crate::gen::Applied::default());
        });
        // the looped ADC codes of the two levels (two's complement (DAC code >> 6) - 128, cosim_top.v adc_loop: the
        // offset-binary DAC code with its MSB inverted) straddle 0 by far
        let row = |r: u8| {
            v.iter().rev().find_map(|l| {
                l.strip_prefix(&format!("W {r:02x} ")).map(|x| u16::from_str_radix(x, 16).unwrap())
            })
        };
        // gain 0x88; digital offset 0x8F gen_offset (14-bit signed, power-up 0 when the upload does not write it)
        let (gain, off) = (
            i64::from(row(crate::regs::addr::GEN_GAIN).unwrap()),
            (i64::from(row(0x8F).unwrap_or(0)) << 50) >> 50,
        );
        let adc = |w: u16| {
            (((((i64::from(w) - 8192) * gain) >> 16) + 8192 + off).clamp(0, 16383) >> 6) as i32
                - 128
        };
        assert!(
            adc(lo) < -40 && adc(hi) > 40,
            "looped ADC levels {} / {} (gain {gain}, offset {off})",
            adc(lo),
            adc(hi)
        );
        v.push("D 2".into()); // us: the settings applied, as row_gen_*
        v.push("A loop".into());
        v
    };
    let ser_setup = |tb: u8| {
        let q = TrigQual { kind: TrigKind::Serial, ..TrigQual::EDGE }
            .with_serial(crate::serial_rows::SerialValue { id: 0xA7, ..Default::default() }, uart);
        Setup { tb, depth: Depth::K4, sweep: Sweep::Normal, trig_qual: q, ..base }
    };
    // tb: the fastest one with >= 4 samples per bit cell whose pre-trigger part holds more than one table cycle (the
    // matching message and the near-miss ones before it lie in the take)
    let ser_tb = |bits: usize| -> u8 {
        (0..TIMEBASES as u8)
            .filter(|&tb| {
                let a = ser_setup(tb).acq();
                let spc = a.rate_milli_sps() as f64 / 125e9;
                Fmt::of(&a) == Fmt::Dual
                    && spc * f64::from(t_bit) >= 4.0
                    && f64::from(a.trig_sample()) > 1.1 * (bits as f64 * f64::from(t_bit)) * spc
            })
            .min_by_key(|&tb| std::cmp::Reverse(ser_setup(tb).acq().rate_milli_sps()))
            .expect("a SER time base")
    };
    let ser = |name: &'static str,
               two: Option<u8>,
               msgs: &[&[u8]],
               hit: bool|
     -> (&'static str, Vec<String>) {
        let bits = if two.is_some() { 128 } else { 64 };
        let cells = if two.is_some() {
            layout(msgs, 12, 2, 12, bits)
        } else {
            layout(msgs, 12, 0, 6, bits)
        };
        let s = ser_setup(ser_tb(bits));
        let a = s.acq();
        let depth = a.depth.samples() as u16;
        let mut st = Rec::default();
        start(&mut st, &cal, &s);
        let mut w = st.writes();
        let v1 = serial_rows(uart, 0xA7);
        assert_eq!((v1.period, v1.rising, v1.source_ch2), (t_bit, false, false));
        let at = w
            .iter()
            .position(|x| x.0 == crate::regs::addr::SER_PATTERN_0)
            .expect("serial rows in start()");
        assert_eq!(
            (w[at + 8].0, w[at + 9].0),
            (crate::regs::addr::SER_CFG, crate::regs::addr::TRIG_TYPE)
        );
        if let Some(b2) = two {
            // the two-byte rows in place of the one-byte rows (the type word follows them in TrigRegs::write)
            let r =
                trigger_rows(uart, SerialValue { id: 0xA7, ext: false, data: Some(b2), rw: None });
            assert_eq!((r.samples(), r.period, r.rising, r.source_ch2), (20, t_bit, false, false));
            let mut rv = Rec::default();
            crate::acq::write_serial(&mut rv, &r);
            w.splice(at..at + 9, rv.writes());
        }
        let whole = Window { mode: Mode::Pass, win_start: 0, win_len: depth };
        let want = match two {
            Some(b2) => format!("a7 {b2:02x}"),
            None => "a7".into(),
        };
        let stim: Vec<String> = msgs
            .iter()
            .map(|m| m.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join("+"))
            .collect();
        let mut v = vec![
            format!("# ser uart period {t_bit} frame 10 want {want}"),
            format!("# ser stim {}", stim.join(" ")),
        ];
        v.extend(ser_upload(&cells));
        v.extend(w.iter().map(|(r, x)| format!("W {r:02x} {x:04x}")));
        v.extend(rows(&s, &whole));
        let us = |samples: f64| (samples * 1e9 / a.rate_milli_sps() as f64).ceil() as u64 + 1;
        if hit {
            v.push(format!("T {}", words(&s, &whole)));
        } else {
            // pre-trigger fill + 3 table cycles; then the force and the post-trigger fill
            v.push(format!(
                "D {}",
                us(f64::from(a.trig_sample()))
                    + (3 * bits as u64 * u64::from(t_bit) * 8).div_ceil(1000)
            ));
            v.extend(calls(&mut |b| {
                crate::window::ready(b);
                crate::window::take(b, &mut test_claim(Scan));
                crate::acquire::force_trigger(b);
            }));
            // the record ends depth - trig_sample samples after its trigger; margin 64 samples (scales with the time
            // base) for the elements still on their way to the store
            v.push(format!("D {}", us(f64::from(a.depth.samples() as i32 - a.trig_sample() + 64))));
            v.extend(calls(&mut |b| {
                crate::window::ready(b);
            }));
            v.push(format!("P {}", words(&s, &whole)));
        }
        (name, v)
    };
    // near misses: a6 = bit 0 (the first data sample) off, 27 = bit 7 (the last data sample) off, 26 = both;
    // ser_uart2 (pair a7 5a): a7 + 11 = byte 1 matches, byte 2 not; a6 + 5a = byte 2 matches, byte 1 not; a7 + 5a = the
    // pair (hit); the miss list ends on a7 + 5b = byte 2 one bit off
    let ser_uart = ser("ser_uart", None, &[&[0xA6], &[0x27], &[0xA7]], true);
    let ser_uart_miss = ser("ser_uart_miss", None, &[&[0xA6], &[0x27], &[0x26]], false);
    let ser_uart2 =
        ser("ser_uart2", Some(0x5A), &[&[0xA7, 0x11], &[0xA6, 0x5A], &[0xA7, 0x5A]], true);
    let ser_uart2_miss =
        ser("ser_uart2_miss", Some(0x5A), &[&[0xA7, 0x11], &[0xA6, 0x5A], &[0xA7, 0x5B]], false);
    // Functions no other list switches on (the expected values: docs/32 section 2, docs/33 section 2.2, docs/46 rows
    // 0x23, 0x48, 0x87).
    // acq_hires / acq_lowpass (truth HIRES / LOWPASS): K4 DUAL raw record windows on '# ramp sh 0' (one code per clock,
    // the sawtooth wraps every 256 clocks), so the mean of the last 2^k clocks and the two boxcars differ from the plain
    // sample in every code. HiRes: an odd interval of 2^4 clocks or more (the elements walk over all ramp phases).
    // Low-pass k 4: reload 0, falling edge = the smeared wrap: trigger and record both see the filtered samples.
    let acq_list = |s: Setup, want: &str| -> Vec<String> {
        let t = s.acq().trig_sample();
        let pass = Window { mode: Mode::Pass, win_start: t - 500, win_len: 1000 };
        let v = ops(&s, &[pass, pass]);
        assert!(
            v.iter().any(|l| l == want),
            "{want}: {:?}",
            v.iter().filter(|l| l.starts_with("W 23")).collect::<Vec<_>>()
        );
        v
    };
    let dual_tb = |s: Setup, fits: &dyn Fn(u32) -> bool| -> Setup {
        (0..TIMEBASES as u8)
            .map(|tb| Setup { tb, ..s })
            .find(|s| {
                Fmt::of(&s.acq()) == Fmt::Dual && !s.roll() && fits(s.acq().regs().sample_div)
            })
            .expect("a DUAL time base")
    };
    let hires = dual_tb(
        Setup { mode: crate::start::AcqMode::HiRes, sweep: Sweep::Normal, ..k4(base) },
        &|i| i % 2 == 1 && (16..256).contains(&i),
    );
    let k_hires = hires.acq().regs().sample_div.ilog2();
    let acq_hires = acq_list(hires, &format!("W 23 {:04x}", k_hires << 1));
    let mut lp = k4(falling);
    lp.set_lp(4);
    let acq_lowpass = acq_list(dual_tb(lp, &|i| i <= 1), "W 23 0080");
    // row_gen_noise (truth GENNOISE): plain playback of the staircase with noise level 6 (gen::mod_hw, mode Off): the
    // noise of +-255 codes stays inside half a level step
    let mut m_noise = crate::gen_settings::GenMod::new();
    m_noise.set_noise(6);
    let mut gn = upload();
    gn.extend(calls(&mut |b| {
        assert_eq!(
            crate::gen::mod_hw(b, Some(&g), &m_noise, &mut crate::gen::Applied::default()),
            6 << 2
        );
    }));
    gn.push("D 2".into());
    gn.push("S 2560 8".into());
    // ser_can / ser_i2c / ser_spi (truth SERBUS): the frames in the generator table, 'A loop'. One looped DAC feeds both
    // ADC inputs, so I2C / SPI carry two lines on three levels: low = both lines 0, mid = the clock line 1, top = both 1.
    // The clock line's two level rows are therefore written 80 codes below the data line's (the firmware writes the same
    // level to both); every other row is the firmware's own start(). Data line = CH2, clock = CH1 (menu default).
    // Each table cycle holds two near misses, then the wanted message. Headers: '# ser bus B cell T want ..', T = clocks
    // per table cell; '# ser stim ..' = the messages of the table.
    #[derive(Clone, Copy, PartialEq)]
    enum L {
        Low,
        Mid,
        Top,
    }
    let bus = |name: &'static str,
               proto: &str,
               opts: dm::DecodeOptions,
               v: SerialValue,
               want: &str,
               stim: &str,
               cell: u32,
               cells: Vec<L>,
               cfg: u16|
     -> (&'static str, Vec<String>) {
        let n = cells.len();
        assert!(n.is_power_of_two() && n <= 256, "{name}: {n} cells");
        let two_lines = proto != "can";
        let qual = TrigQual { kind: TrigKind::Serial, ..TrigQual::EDGE }.with_serial(v, opts);
        let level = if two_lines { 40 } else { 0 };
        let set = |tb: u8| {
            let s = Setup { tb, trig_qual: qual, sweep: Sweep::Normal, ..k4(base) };
            Setup { trig_level_px: level - s.ch[usize::from(two_lines)].pos, ..s }
        };
        let s = (0..TIMEBASES as u8)
            .map(set)
            .filter(|s| {
                let a = s.acq();
                let spc = a.rate_milli_sps() as f64 / 125e9;
                Fmt::of(&a) == Fmt::Dual
                    && spc * f64::from(cell) >= 4.0
                    && f64::from(a.trig_sample()) > 1.1 * f64::from(n as u32 * cell) * spc
            })
            .max_by_key(|s| s.acq().rate_milli_sps())
            .unwrap_or_else(|| panic!("{name}: no time base"));
        let mut st = Rec::default();
        start(&mut st, &cal, &s);
        let mut w = st.writes();
        assert!(w.contains(&(crate::regs::addr::SER_CFG, cfg)), "{name}: ser_cfg");
        if two_lines {
            for (r, x) in w.iter_mut().filter(|(r, _)| [0x35, 0x36].contains(r)) {
                assert_eq!(*x, if *r == 0x35 { 40 } else { 28 }, "{name}: level row {r:#x}");
                *x = (*x as i16 - 80) as u16;
            }
        }
        let g = crate::gen::Gen { f_uhz: 125_000_000_000_000 / (n as u64 * u64::from(cell)), ..g };
        let mut v = vec![
            format!("# ser bus {proto} cell {cell} want {want}"),
            format!("# ser stim {stim}"),
        ];
        v.extend(calls(&mut |b| {
            let mut u = crate::gen::Upload::new();
            u.start(b);
            for i in 0..crate::gen::TABLE_LEN {
                u.sample(
                    b,
                    i,
                    match cells[i * n / crate::gen::TABLE_LEN] {
                        L::Low => lo,
                        L::Mid => 8192,
                        L::Top => hi,
                    },
                );
            }
            u.finish(b, &gcal, &g, true, &mut crate::gen::Applied::default());
        }));
        v.extend(["D 2".to_string(), "A loop".to_string()]);
        v.extend(w.iter().map(|(r, x)| format!("W {r:02x} {x:04x}")));
        v.extend(take(
            &s,
            &Window { mode: Mode::Pass, win_start: 0, win_len: s.acq().depth.samples() as u16 },
        ));
        (name, v)
    };
    let bits = |x: u32, n: u32| (0..n).rev().map(move |k| x >> k & 1 != 0);
    // CAN 2.0A data frame, 1 byte, 1 Mbit/s, CAN_H levels (dominant 0 = top): the ID 41f and the RTR .. DLC field each hold
    // a stuff bit
    let can_frame = |id: u32, byte: u32| -> Vec<L> {
        let mut f: Vec<bool> = vec![false];
        f.extend(bits(id, 11).chain(bits(1, 7)).chain(bits(byte, 8)));
        let crc = f.iter().fold(0u32, |c, &b| {
            (c << 1 ^ if (c >> 14 & 1 != 0) != b { 0x4599 } else { 0 }) & 0x7FFF
        });
        f.extend(bits(crc, 15));
        let (mut out, mut run) = (Vec::<bool>::new(), 0);
        for b in f {
            run = if out.last() == Some(&b) { run + 1 } else { 1 };
            out.push(b);
            if run == 5 {
                out.push(!b);
                run = 1;
            }
        }
        out.extend([true, false, true]); // CRC delimiter, ACK, ACK delimiter
        out.extend([true; 7]); // end of frame
        out.iter().map(|&b| if b { L::Low } else { L::Top }).collect()
    };
    let table = |msgs: Vec<Vec<L>>, idle: L, gap: usize, n: usize| -> Vec<L> {
        let mut v = Vec::new();
        for m in msgs {
            v.extend(vec![idle; gap]);
            v.extend(m);
        }
        assert!(v.len() + 4 <= n, "{} of {n} cells", v.len());
        v.resize(n, idle);
        v
    };
    let proto = |p| dm::with_protocol(dm::DEFAULT, p);
    let can = (0..8)
        .map(|k| DecodeItem::Baud.put(proto(dm::Protocol::Can), k))
        .find(|&o| dm::can_bit_rate(o) == 1_000_000)
        .expect("1 Mbit/s");
    let ser_can = bus(
        "ser_can",
        "can",
        can,
        SerialValue { id: 0x41F, data: Some(0x55), ..Default::default() },
        "41f 55",
        "41e+55 41f+54 41f+55",
        bit_period(1_000_000),
        table(
            vec![can_frame(0x41E, 0x55), can_frame(0x41F, 0x54), can_frame(0x41F, 0x55)],
            L::Low,
            10,
            256,
        ),
        0x201A,
    );
    // one bit = clock 0, then clock 1 with the data bit
    let bit = |b: bool| [L::Low, if b { L::Top } else { L::Mid }];
    let i2c_frame = |bytes: [u32; 2]| -> Vec<L> {
        let mut v = vec![L::Mid]; // START: data falls, the clock stays 1
        for b in bytes {
            v.extend(bits(b, 8).chain([false]).flat_map(bit)); // MSB first, ACK 0
        }
        v.extend([L::Low, L::Mid]); // STOP: the data line rises (to the idle top) with the clock 1
        v
    };
    let ser_i2c = bus(
        "ser_i2c",
        "i2c",
        proto(dm::Protocol::I2c),
        SerialValue { id: 0x53, ext: false, data: Some(0x5A), rw: Some(false) },
        "a6 5a",
        "a4+5a a6+5b a6+5a",
        128,
        table([[0xA4, 0x5A], [0xA6, 0x5B], [0xA6, 0x5A]].map(i2c_frame).into(), L::Top, 12, 256),
        0x0050,
    );
    let ser_spi = bus(
        "ser_spi",
        "spi",
        proto(dm::Protocol::Spi),
        SerialValue { id: 0xA7, ..Default::default() },
        "a7",
        "a6 27 a7",
        128,
        table(
            [0xA6, 0x27, 0xA7].map(|b| bits(b, 8).flat_map(bit).collect()).into(),
            L::Low,
            14,
            128,
        ),
        0x1087,
    );
    vec![
        ("acq_hires", acq_hires),
        ("acq_lowpass", acq_lowpass),
        ("row_gen_noise", gn),
        ser_can,
        ser_i2c,
        ser_spi,
        ("boot", ops(&base, &[disp(&base), disp(&base)])),
        ("single", ops(&single, &[disp(&single), disp(&single)])),
        ("zip", ops(&zip, &[disp(&zip), disp(&zip)])),
        ("peak", ops(&peak, &[disp(&peak), disp(&peak)])),
        ("deep", ops(&deep, &[disp(&deep), disp(&deep)])),
        ("hpos", ops(&hpos, &[disp(&hpos), disp(&hpos)])),
        ("record", ops(&base, &[rec_w, rec_w])),
        // stimulus-truth TRIG row for tb 3: same writes as single, replayed on a fast ramp (header below)
        ("single_fast", ops(&single, &[disp(&single), disp(&single)])),
        // SINGLE lane time base (measure-live check): raw record window, fast ramp, ADC b = ramp + 0x40 (header below)
        ("record_single", ops(&single, &[rec_w, rec_w])),
        // whole SINGLE record (depth 4000): record start and trigger region in one take (record_single TRIG 41-element
        // take offset)
        ("record_single_full", ops(&single, &[rec_full, rec_full])),
        ("k2_noarm", k2),
        ("roll", rl),
        ("deep32", d32),
        ("deep64", d64),
        centre("centre_dual_zip", k4(falling), Fmt::Dual, "zip", Hp::Centre, None),
        centre("centre_dual_pass", k4(falling), Fmt::Dual, "pass", Hp::Centre, None),
        centre("centre_dual_interp", k4(falling), Fmt::Dual, "interp", Hp::Centre, None),
        centre("centre_single_zip", k4(falling_ch1), Fmt::Single, "zip", Hp::Centre, None),
        centre("centre_single_pass", k4(falling_ch1), Fmt::Single, "pass", Hp::Centre, None),
        centre("centre_single_interp", k4(falling_ch1), Fmt::Single, "interp", Hp::Centre, None),
        centre(
            "centre_k32_zip",
            Setup { depth: Depth::K32, ..falling },
            Fmt::Dual,
            "zip",
            Hp::Centre,
            None,
        ),
        centre(
            "centre_k64_zip",
            Setup { depth: Depth::K64, ..falling_ch1 },
            Fmt::Single,
            "zip",
            Hp::Centre,
            None,
        ),
        centre("centre_hpos", k4(falling), Fmt::Dual, "zip", Hp::Div2, None),
        // The recorder at the POST minimum / maximum (truth TRIGPOS, TAKELEN, CENTRE target header)
        centre("centre_hpos_min", k4(falling), Fmt::Dual, "zip", Hp::PostMin, Some(13)),
        centre("centre_hpos_max", k4(falling), Fmt::Dual, "zip", Hp::PostMax, Some(13)),
        //  (truth CENTRE / TRIGPOS, PEAK tolerance 2 samples): falling, Normal, K4, 500 us/div PEAK
        centre(
            "centre_peak_zip",
            Setup { mode: crate::start::AcqMode::Peak, ..k4(falling) },
            Fmt::Peak,
            "zip",
            Hp::Centre,
            Some(15),
        ),
        //  (truth SEG rows): K4 DUAL 8 segments (hold takes of segments 7, 0, 5, re-window in
        //  segment 5) and
        // K4 SINGLE 4 segments (hold takes of 3, 1, 0)
        seg_dual,
        seg_single,
        // item-5 (truth TQPOS / TQHOLD): pulse width, timeout, runt, slope, window, each with a
        // holdoff
        tq_pulse,
        tq_timeout,
        tq_runt,
        tq_slope,
        tq_window_l,
        // process-cut (truth none_rows)
        ("row_status_events", se),
        ("row_trig_mean", tm),
        ("row_cmd_force", cf),
        ("row_ref_ptr", rp),
        ("row_span3", span3),
        ("row_stats", st),
        ("row_take_short", ts),
        ("row_gen_table", gtab),
        ("row_gen_burst", gb),
        ("row_gen_manual", gm),
        // (truth LANE): the same SINGLE edge on pair sample 0 / 1 (lane_single above)
        lane_single("lane_single_s0"),
        lane_single("lane_single_s1"),
        // (truth ser_rows SERHIT / SERMISS): UART frames from the generator, looped to the ADC
        ser_uart,
        ser_uart_miss,
        ser_uart2,
        ser_uart2_miss,
    ]
}

/// The PEAK lists come from the fw's own start (Setup peak): PEAK row, reload 2 x 250 - 1, and
/// centre_peak_zip's display window starts half its 3000-sample span before the trigger (win_offset -1500), the
/// PASS take 500 samples before it.
#[test]
fn v3stim_peak_lists() {
    let all = v3stim_scenarios(crate::test_record::TABLE);
    let list = |n: &str| {
        all.iter().find(|(name, _)| *name == n).unwrap_or_else(|| panic!("{n}")).1.clone()
    };
    let has = |v: &[String], l: &str| v.iter().any(|x| x == l);
    for name in ["peak", "centre_peak_zip"] {
        let v = list(name);
        assert!(
            has(&v, "W 23 0001") && has(&v, "W 20 01f3") && has(&v, "W 21 0000"),
            "{name}: {v:?}"
        );
        assert_eq!(v.iter().filter(|l| l.starts_with("W 23 ")).count(), 1, "{name}: one acq group");
    }
    let c = list("centre_peak_zip");
    assert!(c[0].starts_with("# centre mode zip ratio 10 win_len 600 tb 15"), "{}", c[0]);
    assert!(has(&c, "W 50 fa24"), "{c:?}");
    assert!(has(&c, "W 50 fe0c"), "PASS take from trig_sample - 500");
}

/// Every take of the lists brings the three rows of its own window, and pops the words the window
/// has (the FPGA copies the rows at the take; win_words).
#[test]
fn v3stim_takes_bring_their_window() {
    let mut takes = 0;
    for (name, ops) in v3stim_scenarios(crate::test_record::TABLE) {
        let mut rows = [None; 3];
        for l in ops.iter() {
            if let Some((r, x)) = l.strip_prefix("W ").and_then(|w| w.split_once(' ')) {
                if let Some(k) = ["51", "50", "52"].iter().position(|a| *a == r) {
                    rows[k] = u16::from_str_radix(x, 16).ok();
                }
            } else if let Some(n) = l.strip_prefix("T ").or(l.strip_prefix("P ")) {
                assert!(rows.iter().all(Option::is_some), "{name}: {l} without its window");
                assert_eq!(rows[2], n.parse().ok(), "{name}: {l}");
                rows = [None; 3];
                takes += 1;
            }
        }
    }
    assert!(takes > 50, "{takes}");
}

#[recorded::recorded("testdata/TABLE.BIN")]
#[test]
fn v3stim_lists() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fpga/verify/v3stim");
    let write = std::env::var_os("V3STIM_WRITE").is_some();
    for (name, ops) in v3stim_scenarios(&crate::test_record::device_table()) {
        // replay stimulus directive: the cosim ramp shift (default sh 11 = ~4.2 ms period; sh 3 =
        // 16 us)
        let ramp = match name {
            "single_fast" => "# ramp sh 3\n",
            "record_single" | "record_single_full" => "# ramp sh 3\n# ramp bofs 64\n",
            // item-5 trigger-type lists (v3stim_scenarios tq): sh as tq's argument
            "trig_runt" => "# ramp sh 2\n# ramp binv 1\n",
            n if n.starts_with("trig_") => "# ramp sh 3\n",
            // process-cut flat input (no trigger edge), only the force completes the record
            "row_cmd_force" => "# ramp on 0\n",
            // One code per core clock; s1 b = a + 1 = the merged stream one sample earlier
            "lane_single_s0" | "acq_hires" | "acq_lowpass" => "# ramp sh 0\n",
            "lane_single_s1" => "# ramp sh 0\n# ramp bofs 1\n",
            _ => "",
        };
        let text = format!(
            "# v3stim {name} (v3 map, fpgamap tests.rs v3stim_scenarios; V3STIM_WRITE=1 rewrites)\n{ramp}{}\n",
            ops.join("\n")
        );
        let path = dir.join(format!("v3/{name}.lst"));
        if write {
            std::fs::write(&path, &text).unwrap();
        } else {
            assert_eq!(
                std::fs::read_to_string(&path).unwrap_or_default(),
                text,
                "{name}.lst stale: V3STIM_WRITE=1"
            );
        }
    }
}

/// Roll display loop = take / pops / release per pass with the fw's own step writes
/// (take::write_step); 5 passes (measure on) write CMD_TAKE and CMD_RELEASE once each per pass
/// (one record per run), CMD_REWINDOW for every further FIFO read, and never CMD_ARM (ARM only in start / resume).
#[test]
fn roll_display_passes_never_arm() {
    use crate::start::{Setup, display_window};
    use crate::take::{self, Config, Plan, Step};
    let roll = Setup { tb: crate::acq::ROLL_FROM_TB, ..Setup::default() };
    let acq = roll.acq();
    assert!(roll.roll());
    let mut bus = Rec::default();
    let mut takes = 0;
    for _ in 0..5 {
        let cfg = Config {
            display: display_window(&roll, &crate::acquire::RecordView::RUNNING),
            depth: acq.depth.samples(),
            ch_on: acq.ch_on,
            measure: true,
            measure_math: false,
            fft: None,
            defer_compute: false,
            arena_busy: false,
            decode: None,
            meas_age: None,
        };
        let mut p = Plan::new(cfg).unwrap();
        for _ in 0..10_000 {
            let s = p.current();
            if s == Step::Done {
                break;
            }
            takes += u32::from(matches!(s, Step::Take { .. }));
            take::write_step(
                s,
                &mut bus,
                roll.place(),
                &mut crate::readout::test_claim(crate::readout::Holder::Console),
            );
            p.done();
        }
        assert_eq!(p.current(), Step::Done);
    }
    let count = |r: u8| bus.writes().iter().filter(|w| w.0 == r).count() as u32;
    assert!(takes > 5, "measure on: more than one FIFO read per pass");
    assert_eq!(
        (
            count(crate::regs::addr::CMD_ARM),
            count(crate::regs::addr::CMD_TAKE),
            count(crate::regs::addr::CMD_RELEASE),
            count(crate::regs::addr::CMD_REWINDOW)
        ),
        (0, 5, 5, takes - 5)
    );
}

///  (unit NORMAL, one Force -> 'READY timeout', no measure): one shadow run (measure on, CH2
/// only, 4K) with exactly one record finishing after its first step (the Force while the display take waits) reaches
/// Done with one CMD_TAKE and one CMD_RELEASE. The old plan (a CMD_TAKE + CMD_RELEASE per read) waited at the measure
/// take's READY for a second record.
#[test]
fn one_record_feeds_the_whole_run() {
    // Points: the display window and the measurement's 4000. DUAL: the ZIP window of 600 points, a FIFO word per point.
    // 5 ns/div is SINGLE, two points in a word: the 30 points of the INTERP source, `screen_read_interp_takes_the_source`.
    whole_run(start::Setup::default().tb, false, 600 + 4000);
    whole_run(0, true, (30 + 4000) / 2);
}

fn whole_run(tb: u8, single: bool, words: u32) {
    use crate::start::{Setup, display_window};
    use crate::take::{self, Config, Plan, Step};
    let mut s = Setup { tb, depth: acq::Depth::K4, ..Setup::default() };
    s.ch[0].on = false;
    s.ch[1].on = true;
    let a = s.acq();
    assert!(!s.roll() && a.ch_on == [false, true], "{a:?}");
    let cfg = Config {
        display: display_window(&s, &crate::acquire::RecordView::RUNNING),
        depth: a.depth.samples(),
        ch_on: a.ch_on,
        measure: true,
        fft: None,
        measure_math: false,
        defer_compute: false,
        arena_busy: false,
        decode: None,
        meas_age: None,
    };
    let mut p = Plan::new(cfg).unwrap();
    // the FPGA host take in run mode: CMD_TAKE gets READY only once a record finishes after it
    let mut f = RegFile::with(Take::running());
    let (mut steps, mut polls, mut reads) = (0, 0, 0);
    while p.current() != Step::Done && steps < 10_000 {
        match p.current() {
            Step::WaitReady => {
                if !window::ready(&mut f) {
                    polls += 1;
                    assert!(
                        polls < 1000,
                        "read {reads}: READY never came (CMD_TAKE x {})",
                        f.writes_to(crate::regs::addr::CMD_TAKE)
                    );
                    continue;
                }
            }
            Step::Pop { count, .. } => window::pop_points(&mut f, s.place().single, count, |_| ()),
            st @ Step::Take { .. } => {
                take::write_step(
                    st,
                    &mut f,
                    s.place(),
                    &mut crate::readout::test_claim(crate::readout::Holder::Console),
                );
                reads += 1;
            }
            st => take::write_step(
                st,
                &mut f,
                s.place(),
                &mut crate::readout::test_claim(crate::readout::Holder::Console),
            ),
        }
        if steps == 0 {
            f.finish(step_record(&a)); // the one Force: its record finishes while the first take waits
        }
        steps += 1;
        p.done();
    }
    assert_eq!(p.current(), Step::Done);
    let count = |r: u8| f.writes_to(r);
    assert!(reads >= 2, "display + measure reads");
    assert_eq!((s.place().single, f.pops), (single, words));
    assert_eq!(
        (
            count(crate::regs::addr::CMD_TAKE),
            count(crate::regs::addr::CMD_RELEASE),
            count(crate::regs::addr::CMD_REWINDOW),
            count(crate::regs::addr::CMD_ARM)
        ),
        (1, 1, reads - 1, 0)
    );
    assert!(!f.host.owned());
}

///  (b27_trig log: NORMAL idle, 'failed' +1 every 3 s, last 'READY timeout'): with no record (no
/// trigger event) the run's CMD_TAKE never gets READY; in Normal that deadline is 'waiting', in Auto / Single a
/// failure; a deadline at a re-window's READY (a claimed record) is a failure in every sweep.
#[test]
fn normal_wait_without_trigger_is_waiting() {
    use crate::start::{Setup, display_window};
    use crate::take::{self, Config, Plan, Step};
    let mut s = Setup { depth: acq::Depth::K4, sweep: Sweep::Normal, ..Setup::default() };
    s.ch[0].on = true;
    s.ch[1].on = true;
    let a = s.acq();
    let cfg = Config {
        display: display_window(&s, &crate::acquire::RecordView::RUNNING),
        depth: a.depth.samples(),
        ch_on: a.ch_on,
        measure: true,
        fft: None,
        measure_math: false,
        defer_compute: false,
        arena_busy: false,
        decode: None,
        meas_age: None,
    };
    // no record: the first WaitReady never gets READY (the fw deadline ends the run here)
    let mut p = Plan::new(cfg).unwrap();
    let mut f = RegFile::with(Take::running());
    assert!(!p.ready_timeout_waits(Sweep::Normal), "Take step");
    take::write_step(
        p.current(),
        &mut f,
        s.place(),
        &mut crate::readout::test_claim(crate::readout::Holder::Console),
    );
    p.done();
    assert_eq!(p.current(), Step::WaitReady);
    for _ in 0..100 {
        assert!(!window::ready(&mut f));
    }
    assert_eq!(
        [Sweep::Normal, Sweep::Auto, Sweep::Single].map(|w| p.ready_timeout_waits(w)),
        [true, false, false]
    );
    p.abort();
    assert!(!p.ready_timeout_waits(Sweep::Normal), "aborted: Release next");
    // every plan shape: 'waits' exactly at the WaitReady right after the CMD_TAKE (the position test in take.rs);
    // every later WaitReady follows a re-window of the claimed record: a deadline there fails, Normal too
    use crate::take::{FftSize, FftTake};
    use crate::window::{Mode, Window};
    let interp = Window { mode: Mode::Interp(10), win_start: 2000 - 8 - 1, win_len: 300 };
    let mut plans = 0;
    for display in [cfg.display, interp] {
        for (depth, fft) in [
            (4096, None),
            (8192, Some(FftSize::K8)),
            (16384, Some(FftSize::K16)),
            (16384, Some(FftSize::K8)),
        ] {
            for (ch_on, measure, defer, busy, src2) in [
                ([true, true], true, false, false, true),
                ([false, true], true, true, false, true),
                ([true, false], false, true, true, false),
                ([true, true], true, false, true, false),
            ] {
                let fft =
                    fft.map(|size| FftTake { size, source: crate::take::FftSource::channel(src2) });
                let c = Config {
                    display,
                    depth,
                    ch_on,
                    measure,
                    measure_math: false,
                    fft,
                    defer_compute: defer,
                    arena_busy: busy,
                    decode: None,
                    meas_age: None,
                };
                let Ok(mut p) = Plan::new(c) else { continue };
                plans += 1;
                let (mut prev, mut waits, mut steps) = (Step::Done, 0, 0);
                while p.current() != Step::Done && steps < 100_000 {
                    let first_wait = p.current() == Step::WaitReady
                        && matches!(prev, Step::Take { rewindow: false, .. });
                    assert_eq!(
                        p.ready_timeout_waits(Sweep::Normal),
                        first_wait,
                        "{c:?} step {steps} {:?}",
                        p.current()
                    );
                    assert!(
                        !p.ready_timeout_waits(Sweep::Auto)
                            && !p.ready_timeout_waits(Sweep::Single)
                    );
                    waits += u32::from(p.current() == Step::WaitReady);
                    (prev, steps) = (p.current(), steps + 1);
                    p.done();
                }
                assert_eq!(p.current(), Step::Done);
                assert!(waits >= 1, "{c:?}");
            }
        }
    }
    assert!(plans >= 20, "{plans}");
}

/// A finished record of `acq`: PRE elements, the trigger element (lane 0), POST elements, written
/// across the end of its ring. Code -50 before the trigger sample, +50 from it; CH2 of a DUAL
/// record the opposite. No other byte of the ring is written (`Record::FILL`, above 0): a window
/// that begins before the record shows a rising edge there.
fn step_record(acq: &acq::Acq) -> Record {
    let regs = acq.regs();
    let fmt = if regs.single() { Fmt::Single } else { Fmt::Dual };
    let trigger = regs.pre as usize * fmt.per_elem();
    let samples = (regs.pre as usize + 1 + regs.post as usize) * fmt.per_elem();
    let step: Vec<i8> = (0..samples).map(|s| if s >= trigger { 50 } else { -50 }).collect();
    let opposite: Vec<i8> = step.iter().map(|c| -c).collect();
    let ch2: &[i8] = if regs.single() { &[] } else { &opposite };
    let n = regs.ring_log2();
    Record::new(fmt, n, Record::capacity(fmt, n) - 5, [&step, ch2], Some((regs.pre as usize, 0)))
}

/// A stopped scope with one `step_record` of `acq`.
fn step_fpga(acq: &acq::Acq) -> RegFile<Take> {
    RegFile::with(Take::held(
        vec![step_record(acq)],
        regs::status::STOPPED | regs::status::DONE_ANY,
    ))
}

/// The screen read-out of channel `ch` of the step record of `setup`, as screen_wait::ScreenWait does it: the 600 codes, the
/// FPGA model after it.
fn screen_read(setup: &start::Setup, ch: usize) -> (Vec<i8>, RegFile<Take>) {
    let run = acquire::RecordView::RUNNING;
    let mut f = step_fpga(&setup.acq());
    let mut claim = crate::readout::test_claim(crate::readout::Holder::Console);
    assert!(start::screen_take(&mut f, setup, &run, &mut claim));
    assert!(window::ready(&mut f));
    let part = start::screen_part(&mut f, setup, &run, &mut setup.place())
        .expect("the record has its trigger");
    let mut got = Vec::new();
    start::screen_readout(
        &mut f,
        setup,
        &run,
        part,
        ch,
        |n| assert_eq!(n, window::SCREEN_POINTS),
        |c| got.push(c),
    );
    (got, f)
}

/// First point above the step's middle (code > 0).
fn rising(codes: &[i8]) -> usize {
    codes.iter().position(|&c| c > 0).expect("a rising crossing")
}

fn setup_5ns(ch2: bool) -> start::Setup {
    let mut s = start::Setup { tb: 0, depth: acq::Depth::K4, ..Default::default() };
    s.ch[0].on = true;
    s.ch[1].on = ch2;
    s
}

/// Unit check at 5 ns/div (INTERP): the screen read-out puts the trigger step at the centre: CH1 only
/// (250 MSa/s, 40 points per sample) crossing in (280, 320], both (125 MSa/s, 80 points per sample) in (240, 320]. The
/// old read-out took the INTERP window's WIN_LEN raw samples (300 samples over 600 points: the step at point 16 / 8).
#[test]
fn screen_read_interp_step_at_the_centre() {
    for (ch2, lo, hi) in [(false, 280, 320), (true, 240, 320)] {
        let (codes, _) = screen_read(&setup_5ns(ch2), 0);
        assert_eq!(codes.len(), 600);
        let x = rising(&codes);
        assert!(lo < x && x <= hi, "ch2 {ch2}: crossing at point {x}");
        assert!(codes[x..].iter().all(|&c| c > 0), "ch2 {ch2}: one rising edge only");
    }
    // CH2 of the same words: the opposite step
    let [ch1, ch2] = [0, 1].map(|ch| screen_read(&setup_5ns(true), ch).0);
    assert!(
        ch2.iter().position(|&c| c < 0).is_some_and(|x| x.abs_diff(rising(&ch1)) <= 1),
        "{ch2:?}"
    );
}

/// Unit check: the INTERP read-out takes the PASS source of its window: 3 samples of the interpolation filter and
/// trig_align::SPARE (4) before the window's first sample. The screen is 60 ns: CH1 only 15 samples of 4 ns, both 7.5 of
/// 8 ns; with the 7 filter samples and 2 SPARE that is 30 samples = 15 words (SINGLE) and 23 words (DUAL). Three window
/// rows, the take, the pops, the release: nothing is written back.
#[test]
fn screen_read_interp_takes_the_source() {
    for (ch2, words) in [(false, 15u16), (true, 23)] {
        let s = setup_5ns(ch2);
        let display = start::display_window(&s, &crate::acquire::RecordView::RUNNING);
        assert!(display.interp_source().is_some(), "5 ns/div is INTERP");
        let (_, f) = screen_read(&s, 0);
        assert_eq!(f.pops, u32::from(words), "ch2 {ch2}");
        // the trigger is in the middle of the screen: half of 15 (7.5) samples before it is the window's first
        let first = (display.win_start - s.acq().trig_sample()) as i16;
        assert!(
            if ch2 { (-4..=-3).contains(&first) } else { (-8..=-7).contains(&first) },
            "ch2 {ch2}: {first}"
        );
        assert_eq!(
            f.writes(),
            [
                (ZIP_M1, 0),
                (WIN_OFFSET, (first - 3 - 4) as u16),
                (WIN_WORDS, words),
                (CMD_TAKE, 1),
                (CMD_RELEASE, 1)
            ]
        );
        // ZIP: the display window itself
        let z = start::Setup { tb: 15, ..s };
        let (_, f) = screen_read(&z, 0);
        let writes: Vec<u8> = f.writes().iter().map(|w| w.0).collect();
        assert_eq!(writes, [ZIP_M1, WIN_OFFSET, WIN_WORDS, CMD_TAKE, CMD_RELEASE]);
    }
}

/// Unit check: for every acquisition (timebase x depth x channels) at h-pos 0 the step at the trigger sample
/// crosses within one sample (in points, at least 2) of screen point 300.
#[test]
fn screen_read_step_at_the_centre_everywhere() {
    for tb in 0..acq::TIMEBASES as u8 {
        for depth in acq::Depth::ALL {
            for ch_on in [[true, true], [true, false], [false, true]] {
                let a = acq::Acq {
                    tb,
                    depth,
                    ch_on,
                    mode: acq::AcqMode::Sample,
                    split: 0,
                    seg_choice: 0,
                    lp: 0,
                };
                let display = window::Window::of(&a);
                let at = window::Place::of(&a, false);
                let mut f = step_fpga(&a);
                assert!(window::screen_take(
                    &mut f,
                    &window::take_window(&display),
                    at,
                    false,
                    &mut crate::readout::test_claim(crate::readout::Holder::Console)
                ));
                assert!(window::ready(&mut f));
                let mut codes = Vec::new();
                window::screen_points_cut(
                    &mut f,
                    0,
                    at.single,
                    &display,
                    (0, depth.samples()),
                    window::SCREEN_POINTS,
                    0,
                    0,
                    |c| codes.push(c),
                );
                let tol = (600.0 / display.span_samples()).max(2.0);
                let x = rising(&codes) as f64;
                assert!(
                    (x - 300.0).abs() <= tol,
                    "{a:?} {display:?}: crossing at {x}, tolerance {tol}"
                );
            }
        }
    }
}

mod phase_choice;

/// `TablePreview` keeps 150 columns of the table (the first sample at or after c x TABLE_LEN / 150, >> 6),
/// the slot only once done, and clear drops both.
#[test]
fn table_preview_keeps_columns_and_slot() {
    use crate::gen::{FULL, PREVIEW_COLS, TABLE_LEN, TablePreview};
    let mut t = TablePreview::new();
    assert_eq!(t.slot(), 0);
    for i in 0..TABLE_LEN {
        t.sample(i, (i % 16384) as u16);
    }
    assert_eq!(t.slot(), 0, "samples alone are no loaded table");
    t.done(5);
    assert_eq!(t.slot(), 5);
    for c in 0..PREVIEW_COLS {
        let i = (c * TABLE_LEN).div_ceil(PREVIEW_COLS);
        assert_eq!(u16::from(t.col(c)), ((i % 16384) as u16) >> 6, "column {c} = sample {i}");
    }
    let mut full = TablePreview::new();
    for i in 0..TABLE_LEN {
        full.sample(i, FULL);
    }
    assert_eq!(full.col(PREVIEW_COLS - 1), 255);
    t.clear();
    assert_eq!((t.slot(), t.col(10)), (0, 0));
}

// ---- UI frame lists (fpga/verify/v3stim/v3/ui_*.lst + <list>_<n>.rgb565 expected frames)
// ----------------------- The fw's own display functions (glass::display::write_palette /
// upload_all / upload_band, spans::FrameUpload::pass, glass::shot_stream::capture) run on a
// recording bus that writes the replay list text; the expected frame of every `L` capture =
// glass::compose::Layers::row over the overlay words the bus holds (overlay_ptr model: The register
// map row 0x03, the stream wraps 19199 -> 0). truth UIFRAME / UISHOT judge the replayed LCD pins /
// read-back against these files. The frame itself is a screen-like test pattern (the ui crate
// depends on fpgamap, so the product main screen is not reachable from here): all 13 palette codes
// in a status strip, a menu strip, a boxed block, two cursor lines, the rest key.
mod ui_lists {
    use crate::Bus;
    use crate::glass::{
        self, BAND_BYTES, BAND_ROWS, BandFrame, FRAME_WORDS, HEIGHT, WIDTH, compose, display,
        shot_stream,
    };
    use crate::regs::addr;
    use crate::spans::{EMPTY, FrameUpload, SPAN_COLS, Span};
    use std::cell::RefCell;
    use std::rc::Rc;

    /// Longest simulated settle before the first window (fw SETTLE_MS = 100 ms; the RTL holds the
    /// composite within one LCD frame, tb_chip.v 'shot ready within one LCD frame'): ops stay
    /// within the wall-time bound of a test run.
    const SETTLE_US_MAX: u32 = 40_000;
    type Log = Rc<RefCell<Vec<String>>>;

    /// The recording bus: writes -> `W rr vvvv`, the first 0x64 read after a 0x60 strobe -> `Q`, consecutive 0x63 pops -> `N`.
    struct UiBus {
        log: Log,
        words: Vec<u16>,
        ptr: usize,
        pops: usize,
        ready_reads: u32,
    }

    impl UiBus {
        fn new(log: Log) -> Self {
            UiBus { log, words: vec![0; FRAME_WORDS], ptr: 0, pops: 0, ready_reads: 0 }
        }
        fn flush_pops(&mut self) {
            if self.pops > 0 {
                self.log.borrow_mut().push(format!("N {:02x} {}", addr::SHOT_FIFO, self.pops));
                self.pops = 0;
            }
        }
    }

    impl Bus for UiBus {
        fn write_raw(&mut self, reg: u8, value: u16) {
            self.flush_pops();
            match reg {
                addr::OVERLAY_PTR => self.ptr = value as usize,
                addr::OVERLAY_DATA => {
                    assert!(self.ptr < FRAME_WORDS, "overlay_ptr past the stream");
                    self.words[self.ptr] = value;
                    self.ptr = (self.ptr + 1) % FRAME_WORDS;
                }
                addr::SHOT_STROBE => self.ready_reads = 0,
                _ => {}
            }
            self.log.borrow_mut().push(format!("W {reg:02x} {value:04x}"));
        }
        fn read_raw(&mut self, reg: u8) -> u16 {
            if reg == addr::SHOT_FIFO {
                self.pops += 1;
                return 0;
            }
            self.flush_pops();
            if reg == addr::SHOT_READY {
                // the fw loop: a 0 first (the stale done gone), then ready; the replay polls once for the ready
                self.ready_reads += 1;
                if self.ready_reads == 1 {
                    self.log.borrow_mut().push(format!(
                        "Q {:02x} ffff {}",
                        addr::SHOT_READY,
                        glass::readback::READY_TIMEOUT_US
                    ));
                    return 0;
                }
                return 1;
            }
            0
        }
    }

    /// One band of the test frame (the fw's `BandFrame` seam; `ui::Frame` is the product implementation).
    struct TestFrame {
        bytes: [u8; BAND_BYTES],
        band: usize,
    }

    impl BandFrame for TestFrame {
        fn begin(&mut self, band: usize) {
            self.band = band;
            self.bytes.fill(0);
        }
        fn band(&self) -> usize {
            self.band
        }
        fn words(&self) -> impl Iterator<Item = u16> + '_ {
            self.bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes([b[0], b[1]]))
        }
        fn code(&self, x: usize, y: usize) -> u8 {
            let p = (y - self.band * BAND_ROWS) * WIDTH + x;
            (self.bytes[p / 2] >> (4 * (p % 2))) & 0xF
        }
    }

    /// Overlay code of the test screen at (x, y); `alt` = the changed band of the second capture.
    fn pattern(x: usize, y: usize, alt: bool) -> u8 {
        if alt {
            return if (x + y) % 6 < 3 { 15 } else { 1 + (x / 40 % 2) as u8 };
        }
        let edge = |lo: usize, hi: usize, v: usize| v == lo || v == hi;
        if y < 16 {
            3 + ((x / 6 + y / 4) % 13) as u8 // status strip: every palette code
        } else if y >= 224 {
            if (x / 5 + y) % 3 == 0 { 1 } else { 2 } // menu strip
        } else if x >= 312 {
            1 + (y / 8 % 2) as u8 // side strip
        } else if (100..140).contains(&x) && (60..80).contains(&y) {
            if edge(100, 139, x) || edge(60, 79, y) { 1 } else { 2 } // boxed block
        } else if x == 200 && (19..=219).contains(&y) {
            glass::CODE_CH1 // cursor lines
        } else if y == 150 && (20..60).contains(&x) {
            glass::CODE_CH2
        } else {
            0
        }
    }

    fn draw(f: &mut TestFrame, alt: bool) {
        for y in f.band * BAND_ROWS..(f.band + 1) * BAND_ROWS {
            for x in 0..WIDTH {
                let (p, c) = ((y - f.band * BAND_ROWS) * WIDTH + x, pattern(x, y, alt));
                let b = &mut f.bytes[p / 2];
                *b = if p % 2 == 0 { (*b & 0xF0) | c } else { (*b & 0x0F) | c << 4 };
            }
        }
    }

    struct Sess {
        bus: UiBus,
        log: Log,
        frames: Vec<Vec<u16>>,
    }

    impl Sess {
        fn new() -> Self {
            let log: Log = Rc::new(RefCell::new(Vec::new()));
            Sess { bus: UiBus::new(log.clone()), log, frames: Vec::new() }
        }
        fn op(&self, s: impl Into<String>) {
            self.log.borrow_mut().push(s.into());
        }
        /// The palette, a settle, then the whole screen through `upload_all`.
        fn boot_screen(&mut self) {
            display::write_palette(&mut self.bus);
            self.op("D 200");
            let mut f = TestFrame { bytes: [0; BAND_BYTES], band: 0 };
            display::upload_all(&mut self.bus, &mut f, &mut |f| draw(f, false));
        }
        /// `L 198000` + the expected frame of the overlay words now held.
        fn capture(&mut self, layers: &compose::Layers) {
            self.op("L 198000");
            let mut out = Vec::with_capacity(WIDTH * HEIGHT);
            let mut row = [0u16; WIDTH];
            for y in 0..HEIGHT {
                let w = &self.bus.words;
                let code =
                    |x: usize| (w[(y * WIDTH + x) / 4] >> (4 * ((y * WIDTH + x) % 4)) & 0xF) as u8;
                layers.row(y, code, &mut row);
                out.extend_from_slice(&row);
            }
            self.frames.push(out);
        }
        fn finish(self) -> (Vec<String>, Vec<Vec<u16>>) {
            (self.log.borrow().clone(), self.frames)
        }
    }

    pub type UiList = (&'static str, Vec<String>, Vec<Vec<u16>>);

    pub fn lists() -> Vec<UiList> {
        let empty = [[EMPTY; SPAN_COLS]; 2];
        let bare = compose::Layers { spans: &empty, refs: compose::NO_REFS, lane2: None };
        // ui_full: palette + full overlay -> capture 0; one changed band (upload_band) and a write run across word 19199 -> 0
        // -> capture 1
        let mut s = Sess::new();
        s.boot_screen();
        s.op("D 17000");
        s.capture(&bare);
        let mut f = TestFrame { bytes: [0; BAND_BYTES], band: 5 };
        f.begin(5);
        draw(&mut f, true);
        display::upload_band(&mut s.bus, &f);
        s.bus.set_ptr(crate::regs::OVERLAY_PTR, (FRAME_WORDS - 4) as u16);
        for w in [0x2F1E, 0x3C4D, 0x5A6B, 0x7988, 0xA1B2, 0xC3D4, 0xE5F6, 0x0789u16] {
            s.bus.push(crate::regs::OVERLAY_DATA, w);
        }
        s.op("D 17000");
        s.capture(&bare);
        let (ops, frames) = s.finish();
        let full = ("ui_full", ops, frames);
        // ui_trace: the screen, then spans on lanes 0..2 over columns 25..299 (FrameUpload::pass = span_ptr, 902 span_data
        // words, cmd_span_swap) -> capture
        let mut s = Sess::new();
        s.boot_screen();
        let mut fu = FrameUpload::new();
        fu.start();
        {
            let (fr, l2) = fu.cur_with_lane2().expect("no frame owed");
            let sp = |base: i32, half: i32| Span {
                top: (base + half) as i8,
                bottom: (base - half) as i8,
            };
            for c in 25..SPAN_COLS {
                let c = c as i32;
                fr[0][c as usize] = sp((c * 3) % 90 - 45, 4);
                fr[1][c as usize] = sp((c * 5) % 120 - 60, 3);
                l2[c as usize] = sp(60 - (c * 2) % 100, 2);
            }
        }
        fu.finished(true);
        assert!(fu.pass(&mut s.bus, true).uploaded);
        s.op("D 17000");
        let layers = compose::Layers {
            spans: fu.shown(),
            refs: compose::NO_REFS,
            lane2: Some(fu.shown_lane2()),
        };
        s.capture(&layers);
        let (ops, frames) = s.finish();
        let trace = ("ui_trace", ops, frames);
        // ui_shot: the screen, then the fw's screenshot capture (settle, 40 windows of 1920 pixels)
        // and an LCD capture of the same picture; truth UISHOT compares the 76800 popped words with
        // the LCD pins
        struct Null;
        impl shot_stream::Port for Null {
            fn send(&mut self, _: &[u8]) -> bool {
                true
            }
            fn kick(&mut self) {}
        }
        let mut s = Sess::new();
        s.boot_screen();
        s.op("D 17000");
        let log = s.log.clone();
        let wait = move |us: u32| {
            if us >= 1000 {
                log.borrow_mut().push(format!("D {}", us.min(SETTLE_US_MAX)));
            }
        };
        shot_stream::capture(&mut s.bus, &wait, &mut Null).expect("capture");
        s.bus.flush_pops();
        s.capture(&bare);
        let (ops, frames) = s.finish();
        let shot = ("ui_shot", ops, frames);
        vec![full, trace, shot, boot_full(), xy()]
    }

    /// ui_xy (truth UIFRAME, XYDOTS): the screen, start() with the XY view on (K4 DUAL, one record longer than a ramp
    /// period), the empty span frame the fw shows in XY, two display frames, a capture. '# ramp bofs 64': CH2 = CH1 + 64
    /// codes, so exchanged axes show. The expected frame file holds the screen without the dots; truth.py adds them (docs/38
    /// section 1) from the list's own rows.
    fn xy() -> UiList {
        use crate::start::{Setup, start};
        let cal = crate::fe::Cal::parse(crate::test_record::TABLE).unwrap();
        let setup = (0..crate::acq::TIMEBASES as u8)
            .map(|tb| Setup { tb, xy: true, depth: crate::acq::Depth::K4, ..Setup::default() })
            .find(|s| {
                !s.acq().regs().interleave && (150..=2048).contains(&s.acq().regs().sample_div)
            })
            .expect("a record of more than one ramp period");
        let mut s = Sess::new();
        s.op("# ramp bofs 64");
        s.boot_screen();
        start(&mut s.bus, &cal, &setup);
        assert!(s.log.borrow().iter().any(|l| l == "W d0 0001"), "xy_on");
        let mut fu = FrameUpload::new();
        fu.start();
        fu.cur_with_lane2().expect("no frame owed");
        fu.finished(false);
        fu.pass(&mut s.bus, true);
        s.op("D 45000");
        let empty = [[EMPTY; SPAN_COLS]; 2];
        s.capture(&compose::Layers { spans: &empty, refs: compose::NO_REFS, lane2: None });
        let (ops, frames) = s.finish();
        ("ui_xy", ops, frames)
    }

    /// Capture phase the fw's boot scan ends on in the host harness (host_harness `Harness::boot_bare` log: the last two
    /// writes, 0xB0 = 0x0010, 0xB1 = 0x0001 = phase::apply(16); the host FPGA gives the scan no record). The replay has no scan:
    /// its phase scan would read the RTL's own records, which a fixed list cannot follow.
    const BOOT_PHASE: u8 = 16;
    /// Ramp, poll and image reads, ref layer, generator off, start rows, first redraw, one take, one span upload with
    /// swap, two LCD frames; then one take every `BOOT_TAKE_MS` up to `BOOT_END_MS` of simulated time.
    const BOOT_TAKE_MS: u32 = 20;
    const BOOT_END_MS: u32 = 500;
    /// Simulated time of the first take's READY wait (boot_full.log of the base replay: 6133.7 us, the pre-trigger fill included).
    const TAKE_READY_US: u32 = 6_134;
    /// The same for every later take (72.7 us: the memory kept filling during the wait before it).
    const NEXT_TAKE_READY_US: u32 = 73;

    /// (the list, simulated ms the ops add up to, the number of takes)
    pub fn boot_full_with_time() -> (UiList, u32, usize) {
        use crate::regs::{BUILD, FPGA_READY, IMAGE_ID, IMAGE_KIND, MAP_REV};
        use crate::start::{Setup, start};
        use crate::window::{self, Window};
        let cal = crate::fe::Cal::parse(crate::test_record::TABLE).unwrap(); // the host drive's record (D2 compares with its boot)
        let setup = Setup::default();
        let mut s = Sess::new();
        let mut us: u64 = 0;
        s.op("A ramp");
        // main.rs boot: boot_ready_wait (0x49), load_image (Loaded::read: 0x49, 0xBE, 0x04, 0x06, 0x05), ref_io.image_loaded
        // (scope_image = the same five reads, then refwave::clear), GenOff (scope_check reads, gen::stop + gen::off),
        // engine.start (Loaded::read once more)
        let image_reads = |s: &Sess| {
            for r in [FPGA_READY, IMAGE_ID, MAP_REV, BUILD, IMAGE_KIND] {
                s.op(format!("R {:02x}", r.addr()));
            }
        };
        s.op(format!("R {:02x}", FPGA_READY.addr()));
        image_reads(&s);
        image_reads(&s);
        crate::refwave::clear(&mut s.bus);
        image_reads(&s);
        crate::gen::stop(&mut s.bus);
        crate::gen::off(&mut s.bus, &cal.gen_off);
        image_reads(&s);
        start(&mut s.bus, &cal, &setup);
        crate::phase::apply(&mut s.bus, BOOT_PHASE);
        let disp = window::take_window(&Window::at(&setup.acq(), setup.h_pos_ps));
        let take = |s: &mut Sess| {
            window::write(&mut s.bus, &disp, setup.place());
            s.op(format!("T {}", disp.words(setup.place().single)));
        };
        // main_pass redraw: palette, settle, the whole screen
        s.boot_screen();
        us += 200;
        take(&mut s);
        us += u64::from(TAKE_READY_US);
        // the first shadow run's span upload and swap
        let mut fu = FrameUpload::new();
        fu.start();
        {
            let (fr, l2) = fu.cur_with_lane2().expect("no frame owed");
            let sp = |base: i32, half: i32| Span {
                top: (base + half) as i8,
                bottom: (base - half) as i8,
            };
            for c in 25..SPAN_COLS {
                let c = c as i32;
                fr[0][c as usize] = sp((c * 3) % 90 - 45, 4);
                fr[1][c as usize] = sp((c * 5) % 120 - 60, 3);
                l2[c as usize] = sp(60 - (c * 2) % 100, 2);
            }
        }
        fu.finished(true);
        assert!(fu.pass(&mut s.bus, true).uploaded);
        s.op("D 17000");
        us += 17_000;
        let layers = compose::Layers {
            spans: fu.shown(),
            refs: compose::NO_REFS,
            lane2: Some(fu.shown_lane2()),
        };
        s.capture(&layers);
        us += 198_000 * 154_084 / 1_000_000; // pixel clocks x 154.084 ns, in us (replay L)
        // the ramp runs on; one take every BOOT_TAKE_MS (window rows, take, release, then the rest of the period)
        let mut takes = 1;
        while us / 1000 + u64::from(BOOT_TAKE_MS) <= u64::from(BOOT_END_MS) {
            take(&mut s);
            s.op(format!("D {}", (BOOT_TAKE_MS * 1000 - NEXT_TAKE_READY_US).max(1000)));
            us += u64::from(BOOT_TAKE_MS) * 1000;
            takes += 1;
        }
        let (ops, frames) = s.finish();
        (("boot_full", ops, frames), (us / 1000) as u32, takes)
    }

    fn boot_full() -> UiList {
        boot_full_with_time().0
    }
}

/// The ui_* lists and their expected frames are checked in; a stale one fails, `V3STIM_WRITE=1` rewrites.
#[test]
fn v3stim_ui_lists() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fpga/verify/v3stim/v3");
    let write = std::env::var_os("V3STIM_WRITE").is_some();
    for (name, ops, frames) in ui_lists::lists() {
        let text = format!(
            "# v3stim {name} (v3 map, fpgamap tests.rs ui_lists; V3STIM_WRITE=1 rewrites)\n{}\n",
            ops.join("\n")
        );
        let mut files = vec![(format!("{name}.lst"), text.into_bytes())];
        for (n, fr) in frames.iter().enumerate() {
            // expected frames: RGB565 big-endian, row-major, 320 x 240
            files.push((
                format!("{name}_{n}.rgb565"),
                fr.iter().flat_map(|w| w.to_be_bytes()).collect(),
            ));
        }
        for (file, bytes) in files {
            let path = dir.join(&file);
            if write {
                std::fs::write(&path, &bytes).unwrap();
            } else {
                assert!(
                    std::fs::read(&path).unwrap_or_default() == bytes,
                    "{file} stale: V3STIM_WRITE=1"
                );
            }
        }
    }
}

/// boot_full.lst adds up to BOOT_END_MS of simulated time (the ops' own waits: D, the take's READY wait, the LCD capture) and
/// holds one take at the first redraw plus one every 20 ms after the first captured frame.
#[test]
fn boot_full_list_time_and_takes() {
    let (_, ms, takes) = ui_lists::boot_full_with_time();
    assert!((480..=500).contains(&ms), "boot_full: {ms} ms simulated");
    assert_eq!(takes, 23, "boot_full takes");
}

/// screen_wait::ScreenWait over the step record: the take claims the Screen buffer; no READY = still waiting; READY =
/// the codes of `screen_read` (claim held until `reply_done`), then NoRecord at once; the deadline, a new record
/// generation or no shown acquisition end with NoRecord (released, CMD_RELEASE); no setup or a busy arbiter = no take.
#[test]
fn screen_wait_ready_deadline_same_record() {
    let setup = setup_5ns(false);
    let (want, _) = screen_read(&setup, 0);
    let deadline = setup.acq().ready_deadline_ms();
    let run = crate::acquire::RecordView::RUNNING;
    let ro = crate::readout::ReadOut::new();
    let fpga = || RegFile::with(Take::running());
    let mut f = fpga();
    let mut w = crate::screen_wait::ScreenWait::new();
    w.start(&mut f, Some(&setup), run, 1000, 0, &ro);
    assert!(ro.is_held(crate::readout::Holder::Screen));
    assert_eq!(w.poll(&mut f, Some(&setup), run, 1001), None);
    f.finish(step_record(&setup.acq()));
    assert_eq!(w.poll(&mut f, Some(&setup), run, 1002), Some(Some(&want[..])));
    assert!(ro.is_held(crate::readout::Holder::Screen));
    w.reply_done();
    assert!(!ro.is_held(crate::readout::Holder::Screen));
    assert_eq!(w.poll(&mut f, Some(&setup), run, 1003), Some(None));
    // the deadline, a new record generation, no shown acquisition: NoRecord, released
    let regen = crate::acquire::RecordView { gen: 1, ..run };
    for (now, rec, at) in
        [(Some(&setup), run, deadline - 1), (Some(&setup), regen, 0), (None, run, 0)]
    {
        let mut f = fpga();
        w.start(&mut f, Some(&setup), run, 0, 0, &ro);
        if at > 0 {
            assert_eq!(w.poll(&mut f, now, rec, at), None);
        }
        assert_eq!(w.poll(&mut f, now, rec, at + 1), Some(None));
        assert!(!ro.is_held(crate::readout::Holder::Screen));
        assert_eq!(f.writes_to(CMD_RELEASE), 1);
    }
    // no setup, or the buffer held by another reader: nothing taken, NoRecord at once
    let mut f = fpga();
    let csv = ro.claim(crate::readout::Holder::Csv).expect("the arbiter is free");
    w.start(&mut f, Some(&setup), run, 0, 0, &ro);
    assert_eq!(w.poll(&mut f, Some(&setup), run, 1), Some(None));
    drop(csv);
    w.start(&mut f, None, run, 0, 0, &ro);
    assert_eq!(w.poll(&mut f, Some(&setup), run, 1), Some(None));
    assert_eq!(f.writes_to(CMD_TAKE), 0);
    assert!(!ro.is_held(crate::readout::Holder::Screen));
}
