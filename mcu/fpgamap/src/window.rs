//! The bus sequences of `scope_core::window` (the model and the pure parts are there; re-exported here).
pub use scope_core::window::*;

use crate::WriteRegs;
use crate::{regs, Bus};

/// One read-out record, cooperative (the main loop keeps serving keys, USB and the watchdog): `take`
/// once, `ready` polled once per pass up to the fw's deadline, then `screen_points` (pops + release), or `release`
/// when READY did not come.
pub fn take<B: Bus>(bus: &mut B, _claim: &mut crate::readout::Claim<'_>) {
    bus.strobe_word(regs::CMD_TAKE, 1);
}

/// `take` unless no record can come (docs/46 §3): status stopped [0] with no DONE record (done_any [1] = 0)
/// and scan (0x13) off = a hold with nothing recorded: no CMD_TAKE, false (the caller answers 'no record' at once,
/// without the READY deadline). Every other case takes as before and returns true. `scan` = the SCAN row the fw wrote.
pub fn take_record<B: Bus>(bus: &mut B, scan: bool, claim: &mut crate::readout::Claim<'_>) -> bool {
    let status = bus.read_row(regs::STATUS);
    if !scan && status & regs::status::STOPPED != 0 && status & regs::status::DONE_ANY == 0 {
        return false;
    }
    take(bus, claim);
    true
}

/// The FIFO row of read-out lane `lane` (0 = CH1 = FIFO_A, else CH2 = FIFO_B).
pub fn lane_fifo(lane: usize) -> regs::Fifo {
    regs::FIFO[usize::from(lane != 0)]
}

/// STATUS TAKE_READY: the claimed record is readable.
pub fn ready<B: Bus>(bus: &mut B) -> bool {
    bus.read_row(regs::STATUS) & regs::status::TAKE_READY != 0
}

/// CMD_RELEASE: the record is read, the claim ends.
pub fn release<B: Bus>(bus: &mut B) {
    bus.strobe_word(regs::CMD_RELEASE, 1);
}

/// Re-window (docs/46 0x5B): the claimed record of the host take again, through the window rows as now written (READY
/// drops, then rises with the new window); no new take, so a run-mode reader reads one record per claim (take::Plan).
/// Without a claim the FPGA does nothing (READY never comes).
pub fn rewindow<B: Bus>(bus: &mut B) {
    bus.strobe_word(regs::CMD_REWINDOW, 1);
}

/// The points of window `win` from `count` pops of a READY take of `take_window(win)` on `fifo`, in order: PASS / ZIP
/// = one point per pop (ZIP: the (max, min) pairs as read), INTERP = the 8-tap MCU interpolation of the PASS source
/// (`interp::Shift`, bit-exact to resample.py; the first win_len outputs = the FPGA's INTERP window). With
/// count = take_pops(win) exactly win_len points. One implementation for the display (spans::display_lane) and the
/// screen read-out (`screen_points`); inlined into each caller (its own section: the display's hot, the screen's cold).
#[inline(always)]
pub fn window_points<B: Bus>(bus: &mut B, fifo: regs::Fifo, win: &Window, count: u16, mut f: impl FnMut(i8)) {
    use crate::meas_stream::code;
    match win.interp_source() {
        None => {
            for _ in 0..count {
                f(code(bus.pop(fifo)));
            }
        }
        Some((_, ratio)) => {
            let mut sh = crate::interp::Shift::<1>::with_skip(ratio, win.win_len, crate::trig_align::nominal_skip(win, ratio));
            for _ in 0..count {
                sh.push([code(bus.pop(fifo))], |[v]| f(v));
            }
        }
    }
}

/// The taken, READY record of lane `ch` (a take of `take_window(display)`, see `screen_take`) as `points` screen
/// points (rule: PASS / ZIP points = the window's pops; INTERP: points = MCU interpolation of the PASS source take), then released and the display window written back (`screen_release`). The window's win_len points
/// (`window_points`: INTERP = the MCU interpolation of the PASS source take, as the display draws it) map to the
/// `points` nearest-left: point k = window point k * win_len / points (a ZIP window's (max, min) pairs stay in order).
/// The first `skip` points (`Window::screen_skip`: a running roll record's stale part) are popped but not emitted.
/// A code is a screen pixel (25 per division, 0 = the centre, the trace position included; as csv.rs), i.e. the stock
/// byte. `emit` gets exactly `points - skip` codes.
// Cold (SCPI read-out only): own section, kept out of the fast-flash hot patterns (see fw/memory.x).
#[inline(never)]
pub fn screen_points<B: Bus>(bus: &mut B, ch: usize, display: &Window, points: usize, skip: usize, emit: impl FnMut(i8)) {
    screen_points_cut(bus, ch, display, points, skip, 0, emit)
}

/// `screen_points` that also leaves out the last `tail` screen points (a cut deep record's points after its written
/// part, `Window::screen_cut`): `emit` gets exactly `points - skip - tail` codes (skip + tail <= points).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // FB2-D3: slow zone = cold, size
pub fn screen_points_cut<B: Bus>(bus: &mut B, ch: usize, display: &Window, points: usize, skip: usize, tail: usize,
                                 mut emit: impl FnMut(i8)) {
    let lane = lane_fifo(ch);
    let n = (display.win_len as usize).clamp(1, WIN_MAX as usize);
    let end = points.saturating_sub(tail);
    let (mut j, mut k) = (0usize, 0usize);
    window_points(bus, lane, display, take_pops(display), |code| {
        // window point j emits the screen points that map to it
        while k < points && k * n / points == j {
            if k >= skip && k < end {
                emit(code);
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
    screen_release(bus, display);
}

/// Screen read-out take of the display window `display` (`scan` as `take_record`): `display` written (`Window::write`
/// = the take window), then `take_record`. False = no take (no record held): the display window is written back at once.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // FB2-D3: slow zone = cold, size
pub fn screen_take<B: Bus>(bus: &mut B, display: &Window, scan: bool, claim: &mut crate::readout::Claim<'_>) -> bool {
    display.write(bus);
    let took = take_record(bus, scan, claim);
    if !took {
        restore_display(bus, display);
    }
    took
}

/// End of a screen read-out take (popped or not): CMD_RELEASE, then the display window back where the take used
/// another (INTERP), so the next display take reads the display window again.
#[inline(never)]
pub fn screen_release<B: Bus>(bus: &mut B, display: &Window) {
    release(bus);
    restore_display(bus, display);
}

#[cfg_attr(target_os = "none", optimize(size))] // FB2-D3: slow zone = cold, size
fn restore_display<B: Bus>(bus: &mut B, display: &Window) {
    if take_window(display) != *display {
        write_own(bus, display);
    }
}

/// The window itself into the window registers, INTERP included (ZIP 1, its own start and length): the display window
/// the FPGA holds between takes (acquisition start, restore after a take, the console dump). `Window::write` writes the
/// window a read-out takes (`take_window`) instead.
pub fn write_own<B: Bus>(bus: &mut B, win: &Window) {
    // interface v3 has no INTERP / H_FINE rows; interpolation = MCU side (interp.rs).
    let (zip, _interp) = win.ratios();
    write_regs(bus, zip, win.first() as u16, win.win_len);
}

/// Write order: ratios first (the readers restart on a ratio change, fpga/hds307s/resample.py), then start + length.
fn write_regs<B: Bus>(bus: &mut B, zip: u16, start: u16, len: u16) {
    bus.set(regs::ZIP, zip);
    bus.set(regs::WIN_START, start);
    bus.set(regs::WIN_LEN, len);
}

#[cfg(test)]
mod tests {
    use super::*;
    use fpga_model::{RegFile, Status};
    use regs::addr;

    #[test]
    fn write_order() {
        let mut b = RegFile::default();
        Window { mode: Mode::Zip(10), win_start: -3, win_len: 600 }.write(&mut b);
        assert_eq!(b.writes(), vec![(0x51, 10), (0x50, 0xFFFD), (0x52, 600)]);
        // record takes read from the record start: measure / FFT / T1 read the record from its first element
        assert_eq!(crate::take::record_window(4000).first(), 0);
        let mut b = RegFile::default();
        Render::default().write(&mut b);
        // XY block rows: ch1 off/scale/pos, ch2, XY_ON last.
        assert_eq!(b.writes(), vec![(addr::XY_OFF_CH1, 0), (addr::XY_SCALE_CH1, 0x400), (addr::XY_POS_CH1, 0), (addr::XY_OFF_CH2, 0),
                                    (addr::XY_SCALE_CH2, 0x400), (addr::XY_POS_CH2, 0), (addr::XY_ON, 0)]);
    }

    /// The window register writes of a screen take that finds no record (take window written,
    /// then the display window back where the take used another) and of the window itself are the values the bus
    /// carried before `Window::write` took the substitution (screen_take wrote `take_window(display)`, restore_display
    /// the display window as is): ZIP, WIN_START, WIN_LEN. INTERP 4: source = PASS from start - 3 - SPARE (4), ceil(600 / 4) + 7 + 2 SPARE
    /// (trig_align).
    #[test]
    fn write_is_the_take_window_bus_equal() {
        use regs::status::STOPPED;
        let (zip, start, len) = (0x51u8, 0x50u8, 0x52u8); // as write_order
        let interp = Window { mode: Mode::Interp(4), win_start: 10, win_len: 600 };
        let pass = Window { mode: Mode::Pass, win_start: 10, win_len: 600 };
        let run = |display: &Window| {
            let mut b = RegFile::with(Status::ready(STOPPED));
            let mut claim = crate::readout::test_claim(crate::readout::Holder::Console);
            assert!(!screen_take(&mut b, display, false, &mut claim));
            b.writes()
        };
        assert_eq!(run(&interp), vec![(zip, 1), (start, 3), (len, 165), (zip, 1), (start, 10), (len, 600)]);
        assert_eq!(run(&pass), vec![(zip, 1), (start, 10), (len, 600)]);
        for (w, want) in [(&interp, [(zip, 1), (start, 10), (len, 600)]), (&pass, [(zip, 1), (start, 10), (len, 600)])] {
            let mut b = RegFile::default();
            write_own(&mut b, w);
            assert_eq!(b.writes(), want);
        }
        let mut b = RegFile::default();
        interp.write(&mut b);
        assert_eq!(b.writes(), vec![(zip, 1), (start, 3), (len, 165)]);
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
            assert_eq!(take_record(&mut b, scan, &mut crate::readout::test_claim(crate::readout::Holder::Console)), took, "{what}");
            let want: Vec<(u8, u16)> = if took { vec![(regs::addr::CMD_TAKE, 1)] } else { vec![] };
            assert_eq!(b.writes(), want, "{what}");
            assert!(b.log().iter().all(|a| a.0 == 'w' || a.1 == regs::addr::STATUS), "only STATUS is read before a take");
        }
    }
}

impl crate::WriteRegs for Window {
    /// The window the FPGA reads out for `self` (`take_window`: INTERP = its PASS source, the v3 FPGA has no INTERP
    /// read-out), so a caller writes the display window directly; `write_own` writes the window itself.
    fn write<B: Bus>(&self, bus: &mut B) {
        write_own(bus, &take_window(self));
    }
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
        bus.set(regs::XY_ON, self.xy as u16);
    }
}
