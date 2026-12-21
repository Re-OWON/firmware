//! The bus sequences of `scope_core::start` (the model and the pure parts are there; re-exported here).
pub use scope_core::start::*;

use crate::fe::WriteFe;
use crate::WriteRegs;
use crate::fe::{self, Cal};

use crate::window::Window;

use crate::acquire::RecordView;

use crate::{regs, Bus};

/// A held record (roll review): stopped by the RUN/STOP key (`stopped`), or a finished Single or segment sequence
/// (`stops_by_itself`, the recorder holds after the last segment), and the FPGA status
/// says stopped (`status` = register STATUS, docs/46 status [0]). Our recorder acknowledges a stop request
/// (recorder.py stopped) with the recorder idle (or in the GRACE clocks after a DONE) or in a scan fill. `stop`
/// abandons the record in flight in slot mode (RULES), so a triggered (non-roll) STOP is seen on the next
/// status read; in deep mode (one store) the recorder ends the record in flight at the stop request as DONE as far as
/// written (map_rev 5: <= 16 core clocks, done_any 1; the cut part = TAKE_LEN / TAKE_SHORT,
/// `Window::cut_mask`), so it is held on the next status read too; in roll the scan fill acknowledges at once. Until the
/// acknowledge the record counts as running.
pub fn held(rec: &RecordView, setup: &Setup, status: u16) -> bool {
    (rec.stopped || stops_by_itself(setup)) && status & regs::status::STOPPED != 0
}

/// Take the shown record for a read-out (SCPI CHn?, CSV save; d2 re-review): the scan flag comes from `setup`
/// as `start` writes it (SCAN = roll). A held roll record stays a filling scan record (recorder.py: frozen, stop_ack
/// with no DONE record) and is taken; a triggered hold with no DONE record answers false at once.
pub fn take_record<B: Bus>(bus: &mut B, setup: &Setup, claim: &mut crate::readout::Claim<'_>) -> bool {
    crate::window::take_record(bus, setup.roll(), claim)
}

/// Screen read-out take (SCPI `:DATa:WAVe:SCReen:CHn?`, fw instrument.rs) of the shown record of `setup` (`stopped` =
/// RUN/STOP held): the take window of its display window (`display_window`: h-pos and roll included; INTERP = the
/// PASS source, `Window::write`), then `take_record`. False = no take, the display window is back.
pub fn screen_take<B: Bus>(bus: &mut B, setup: &Setup, rec: &RecordView, claim: &mut crate::readout::Claim<'_>) -> bool {
    crate::window::screen_take(bus, &display_window(setup, rec), setup.roll(), claim)
}

/// `screen_cut` of the current take: its written part (`take::read_part`; a held roll record reads nothing, all 600
/// points).
pub fn screen_cut_read<B: Bus>(bus: &mut B, setup: &Setup, rec: &RecordView) -> (usize, usize) {
    let roll = setup.roll();
    let part = if roll && rec.stopped { crate::take::Partial::Whole } else { crate::take::read_part(bus, &setup.acq(), roll) };
    screen_cut(setup, rec, part)
}

/// Screen read-out of the taken, READY record of lane `ch` (`screen_take`; fw instrument.rs): the written screen points
/// only. `begin` gets their count (`SCREEN_POINTS` - the `screen_cut_read` points) once before the first code, so the
/// SCPI length header is known before the data; `emit` gets the codes (`window::screen_points_cut`), then the record is
/// released.
pub fn screen_readout<B: Bus>(bus: &mut B, setup: &Setup, rec: &RecordView, ch: usize, begin: impl FnOnce(usize), emit: impl FnMut(i8)) {
    let (skip, tail) = screen_cut_read(bus, setup, rec);
    begin(crate::window::SCREEN_POINTS - skip - tail);
    crate::window::screen_points_cut(bus, ch, &display_window(setup, rec), crate::window::SCREEN_POINTS, skip, tail, emit);
}

/// Write `setup` (calibrated by `cal`) and start the acquisition.
/// Returns the front-end words it wrote (console `FE?`).
#[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
pub fn start<B: Bus>(bus: &mut B, cal: &Cal, setup: &Setup) -> fe::Fe {
    // No generator writes: the generator owns its output, a restart (V/div, AUTO, Self-cal step) keeps it.
    // The fw switches it off (gen::off: power-up = output on) once per fresh configuration
    // (boot, RELOAD) before the first start.
    let written = fe::front_end(cal, &setup.ch);
    written.write(bus, setup.bw_limit);
    let acq = setup.acq();
    acq.regs().write(bus);
    // A finished sequence is held on its newest segment (the one the fill showed last)
    bus.set(regs::SEG_SEL, newest_segment(acq.segments()));
    setup.trig().regs().write(bus);
    // Roll (acq::ROLL_FROM_TB): the recorder fills continuously and never arms (docs/34 'scan / roll'); the window
    // shows the newest record end, h_pos ignored while running.
    let roll = setup.roll();
    crate::window::write_own(bus, &display_window(setup, &RecordView::RUNNING));
    render(setup).write(bus);
    bus.set(regs::SCAN, roll as u16);
    bus.set(regs::STOP_REQ, 0);
    bus.set(regs::RUN, 1);
    bus.strobe(regs::CMD_RUN_HOLD); // RUN is a level, the strobe is the run/hold event
    bus.strobe(regs::CMD_ARM);
    written
}

/// Trigger Force (HDS300 manual Trigger 'Force: forcibly generates a trigger signal, mainly used in Normal and Single'):
/// the cmd_force strobe (register 0x30, data ignored).
pub fn force<B: Bus>(bus: &mut B) {
    bus.strobe(regs::CMD_FORCE);
}

/// RUN/STOP key, scope running -> stopped (manual 'Stop: stop collecting waveform data'): the read-out keeps serving the
/// newest finished record (checked on the device with a register script).
///
/// Abandon form (`stop_abandons`): RUN 0, CMD_RUN_HOLD, STOP_REQ 1. HYPOTHESIS (RTL read, recorder.py:380 and :434; unit
/// check pending): with RUN 0 and no stop request the recorder abandons the record in flight
/// (`~run & ~stop_req`), the STOP_REQ 1 write then finds it idle and the status acknowledges at once (`stop_req & idle`),
/// so the read-out serves the last finished record without waiting for the post-trigger fill. Not CMD_ARM: that applies
/// the pending settings and clears the Single hold.
/// Otherwise (deep, roll): STOP_REQ 1 first, then RUN 0, CMD_RUN_HOLD: only the stop rules govern (a deep record ends
/// at once as DONE as far as written, (none written yet: no record); a scan record freezes; recorder.py
/// FILL).
/// Segmented: the abandon form, then the hold shows the newest finished segment (SEG_SEL = SEG_COUNT - 1,
/// read after the abandon: the count is final; a hold take of SEG_SEL >= SEG_COUNT would give no record).
pub fn stop<B: Bus>(bus: &mut B, setup: &Setup) {
    if stop_abandons(setup) {
        bus.set(regs::RUN, 0);
        bus.strobe(regs::CMD_RUN_HOLD);
        bus.set(regs::STOP_REQ, 1);
        if setup.acq().segments() > 1 {
            let finished = segment_count(bus);
            bus.set(regs::SEG_SEL, newest_segment(finished as u32));
        }
    } else {
        bus.set(regs::STOP_REQ, 1);
        bus.set(regs::RUN, 0);
        bus.strobe(regs::CMD_RUN_HOLD);
    }
}

/// RUN/STOP key, stopped -> running: the run sequence of `start` without rewriting the setup (unchanged while stopped);
/// in Single this arms one more record (one record, then hold).
pub fn resume<B: Bus>(bus: &mut B) {
    bus.set(regs::RUN, 1);
    bus.strobe(regs::CMD_RUN_HOLD);
    bus.set(regs::STOP_REQ, 0);
    bus.strobe(regs::CMD_ARM);
}

/// RUN/STOP key (or a finished Single re-armed) on the shown setup `shown`: a held record shown with
/// its own split (`rec_split`, h_pos panned past it) re-arms with the split of h_pos: the record shape (pre_len /
/// post_len, each low word then high word) and the display window of the setup without `rec_split`, then `resume`
/// (CMD_ARM applies them). `shown` becomes that setup. Without `rec_split` = `resume`.
/// Segmented: SEG_SEL back to the newest segment of the new sequence (a step or a STOP moved it), as `start`.
pub fn resume_setup<B: Bus>(bus: &mut B, shown: &mut Setup) {
    if shown.rec_split.take().is_some() {
        shown.acq().regs().write(bus);
        display_window(shown, &RecordView::RUNNING).write(bus);
    }
    let segments = shown.acq().segments();
    if segments > 1 {
        bus.set(regs::SEG_SEL, newest_segment(segments));
    }
    resume(bus);
}

/// The last of `count` segments (0 for none), the SEG_SEL value of the newest one.
const fn newest_segment(count: u32) -> u16 {
    count.saturating_sub(1) as u16
}

/// Finished segments of the current sequence (0x1C SEG_COUNT, 0..16; 0 outside segment mode).
pub fn segment_count<B: Bus>(bus: &mut B) -> u8 {
    bus.read_row(regs::SEG_COUNT) as u8
}

/// Time of segment SEG_SEL's trigger after segment 0's in core clocks of 8 ns (0x54-0x56 SEG_TIME, 40 bits;
/// segment 0 = 0; 0 while SEG_SEL >= SEG_COUNT). Read directly, no take; the entry is fixed once its segment finished.
pub fn segment_time_clocks<B: Bus>(bus: &mut B) -> u64 {
    bus.read_wide(regs::SEG_TIME)
}

/// Select segment `k` of a held segmented record (playback through the held-record path): SEG_SEL = k, the
/// read-out's claim released, a hold take (the readout serves segment SEG_SEL, readout.py), and the caller bumps the
/// record generation once (`Acquire::select_segment`), so the shadow run in flight aborts and spans, measure, FFT,
/// decode and CSV take segment k with no new buffer. No CMD_ARM: the held sequence stays. False (nothing written) when
/// `k` is not a finished segment (>= SEG_COUNT). `held` = `held` of the shown setup, checked by the caller.
pub fn select_segment<B: Bus>(bus: &mut B, k: u8, claim: &mut crate::readout::Claim<'_>) -> bool {
    if k >= segment_count(bus) {
        return false;
    }
    bus.set(regs::SEG_SEL, k as u16);
    crate::window::release(bus);
    crate::window::take(bus, claim);
    true
}

/// Horizontal-position-only change from the shown setup `shown` to `user` (fw restart_with; `held` = `held`, `stopped`
/// = the RUN/STOP state). A running roll ignores h_pos: Some(user), nothing written. A running record: None (the caller
/// restarts it). A held record keeps the split it was recorded with: user h_pos clamps to that
/// record's own range (`Window::pan_range_ps`; a held roll pans its end view, `display_window`), the display window of
/// the result is written (no 0x16-0x19 write: the record shape stays until `resume_setup`), and the result = `user`
/// with `rec_split` = the record's split where the split of h_pos differs.
pub fn pan<B: Bus>(bus: &mut B, shown: &Setup, user: &mut Setup, held: bool, rec: &RecordView) -> Option<Setup> {
    let acq = shown.acq();
    let roll = acq.roll(user.sweep, user.xy); // the SHOWN timebase with the USER's sweep / XY (not `Setup::roll`)
    if roll && !rec.stopped {
        return Some(*user);
    }
    if !held {
        return None;
    }
    if !roll {
        let (lo, hi) = Window::pan_range_ps(&acq);
        user.h_pos_ps = user.h_pos_ps.clamp(lo, hi);
    }
    let next = Setup { rec_split: (user.acq().split != acq.split).then_some(acq.split).into(), ..*user };
    display_window(&next, rec).write(bus);
    Some(next)
}

/// The screen read-out of a suspended CHn? query, one step per main-loop pass (as csv's Wait). The caller owns the
/// read-out arbiter (`start` claims its Screen buffer; fw: the static of readout.rs).
pub struct ScreenWait<'r> {
    /// The acquisition and record generation (`RecordView::gen`) the record was taken from, CMD_TAKE written at ms,
    /// and the channel (0/1) the query asked for.
    taken: Option<(Setup, u32, u32, usize)>,
    /// The Screen claim of the read-out arbiter (the window-code buffer), from the take to the abort or, after a Ready
    /// poll, to `reply_done` (the reply read its codes from the buffer).
    claim: Option<crate::readout::Claim<'r>>,
}

impl<'r> ScreenWait<'r> {
    pub const fn new() -> Self {
        ScreenWait { taken: None, claim: None }
    }

    /// Takes the record of the shown acquisition through its display window's take window (unit INTERP =
    /// the PASS source the MCU interpolates; h-pos and roll as displayed) for the query of channel `ch`. None running, or
    /// a hold with no record (FPGA stopped and no DONE record): nothing taken (the display window back),
    /// the next `poll` ends with NoRecord at once, no READY deadline.
    pub fn start<B: Bus>(&mut self, bus: &mut B, setup: Option<&Setup>, rec: RecordView, ms: u32, ch: usize, readout: &'r crate::readout::ReadOut) {
        self.abort(bus, setup, rec);
        if let (Some(s), Some(mut claim)) = (setup, readout.claim(crate::readout::Holder::Screen)) {
            // scan = the roll of the setup, as `start` writes SCAN (a held roll record is taken)
            if screen_take(bus, s, &rec, &mut claim) {
                self.taken = Some((*s, rec.gen, ms, ch));
                self.claim = Some(claim);
            }
        }
    }

    /// One poll: Some(Some(codes)) once READY came (the record popped into the read-out window-code buffer as the stock
    /// screen points of its display window, released, the display window back; a running roll record gives its written
    /// points only); Some(None) = NoRecord: the deadline passed or the acquisition changed / restarted /
    /// stopped meanwhile (released, as in csv's Wait). None = still waiting.
    /// The codes borrow the Screen claim's buffer (`self.claim`) until the reply is written (`reply_done`).
    pub fn poll<B: Bus>(&mut self, bus: &mut B, setup: Option<&Setup>, rec: RecordView, ms: u32) -> Option<Option<&[i8]>> {
        let Some((s, gen, since, ch)) = self.taken else { return Some(None) };
        let same = same_record(&s, gen, setup, rec.gen);
        if same && crate::window::ready(bus) {
            self.taken = None;
            let claim = self.claim.as_mut()?;
            let count = pop_codes(bus, &s, &rec, ch, claim);
            return Some(Some(claim.view(count)));
        }
        if !same || ms.wrapping_sub(since) >= s.acq().ready_deadline_ms() {
            self.abort(bus, setup, rec);
            return Some(None);
        }
        None
    }

    /// Releases a taken record (the message was dropped by a device clear, the deadline passed, the acquisition
    /// changed) and writes the display window of the shown acquisition `setup` back.
    pub fn abort<B: Bus>(&mut self, bus: &mut B, setup: Option<&Setup>, rec: RecordView) {
        if self.taken.take().is_some() {
            release_shown(bus, setup, &rec);
        }
        self.claim = None;
    }

    /// The reply of a Ready poll is written (or dropped with its message): the Screen claim and its buffer are free.
    pub fn reply_done(&mut self) {
        self.claim = None;
    }
}

/// CMD_RELEASE of a screen take, then the display window of the shown acquisition back where the take read another
/// (INTERP source; window::screen_release). No acquisition: the release only (the next start writes its own).
fn release_shown<B: Bus>(bus: &mut B, setup: Option<&Setup>, rec: &RecordView) {
    match setup {
        Some(s) => crate::window::screen_release(bus, &display_window(s, rec)),
        None => crate::window::release(bus),
    }
}

/// The READY record of channel `ch` of the shown acquisition `setup` as its screen codes into the claim's window-code
/// buffer, released (`screen_readout`); returns their count.
fn pop_codes<B: Bus>(bus: &mut B, setup: &Setup, rec: &RecordView, ch: usize, claim: &mut crate::readout::Claim<'_>) -> usize {
    let codes = claim.codes();
    let mut count = 0;
    screen_readout(bus, setup, rec, ch, |_| {}, |code| {
        codes[count] = code;
        count += 1;
    });
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acq::{self, Depth, Sweep};
    use fpga_model::{Behaviour, RegFile, Status, Written};

    impl Behaviour for RollRecord {
        fn read(&mut self, reg: u8, _: &Written) -> Option<u16> {
            if reg == regs::addr::TAKE_LEN {
                return Some(self.take_len);
            }
            self.pops += 1;
            Some(if self.stale_point[self.pops - 1] { 100 } else { 1 })
        }
    }

    impl Behaviour for Recorder {
        fn write(&mut self, reg: u8, value: u16, _: &Written) {
            match reg {
                regs::addr::RUN => self.run = value != 0,
                regs::addr::STOP_REQ => self.stop_req = value != 0,
                regs::addr::SCAN => self.scan = value != 0,
                _ => {}
            }
            // recorder.py FILL (map_rev 5): a stopped deep record (an element written) ends as DONE at once (cut);
            // a stopped slot record without its trigger is abandoned (AUTO: ends by itself)
            let cut = self.stop_req && !self.scan && self.deep;
            let abandon = (!self.run && !self.stop_req)
                || (self.stop_req && !self.scan && !self.deep && !self.trig_got && !self.sweep_auto);
            if self.filling && cut {
                (self.filling, self.done_any) = (false, true);
            } else if self.filling && abandon {
                self.filling = false;
            }
        }
        fn read(&mut self, reg: u8, _: &Written) -> Option<u16> {
            assert_eq!(reg, regs::addr::STATUS);
            let stopped = if self.stop_req && (!self.filling || self.scan) { regs::status::STOPPED } else { 0 };
            Some(stopped | if self.done_any { regs::status::DONE_ANY } else { 0 })
        }
    }

    /// d2 re-review a held roll record (STOPPED, no DONE_ANY) is taken; a triggered hold with no record is not.
    #[test]
    fn take_record_follows_the_roll_of_the_setup() {
        let roll = Setup { tb: acq::ROLL_FROM_TB, sweep: Sweep::Auto, ..Setup::default() };
        for (setup, taken) in [(roll, true), (Setup { tb: acq::ROLL_FROM_TB - 1, ..roll }, false)] {
            let mut bus = RegFile::with(Status::ready(regs::status::STOPPED));
            assert_eq!(take_record(&mut bus, &setup, &mut crate::readout::test_claim(crate::readout::Holder::Console)), taken, "{setup:?}");
            assert_eq!(bus.writes_to(regs::addr::CMD_TAKE) > 0, taken, "{setup:?}");
        }
    }

    /// A triggered, still filling Normal record. Slot mode (abandon form) reads
    /// STOPPED on the first status read and is held; deep mode (one store, STOP_REQ first) too: the recorder cuts the
    /// record at the stop request, DONE as far as written (done_any 1 on that read); roll holds at once.
    #[test]
    fn stop_holds_on_the_first_status_read_except_in_deep_mode() {
        let cal = Cal::parse(TABLE).unwrap();
        let slot = Setup { sweep: Sweep::Normal, ..Setup::default() };
        let deep = Setup { depth: Depth::K32, ..slot };
        let roll = Setup { tb: acq::ROLL_FROM_TB, sweep: Sweep::Auto, ..Setup::default() };
        assert!(!slot.acq().deep() && !slot.roll());
        assert!(deep.acq().deep() && !deep.roll());
        assert!(roll.roll());
        for (setup, abandons, held_first_read) in [(slot, true, true), (deep, false, true), (roll, false, true)] {
            let mut bus = RegFile::with(Recorder::new());
            bus.deep = setup.acq().deep();
            start(&mut bus, &cal, &setup);
            if setup == roll {
                bus.filling = true; // the scan fill (no trigger)
            } else {
                bus.fill_triggered();
            }
            assert!(!held(&RecordView::RUNNING, &setup, bus.read_row(regs::STATUS)), "{setup:?}: running");
            assert_eq!(stop_abandons(&setup), abandons, "{setup:?}");
            stop(&mut bus, &setup);
            // one display pass = one status read
            let status = bus.read_row(regs::STATUS);
            assert_eq!(held(&RecordView::STOPPED, &setup, status), held_first_read, "{setup:?}");
            if bus.deep {
                assert!(status & regs::status::DONE_ANY != 0, "deep: the cut record is DONE on the first status read");
                assert!(!bus.filling, "deep: the record in flight ended at the stop request");
            }
            bus.filling = false; // the record in flight ended
            assert!(held(&RecordView::STOPPED, &setup, bus.read_row(regs::STATUS)), "{setup:?}: idle");
            // without the key (AUTO / Normal) a stopped status alone is no hold
            assert!(!held(&RecordView::RUNNING, &setup, bus.read_row(regs::STATUS)), "{setup:?}: key not pressed");
        }
        // the roll keeps its frozen scan record through the stop (the abandon form would lose it)
        let mut bus = RegFile::with(Recorder::new());
        start(&mut bus, &cal, &roll);
        bus.filling = true;
        stop(&mut bus, &roll);
        assert!(bus.filling, "roll: the scan record stays");
        let mut bus = RegFile::with(Recorder::new());
        start(&mut bus, &cal, &roll);
        bus.filling = true;
        bus.set(regs::RUN, 0);
        assert!(!bus.filling, "RUN 0 before STOP_REQ 1 would abandon the scan record too (recorder.py:380)");
    }

    #[test]
    fn force_is_the_cmd_force_strobe_only() {
        let mut bus = RegFile::default();
        force(&mut bus);
        assert_eq!(bus.writes(), [(regs::addr::CMD_FORCE, 0)]);
        assert_eq!(regs::addr::CMD_FORCE, 0x30);
    }

    #[test]
    fn xy_mode_writes_the_xy_block_rows() {
        let cal = Cal::parse(TABLE).unwrap();
        let last = |bus: &RegFile, r: u8| bus.writes().iter().rev().find(|w| w.0 == r).map(|w| w.1);
        let mut bus = RegFile::default();
        start(&mut bus, &cal, &Setup::default());
        assert_eq!(last(&bus, regs::addr::XY_ON), Some(0), "default: time view");
        let mut bus = RegFile::default();
        start(&mut bus, &cal, &Setup { xy: true, ..Setup::default() });
        assert_eq!(last(&bus, regs::addr::XY_ON), Some(1));
        // identity mapping: codes are screen pixels (V/div in the front-end gain, position in the offset DAC)
        for (off, scale, pos) in [
            (regs::addr::XY_OFF_CH1, regs::addr::XY_SCALE_CH1, regs::addr::XY_POS_CH1),
            (regs::addr::XY_OFF_CH2, regs::addr::XY_SCALE_CH2, regs::addr::XY_POS_CH2),
        ] {
            assert_eq!((last(&bus, off), last(&bus, scale), last(&bus, pos)), (Some(0), Some(0x400), Some(0)));
        }
        let at = |r: u8| bus.writes().iter().position(|w| w.0 == r).unwrap();
        assert!(at(regs::addr::XY_POS_CH2) < at(regs::addr::XY_ON) && at(regs::addr::XY_ON) < at(regs::addr::RUN), "rows, then xy_on, then run");
    }

    #[test]
    fn start_writes_every_block_then_runs() {
        let cal = Cal::parse(TABLE).unwrap();
        let setup = Setup::default();
        let mut bus = RegFile::default();
        start(&mut bus, &cal, &setup);
        let pos = |r: u8| bus.writes().iter().position(|w| w.0 == r).unwrap_or_else(|| panic!("reg {r:#04x} not written"));
        // Every block written, in block order.
        let order = [regs::addr::FE_CH1, regs::addr::GAIN_A, regs::addr::CH_ENABLE, regs::addr::DEPTH, regs::addr::TRIG_HI_CH1, regs::addr::TRIG_SWEEP,
            regs::addr::ZIP, regs::addr::WIN_LEN, regs::addr::XY_SCALE_CH1, regs::addr::XY_ON];
        for w in order.windows(2) {
            assert!(pos(w[0]) < pos(w[1]), "{:#04x} before {:#04x}", w[0], w[1]);
        }
        // No generator register touched: a restart keeps the output (generator block 0x80..0x8F).
        for (r, _) in bus.writes() {
            assert!(!(regs::addr::GEN_ON..=regs::addr::GEN_OFFSET).contains(&r), "start wrote gen reg {:#04x}", r);
        }
        // Run sequence last: SCAN 0, STOP_REQ 0, RUN 1, CMD_ARM.
        let w = bus.writes();
        let n = w.len();
        assert_eq!(w[n - 5..], [(regs::addr::SCAN, 0), (regs::addr::STOP_REQ, 0), (regs::addr::RUN, 1), (regs::addr::CMD_RUN_HOLD, 0), (regs::addr::CMD_ARM, 0)]);
        // Each register of the run sequence only there.
        for r in [regs::addr::RUN, regs::addr::CMD_ARM, regs::addr::STOP_REQ] {
            assert_eq!(bus.writes().iter().filter(|w| w.0 == r).count(), 1);
        }
        // Roll case: AUTO at 50 ms/div writes SCAN 1; Normal there and the phase scan setup stay SCAN 0.
        let scan_of = |s: &Setup| {
            let mut bus = RegFile::default();
            start(&mut bus, &cal, s);
            bus.writes().iter().filter(|w| w.0 == regs::addr::SCAN).map(|w| w.1).collect::<Vec<_>>()
        };
        let roll = Setup { tb: crate::acq::ROLL_FROM_TB, ..setup };
        assert_eq!(scan_of(&roll), [1]);
        let mut bus = RegFile::default();
        start(&mut bus, &cal, &Setup { h_pos_ps: 3_000_000_000, ..roll });
        let mut want = RegFile::default();
        Window::roll(&roll.acq()).write(&mut want);
        let (have, want) = (bus.writes(), want.writes());
        assert!(have.windows(want.len()).any(|w| w == &want[..]), "roll window, h_pos ignored");
        // display_window: stopped roll at h_pos 0 = the running picture (no jump at STOP); h_pos pans to older samples.
        let acq = roll.acq();
        assert_eq!(display_window(&roll, &RecordView::STOPPED), Window::roll(&acq));
        let older = display_window(&Setup { h_pos_ps: 3_000_000_000, ..roll }, &RecordView::STOPPED);
        assert!(older.win_start < Window::roll(&acq).win_start && older.first() >= 0, "{older:?}");
        assert_eq!(display_window(&Setup { h_pos_ps: -3_000_000_000, ..roll }, &RecordView::STOPPED), Window::roll(&acq), "no newer than newest");
        assert_eq!(display_window(&setup, &RecordView::STOPPED), Window::at(&setup.acq(), setup.h_pos_ps), "triggered unchanged");
        // Image save in roll writes no STOP_REQ (the fw stops only when shot_stops); triggered still stops.
        for (s, stops) in [(roll, false), (setup, true)] {
            let mut bus = RegFile::default();
            if shot_stops(&s) {
                stop(&mut bus, &s);
            }
            assert_eq!(bus.writes().iter().any(|w| w.0 == regs::addr::STOP_REQ), stops, "{s:?}");
        }
        assert_eq!(scan_of(&Setup { sweep: Sweep::Normal, ..roll }), [0]);
        assert_eq!(scan_of(&Setup { xy: true, ..roll }), [0]);
        let scan = crate::phase::scan_setup(&roll);
        assert!(!scan.roll(), "phase scan setup is non-roll");
        assert_eq!(scan_of(&scan), [0]);
    }

    /// A screenshot stops the recorder only where a stop cuts nothing: never for a deep record (one store,
    /// a stop request cuts the record in flight) nor in roll; every other (slot, triggered) setup stops. Over Depth::ALL.
    #[test]
    fn shot_never_stops_a_deep_record() {
        let mut deep_seen = 0;
        for depth in Depth::ALL {
            for ch_on in [[true, true], [true, false]] {
                for sweep in [Sweep::Auto, Sweep::Normal, Sweep::Single] {
                    for tb in [0u8, 10, acq::ROLL_FROM_TB - 1, acq::ROLL_FROM_TB] {
                        let mut s = Setup { depth, tb, sweep, ..Setup::default() };
                        s.ch[0].on = ch_on[0];
                        s.ch[1].on = ch_on[1];
                        let a = s.acq();
                        let want = !a.deep() && !s.roll();
                        assert_eq!(shot_stops(&s), want, "{s:?}");
                        let mut bus = RegFile::default();
                        if shot_stops(&s) {
                            stop(&mut bus, &s);
                        }
                        assert_eq!(bus.writes().iter().any(|w| w.0 == regs::addr::STOP_REQ), want, "{s:?}");
                        deep_seen += a.deep() as u32;
                    }
                }
            }
        }
        assert!(deep_seen > 0, "deep setups covered");
    }

    #[test]
    fn stop_then_resume_sequences() {
        // slot mode, triggered: the abandon form (recorder.py:380 and:434)
        let mut bus = RegFile::default();
        stop(&mut bus, &Setup::default());
        assert_eq!(bus.writes(), [(regs::addr::RUN, 0), (regs::addr::CMD_RUN_HOLD, 0), (regs::addr::STOP_REQ, 1)], "hold first, then the stop request");
        // deep mode and roll: the stop request first (the deep record is cut as far as written / the scan record freezes)
        for setup in [Setup { depth: Depth::K32, ..Setup::default() }, Setup { tb: acq::ROLL_FROM_TB, ..Setup::default() }] {
            let mut bus = RegFile::default();
            stop(&mut bus, &setup);
            assert_eq!(bus.writes(), [(regs::addr::STOP_REQ, 1), (regs::addr::RUN, 0), (regs::addr::CMD_RUN_HOLD, 0)], "stop request before the hold: {setup:?}");
        }
        let mut bus = RegFile::default();
        resume(&mut bus);
        assert_eq!(bus.writes(), [(regs::addr::RUN, 1), (regs::addr::CMD_RUN_HOLD, 0), (regs::addr::STOP_REQ, 0), (regs::addr::CMD_ARM, 0)], "run, release, arm");
    }

    /// K4 zip 10 (200 us/div, both channels, 250 samples/div; today's pan range +1.90 / -2.10 div). STOP
    /// with the trigger at +5 div (split 775: trigger sample 2750, window at the record start), then h_pos 0 = across the
    /// pan limit: no 0x16-0x19 write (nor any run / arm write), h_pos clamps to the held record's own range (+1 div), 0x50
    /// stays inside the held record with its trigger h_pos right of the centre, and the shown setup's trig_sample is the
    /// recorded one. RUN then writes the new split (h_pos +1 div = inside the pan range: split 0, the centred words) low
    /// word then high word, before 0x10 (CMD_ARM), and the shown setup becomes the user's. A running record restarts
    /// (pan None); a running roll ignores h_pos.
    #[test]
    fn held_record_keeps_its_split_until_run() {
        let cal = Cal::parse(TABLE).unwrap();
        let div = acq::tb_ns(14) as i64 * 1000;
        let user0 = Setup { tb: 14, h_pos_ps: 5 * div, sweep: Sweep::Normal, ..Setup::default() };
        let rec = user0.acq();
        let r = rec.regs();
        assert_eq!((rec.split, rec.trig_sample(), r.pre_len, r.post_len), (775, 2750, 2015 + 775, 2017 - 775));
        let mut bus = RegFile::default();
        start(&mut bus, &cal, &user0);
        assert!(bus.writes().contains(&(regs::addr::WIN_START, 0)), "+5 div: the window at the record start");
        stop(&mut bus, &user0);
        // h_pos across the pan limit on the held record
        let mut user = Setup { h_pos_ps: 0, ..user0 };
        let mut bus = RegFile::default();
        let shown = pan(&mut bus, &user0, &mut user, true, &RecordView::STOPPED).expect("held record: pan");
        let wrote = |bus: &RegFile, r: u8| bus.writes().iter().any(|w| w.0 == r);
        for reg in [regs::PRE_LEN.lo(), regs::PRE_LEN.hi(), regs::POST_LEN.lo(), regs::POST_LEN.hi(), regs::addr::CMD_ARM, regs::addr::RUN] {
            assert!(!wrote(&bus, reg), "held pan wrote {reg:#04x}: {:?}", bus.writes());
        }
        assert_eq!(user.h_pos_ps, div, "h_pos clamps to the held record's range (+1 div)");
        assert_eq!(Window::pan_range_ps(&rec), (div, 5 * div));
        assert_eq!((shown.rec_split.get(), shown.h_pos_ps), (Some(775), div));
        assert_eq!(shown.acq().trig_sample(), rec.trig_sample(), "the held record's trigger sample");
        let start_word = bus.writes().iter().rev().find(|w| w.0 == regs::addr::WIN_START).expect("0x50 written").1 as i32;
        let w = display_window(&shown, &RecordView::STOPPED);
        assert_eq!(start_word, w.first());
        assert!(w.first() >= 0 && w.first() + w.span() as i32 <= 4000, "{w:?}");
        assert_eq!(rec.trig_sample() - w.first() - w.half_span() as i32, 250, "trigger 1 div right of the centre");
        // RUN: the new split, low word then high word, before CMD_ARM
        let mut shown = shown;
        let mut bus = RegFile::default();
        resume_setup(&mut bus, &mut shown);
        assert_eq!(shown, user, "the shown setup = the user's (no held split)");
        assert_eq!((user.acq().split, user.acq().regs().pre_len, user.acq().regs().post_len), (0, 2015, 2017));
        let at = |r: u8, v: u16| bus.writes().iter().position(|&w| w == (r, v)).unwrap_or_else(|| panic!("{r:#04x} = {v}: {:?}", bus.writes()));
        let order = [at(regs::PRE_LEN.lo(), 2015), at(regs::PRE_LEN.hi(), 0), at(regs::POST_LEN.lo(), 2017),
                     at(regs::POST_LEN.hi(), 0), at(regs::addr::CMD_ARM, 0)];
        assert!(order.windows(2).all(|p| p[0] < p[1]), "{order:?}");
        assert_eq!(bus.writes()[bus.writes().len() - 4..], [(regs::addr::RUN, 1), (regs::addr::CMD_RUN_HOLD, 0), (regs::addr::STOP_REQ, 0), (regs::addr::CMD_ARM, 0)]);
        // RUN without a held split = resume
        let mut bus = RegFile::default();
        resume_setup(&mut bus, &mut shown);
        assert_eq!(bus.writes(), [(regs::addr::RUN, 1), (regs::addr::CMD_RUN_HOLD, 0), (regs::addr::STOP_REQ, 0), (regs::addr::CMD_ARM, 0)]);
        // running: the caller restarts (the split follows h_pos); a running roll writes nothing
        let mut moved = Setup { h_pos_ps: 5 * div, ..user };
        assert_eq!(pan(&mut RegFile::default(), &user, &mut moved, false, &RecordView::RUNNING), None);
        let roll = Setup { tb: acq::ROLL_FROM_TB, sweep: Sweep::Auto, ..Setup::default() };
        let mut roll_moved = Setup { h_pos_ps: 50 * div, ..roll };
        let mut bus = RegFile::default();
        assert_eq!(pan(&mut bus, &roll, &mut roll_moved, false, &RecordView::RUNNING), Some(roll_moved));
        assert!(bus.writes().is_empty() && roll_moved.acq().split == 0);
    }

    #[test]
    fn trigger_follows_source_position() {
        let mut setup = Setup::default();
        setup.ch[1].pos = 10;
        setup.trig_source = 1;
        setup.trig_level_px = 84;
        let t = setup.trig().regs();
        assert_eq!((t.hi, t.lo), (94, 82));
        // AC: relative to the running mean, the position does not enter.
        setup.trig_ac = true;
        let t = setup.trig().regs();
        assert_eq!(t.level_mode, 1);
        assert_eq!((t.hi, t.lo), (84, 72));
        setup.trig_ac = false;
        assert_eq!(setup.trig().regs().level_mode, 0);
    }

    /// A running roll read-out gives the written screen points only (the right part of the full read-out,
    /// no stale code, count known before the first code); take_len 0 = none, a full record = 600; held and non-roll = 600.
    #[test]
    fn screen_readout_of_a_running_roll_is_the_written_part() {
        use crate::acq::{Depth, ROLL_FROM_TB};
        let readout = |setup: &Setup, rec: &RecordView, take_len: u16, stale: &[bool]| {
            let mut bus = RegFile::with(RollRecord { take_len, stale_point: stale.to_vec(), pops: 0 });
            let (announced, mut codes) = (core::cell::Cell::new(None), std::vec::Vec::new());
            screen_readout(&mut bus, setup, rec, 0, |n| announced.set(Some(n)), |c| {
                assert!(announced.get().is_some(), "the count comes before the first code");
                codes.push(c)
            });
            (announced.get().expect("count announced"), codes)
        };
        for depth in [Depth::K4, Depth::K32, Depth::K64] {
            let mut setup = Setup { tb: ROLL_FROM_TB, depth, ..Default::default() };
            setup.ch[0].on = true;
            let acq = setup.acq();
            assert!(setup.roll());
            let win = display_window(&setup, &RecordView::RUNNING);
            let (span, n) = (win.span() as i64, win.win_len as usize);
            let full = acq.depth.samples() as i64;
            let mut partial = 0;
            for take_len in [0u16, 1, 100, 1000, 0x4000, 0xFFFF] {
                let stale = full - acq.roll_filled(take_len) as i64 - win.first() as i64;
                let stale_point: std::vec::Vec<bool> = (0..n as i64).map(|p| p * span < stale.clamp(0, span) * n as i64).collect();
                let (count, codes) = readout(&setup, &RecordView::RUNNING, take_len, &stale_point);
                assert_eq!(codes.len(), count, "{depth:?} take_len {take_len}");
                assert!(!codes.contains(&100), "{depth:?} take_len {take_len}: stale code emitted");
                assert!(codes.iter().all(|&c| c == 1), "{depth:?} take_len {take_len}");
                let part = crate::take::Partial::Roll { take_len };
                assert_eq!(screen_cut(&setup, &RecordView::RUNNING, part), (crate::window::SCREEN_POINTS - count, 0));
                match take_len {
                    0 => assert_eq!(count, 0),
                    0xFFFF if depth != Depth::K64 => assert_eq!(count, crate::window::SCREEN_POINTS),
                    _ => {}
                }
                partial += (count > 0 && count < crate::window::SCREEN_POINTS) as u32;
            }
            assert!(partial > 0, "{depth:?}: no partial case covered");
            // held roll: all 600 (stale points included, as the display of a held record), not roll: 600
            let all_written = std::vec![false; n];
            for take_len in [0u16, 100] {
                assert_eq!(readout(&setup, &RecordView::STOPPED, take_len, &all_written).0, crate::window::SCREEN_POINTS);
                assert_eq!(screen_cut(&setup, &RecordView::STOPPED, crate::take::Partial::Roll { take_len }), (0, 0));
            }
            let triggered = Setup { tb: 0, ..setup };
            assert!(!triggered.roll());
            // not roll: never a roll part; a complete record (TAKE_LEN saturated, TAKE_SHORT 0) leaves nothing out
            let part = crate::take::Partial::of(&triggered.acq(), triggered.roll(), |r| if r == crate::take::TakeReg::Len { 0xFFFF } else { 0 });
            assert!(!matches!(part, crate::take::Partial::Roll { .. }), "{part:?}");
            assert_eq!(screen_cut(&triggered, &RecordView::RUNNING, part), (0, 0));
        }
    }

    /// Read-out bus of a roll record: window point p pops 100 when it lies in the stale part (p x span < stale x win_len,
    /// stale = samples before the written tail), else 1; TAKE_LEN reads `take_len`.
    struct RollRecord {
        take_len: u16,
        stale_point: std::vec::Vec<bool>,
        pops: usize,
    }

    const TABLE: &[u8] = include_bytes!("../../testdata/TABLE.BIN");

    /// The recorder's stop rules as a bus (roll review): the FILL-state abandon term of
    /// recorder.py:380 `(~run & ~stop_req) | (stop_req & ~scan & ~trig_got & ~sweep_auto)` evaluated after every write
    /// (the writes are clocks apart) and the stop acknowledge of recorder.py:434 `stop_req & (idle | scan fill)`.
    /// `filling` = a record in flight (triggered, `trig_got`, Normal sweep), set by the test.
    struct Recorder {
        run: bool,
        stop_req: bool,
        scan: bool,
        filling: bool,
        trig_got: bool,
        sweep_auto: bool,
        /// deep mode (one store, Acq::deep) and the done_any status bit
        deep: bool,
        done_any: bool,
    }

    impl Recorder {
        fn new() -> Self {
            Recorder { run: false, stop_req: false, scan: false, filling: false, trig_got: false, sweep_auto: false,
                       deep: false, done_any: false }
        }
        /// A record in flight with the trigger seen (the post-trigger part still filling).
        fn fill_triggered(&mut self) {
            (self.filling, self.trig_got) = (true, true);
        }
    }
}
