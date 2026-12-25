//! The bus sequences of `scope_core::window` (the model and the pure parts are there; re-exported here).
use scope_core::window::*;

use crate::{Bus, regs};
use scope_core::readout::Claim;

// `take`, `ready`, `release` and `rewindow` do not read their claim. It is the proof that the
// caller holds the read-out, whose one take in the FPGA they act on.

/// One read-out record, cooperative (the main loop keeps serving keys, USB and the watchdog): `take`
/// once, `ready` polled once per pass up to the fw's deadline, then `screen_points_cut` (pops + release), or `release`
/// when READY did not come.
pub fn take<B: Bus>(bus: &mut B, _claim: &mut Claim<'_>) {
    bus.strobe_word(regs::CMD_TAKE, 1);
}

/// `take` unless no record can come: status stopped [0] with no DONE record (done_any [1] = 0) and
/// roll (0x13) off = a hold with nothing recorded: no CMD_TAKE, false (the caller answers 'no
/// record' at once, without the READY deadline). Every other case takes and returns true. `roll` =
/// the ROLL row the fw wrote.
pub fn take_record<B: Bus>(bus: &mut B, roll: bool, claim: &mut Claim<'_>) -> bool {
    let status = bus.read_row(regs::STATUS);
    if !roll && status & regs::status::STOPPED != 0 && status & regs::status::DONE_ANY == 0 {
        return false;
    }
    take(bus, claim);
    true
}

/// STATUS TAKE_READY: the claimed record is readable.
pub fn ready<B: Bus>(bus: &mut B, _claim: &Claim<'_>) -> bool {
    bus.read_row(regs::STATUS) & regs::status::TAKE_READY != 0
}

/// CMD_RELEASE: the record is read, the claim ends.
pub fn release<B: Bus>(bus: &mut B, _claim: &mut Claim<'_>) {
    bus.strobe_word(regs::CMD_RELEASE, 1);
}

/// Re-window (the register map 0x5B): the claimed record of the host take again, through the window
/// rows as now written (READY drops, then rises with the new window); no new take, so a run-mode
/// reader reads one record per claim (scope_core::take::Plan). Without a claim the FPGA does
/// nothing (READY never comes).
pub fn rewindow<B: Bus>(bus: &mut B, _claim: &mut Claim<'_>) {
    bus.strobe_word(regs::CMD_REWINDOW, 1);
}

/// Pops `count` points per lane of a READY take with single FIFO reads: `f` gets (CH1, CH2) of each point, in a SINGLE
/// record (`single`) the point of the one channel in both places. A FIFO word is {CH2, CH1}, in SINGLE two points of
/// the one channel, the low byte first; the high byte of the last word is dropped if `count` is odd.
#[inline(always)]
pub fn pop_points<B: Bus>(bus: &mut B, single: bool, count: u16, mut f: impl FnMut([i8; 2])) {
    if !single {
        for _ in 0..count {
            let [ch1, ch2] = bus.pop(regs::RECORD_FIFO).to_le_bytes();
            f([ch1 as i8, ch2 as i8]);
        }
        return;
    }
    for k in 0..count.div_ceil(2) {
        let [a, b] = bus.pop(regs::RECORD_FIFO).to_le_bytes();
        f([a as i8; 2]);
        if 2 * k + 1 < count {
            f([b as i8; 2]);
        }
    }
}

/// The pops [from, to) of the `count` source pops of `win` that are samples of the `record`
/// (`scope_core::start::Partial::samples`); the others are held copies (`pop_source`). Without a
/// sample of the record in the source all pops (as read, none shown). Also the bound of the ETS
/// bins' feed (`spans::display_lanes`): a held copy fills no bin.
#[inline(always)]
pub fn record_pops(win: &Window, record: Samples, count: u16) -> (i32, i32) {
    let (first, count_i) = (take_window(win).first(), i32::from(count));
    let from = (record.lo as i32 - first).clamp(0, count_i);
    let to = (record.hi as i32 - first).clamp(0, count_i);
    if from >= to { (0, count_i) } else { (from, to) }
}

/// `pop_points` of the PASS source of the INTERP window `win`, with the samples `record` of its record
/// (`scope_core::start::Partial::samples`): the points before the first sample of the record take
/// the value of that one, those after its last sample the value of the last. The ring holds an old
/// record there, and the 8 taps of an interpolated point, the search for the crossing and the ETS
/// bins reach up to 7 samples past the window, so also a whole record with its window at the end of
/// the pan range has such points. A held value and not no point: the points next to the border are
/// between samples of the record and are to be drawn; the masks
/// (`scope_core::start::Partial::mask`, `Window::screen_cut`) leave out the points outside the
/// record. Without any sample of the record in the source the points come as read (none is shown).
/// The one place of this rule: the display (spans) and the screen read-out (`window_points`).
#[inline(always)]
pub fn pop_source<B: Bus>(
    bus: &mut B,
    single: bool,
    win: &Window,
    record: Samples,
    count: u16,
    mut f: impl FnMut([i8; 2]),
) {
    let (from, to) = record_pops(win, record, count);
    let (mut k, mut held) = (0, [0; 2]);
    pop_points(bus, single, count, |v| {
        if k < to {
            held = v;
        }
        // the first sample of the record also gives the points before it
        let times = if k < from {
            0
        } else if k == from {
            from + 1
        } else {
            1
        };
        for _ in 0..times {
            f(held);
        }
        k += 1;
    });
}

/// The points of both lanes (`pop_points`) of window `win` from `count` pops per lane of a READY take of
/// `take_window(win)`, in order: PASS / ZIP = as read (ZIP: the (max, min) pairs), INTERP = the 8-tap MCU
/// interpolation of the PASS source (`pop_source` with the samples `record` of the record,
/// `scope_core::start::Partial::samples`; `interp::Shift`; the first win_len outputs after the
/// nominal skip). With count = take_pops(win) exactly win_len points. One implementation for the
/// display (spans) and the screen read-out (`screen_points_cut`); inlined into each caller (its own
/// section: the display's hot, the screen's cold).
#[inline(always)]
pub fn window_points<B: Bus>(
    bus: &mut B,
    single: bool,
    win: &Window,
    record: Samples,
    count: u16,
    mut f: impl FnMut([i8; 2]),
) {
    match win.interp_source() {
        None => pop_points(bus, single, count, f),
        Some((_, ratio)) => {
            let mut sh = scope_core::interp::Shift::<2>::with_skip(
                ratio,
                win.win_len,
                scope_core::trig_align::nominal_skip(win, ratio),
            );
            pop_source(bus, single, win, record, count, |v| sh.push(v, &mut f));
        }
    }
}

/// The taken, READY record of lane `ch` (a take of `take_window(display)`, see `screen_take`;
/// `single` = the record format, `Place`; `record` = the samples of the record,
/// `scope_core::start::Partial::samples`) as `points` screen points; the caller releases the
/// take. The window's win_len points
/// (`window_points`: INTERP = the MCU interpolation of the PASS source take, as the display draws
/// it) map to the `points` nearest-left: point k = window point k * win_len / points (a ZIP
/// window's (max, min) pairs stay in order).
/// The first `skip` points (`Window::screen_skip`: a running roll record's stale part) and the last
/// `tail` points (a cut deep record's points after its written part, `Window::screen_cut`) are
/// popped but not emitted: `emit` gets exactly `points - skip - tail` codes (skip + tail <=
/// points).
/// A code is a screen pixel (25 per division, 0 = the centre, the trace position included; as
/// csv.rs), i.e. one signed byte.
// Cold (SCPI read-out only): own section, kept out of the fast-flash hot patterns (see
// fw/memory.x).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn screen_points_cut<B: Bus>(
    bus: &mut B,
    ch: usize,
    single: bool,
    display: &Window,
    record: Samples,
    points: usize,
    skip: usize,
    tail: usize,
    mut emit: impl FnMut(i8),
) {
    let n = (display.win_len as usize).clamp(1, WIN_MAX as usize);
    let end = points.saturating_sub(tail);
    let (mut j, mut k) = (0usize, 0usize);
    window_points(bus, single, display, record, take_pops(display), |lanes| {
        // window point j emits the screen points that map to it
        while k < points && k * n / points == j {
            if k >= skip && k < end {
                emit(lanes[ch & 1]);
            }
            k += 1;
        }
        j += 1;
    });
    // a short take (cannot happen with take_pops) still answers `points` codes
    while k < points {
        if k >= skip && k < end {
            emit(0);
        }
        k += 1;
    }
}

/// Screen read-out take of the window `win` (`take_window` of the display window), placed `at`; `roll` as `take_record`.
/// False = no take (no record held).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn screen_take<B: Bus>(
    bus: &mut B,
    win: &Window,
    at: Place,
    roll: bool,
    claim: &mut Claim<'_>,
) -> bool {
    write(bus, win, at);
    take_record(bus, roll, claim)
}

/// The window rows for `win` placed `at`. The FPGA copies them at CMD_TAKE and CMD_REWINDOW and at no other time, so
/// every take and re-window writes its own window first and nothing has to be written back after it. The window is
/// written as it is: INTERP has no row, a read-out takes `take_window` of it.
pub fn write<B: Bus>(bus: &mut B, win: &Window, at: Place) {
    let [zip_m1, offset, words] = at.rows(win);
    bus.set(regs::ZIP_M1, zip_m1);
    bus.set(regs::WIN_OFFSET, offset);
    bus.set(regs::WIN_WORDS, words);
}

impl crate::WriteRegs for Render {
    fn write<B: Bus>(&self, bus: &mut B) {
        // no FPGA trace render in interface v3; its Y rows are the XY block rows 0xD0..0xD6,
        // COL_* / TRACE_STYLE have no register (the MCU draws; `vectors` stays a UI setting).
        let rows = [
            (regs::XY_OFF_CH1, regs::XY_SCALE_CH1, regs::XY_POS_CH1),
            (regs::XY_OFF_CH2, regs::XY_SCALE_CH2, regs::XY_POS_CH2),
        ];
        for (c, &(off, scale, pos)) in self.y.iter().zip(rows.iter()) {
            bus.set(off, c.off as u16);
            bus.set(scale, c.scale);
            bus.set(pos, c.pos as u16);
        }
        bus.set(regs::XY_ON, u16::from(self.xy));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WriteRegs;
    use fpga_model::{RegFile, Status};
    use regs::addr;

    #[test]
    fn write_order() {
        let mut b = RegFile::default();
        // The record contract: zip_m1 = ratio - 1, win_offset = first sample - trigger sample,
        // win_words = FIFO words
        write(&mut b, &Window::new(Mode::Zip(10), 1997, 600), Place { zero: 2000, fmt: Fmt::Dual });
        assert_eq!(
            b.writes(),
            vec![(addr::ZIP_M1, 9), (addr::WIN_OFFSET, 0xFFFD), (addr::WIN_WORDS, 600)]
        );
        // SINGLE: two points in a word
        let mut b = RegFile::default();
        write(&mut b, &Window::new(Mode::Pass, 2005, 301), Place { zero: 2000, fmt: Fmt::Single });
        assert_eq!(
            b.writes(),
            vec![(addr::ZIP_M1, 0), (addr::WIN_OFFSET, 5), (addr::WIN_WORDS, 151)]
        );
        // record takes read from the record start: measure / FFT / T1 read the record from its first element
        assert_eq!(scope_core::take::record_window(4000).first(), 0);
        let mut b = RegFile::default();
        Render::default().write(&mut b);
        // XY block rows: ch1 off/scale/pos, ch2, XY_ON last.
        assert_eq!(
            b.writes(),
            vec![
                (addr::XY_OFF_CH1, 0),
                (addr::XY_SCALE_CH1, 0x400),
                (addr::XY_POS_CH1, 0),
                (addr::XY_OFF_CH2, 0),
                (addr::XY_SCALE_CH2, 0x400),
                (addr::XY_POS_CH2, 0),
                (addr::XY_ON, 0)
            ]
        );
    }

    /// A screen take writes the window it is given, then takes; nothing is written back. The display window INTERP 4 has
    /// no row: its take window is the PASS source from start - 3 - SPARE (4), ceil(600 / 4) + 7 + 2 SPARE points
    /// (trig_align).
    #[test]
    fn screen_take_writes_its_own_window_once() {
        use regs::status::{DONE_ANY, STOPPED};
        let at = Place { zero: 2000, fmt: Fmt::Dual };
        let interp = Window::new(Mode::Interp(4), 2010, 600);
        let rows = |offset, words| {
            vec![(addr::ZIP_M1, 0), (addr::WIN_OFFSET, offset), (addr::WIN_WORDS, words)]
        };
        for (display, want) in [
            (interp, rows(3, 165)),
            (Window::new(Mode::Pass, interp.first(), interp.win_len), rows(10, 600)),
        ] {
            for (status, takes) in [(STOPPED, false), (STOPPED | DONE_ANY, true)] {
                let mut b = RegFile::with(Status::ready(status));
                let mut claim =
                    scope_core::readout::test_claim(scope_core::readout::Holder::Console);
                assert_eq!(
                    screen_take(&mut b, &take_window(&display), at, false, &mut claim),
                    takes
                );
                let mut want = want.clone();
                want.extend(takes.then_some((addr::CMD_TAKE, 1)));
                assert_eq!(b.writes(), want, "{display:?} {status:#x}");
            }
        }
    }

    /// A hold with no DONE record takes nothing (answer at once); a DONE record, a running acquisition
    /// or scan take as before.
    #[test]
    fn take_record_skips_a_hold_without_record() {
        use regs::status::{DONE_ANY, STOPPED};
        let cases = [
            (STOPPED, false, false, "stopped, no record: no CMD_TAKE"),
            (STOPPED | DONE_ANY, false, true, "stopped + done_any: take as before"),
            (0, false, true, "running: take"),
            (DONE_ANY, false, true, "running with a record: take"),
            (STOPPED, true, true, "scan: the filling record, take"),
        ];
        for (status, scan, took, what) in cases {
            let mut b = RegFile::with(Status::ready(status));
            assert_eq!(
                take_record(
                    &mut b,
                    scan,
                    &mut scope_core::readout::test_claim(scope_core::readout::Holder::Console)
                ),
                took,
                "{what}"
            );
            let want: Vec<(u8, u16)> = if took { vec![(regs::addr::CMD_TAKE, 1)] } else { vec![] };
            assert_eq!(b.writes(), want, "{what}");
            assert!(
                b.log().iter().all(|a| a.0 == 'w' || a.1 == regs::addr::STATUS),
                "only STATUS is read before a take"
            );
        }
    }
}
