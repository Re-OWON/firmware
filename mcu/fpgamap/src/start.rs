//! The bus sequences of `scope_core::setup`; the model and the pure parts are in that module.
use scope_core::setup::*;

use crate::WriteRegs;
use crate::fe::write_fe;
use scope_core::channel::ChannelId;
use scope_core::fe::Cal;

use scope_core::window::{Place, Window, take_window};

use scope_core::record_view::RecordView;

use crate::{Bus, regs};

mod cold;
pub use cold::start_at_mean;
pub(crate) use cold::{run_and_arm, write_setup};

/// A held record: stopped by the RUN/STOP key (`stopped`), or a finished Single or segment sequence
/// (`stops_by_itself`, the recorder holds after the last segment), and the FPGA status says stopped
/// (`status` = register STATUS, the register map status [0]): no record is in flight any more (the
/// record contract's stop rules). `stop` drops the record in flight of a normal record or a
/// sequence. A deep record ends at the stop request with what was written (`TakenRecord`,
/// `Window::cut_mask`), in roll no more elements are written. So all of them are held on the next
/// status read. Until then the record counts as running.
pub fn held(rec: &RecordView, setup: &Setup, status: u16) -> bool {
    (rec.stopped || stops_by_itself(setup)) && status & regs::status::STOPPED != 0
}

/// Take the shown record for a read-out (SCPI CHn?, CSV save; the caller wrote the window): the
/// roll flag comes from `setup` as `start` writes it. A held roll record is taken; a triggered hold
/// with no finished record of `rec` answers false at once.
pub fn take_record<B: Bus>(
    bus: &mut B,
    setup: &Setup,
    rec: &RecordView,
    claim: &mut scope_core::readout::Claim<'_>,
) -> bool {
    crate::window::take_record(bus, setup.roll(), rec, claim)
}

/// Screen read-out take (SCPI `:DATa:WAVe:SCReen:CHn?`, fw instrument.rs) of the shown record of
/// `setup` (`stopped` = RUN/STOP held): the take window of its display window (`display_window`:
/// h-pos and roll included; INTERP = the PASS source), placed at `Setup::place`, then
/// `take_record`. False = no take.
pub fn screen_take<B: Bus>(
    bus: &mut B,
    setup: &Setup,
    rec: &RecordView,
    claim: &mut scope_core::readout::Claim<'_>,
) -> bool {
    crate::window::screen_take(
        bus,
        &take_window(&display_window(setup, rec)),
        setup.place(rec),
        setup.roll(),
        rec,
        claim,
    )
}

/// The written part of the READY screen take (a roll, running or held: TAKE_LEN). None = the record
/// has no trigger and its window was placed again (`take::placed_part`): wait for READY once more.
/// `at` = `Setup::place` at the take.
pub fn screen_part<B: Bus>(
    bus: &mut B,
    setup: &Setup,
    rec: &RecordView,
    at: &mut Place,
    claim: &mut scope_core::readout::Claim<'_>,
) -> Option<Partial> {
    crate::take::placed_part(
        bus,
        &setup.record_acq(rec.split),
        setup.roll(),
        &take_window(&display_window(setup, rec)),
        at,
        claim,
    )
}

/// Screen read-out of the taken, READY record of lane `ch` (`screen_take`, `part` = `screen_part`):
/// the written screen points only. `trace` = the place of the trace in the picture of a held record
/// (`TakeRunner::held_trace`): the points are those of that picture; None = the record is not held
/// (or its window not INTERP): the points are those of the picture the display would draw of it,
/// their count is that of the nominal place.
/// `emit` gets the codes (`window::screen_points_cut`), `SCREEN_POINTS` - the `screen_cut` points;
/// returns their count. The caller then releases the record.
pub fn screen_readout<B: Bus>(
    bus: &mut B,
    setup: &Setup,
    rec: &RecordView,
    part: Partial,
    ch: ChannelId,
    trace: Option<scope_core::trig_align::HeldTrace>,
    emit: impl FnMut(i8),
) -> usize {
    use crate::window::TraceStart::{Nominal, Skip};
    let (win, acq) = (display_window(setup, rec), setup.record_acq(rec.split));
    let record = part.samples(&acq);
    let (skip, tail) = screen_cut(setup, rec, part, trace);
    let points = scope_core::window::SCREEN_POINTS;
    let start = match trace {
        Some(trace) => trace.known_skip(&win, &acq, record).map_or(Nominal, Skip),
        None => cold::running_start(bus, setup, rec, &acq),
    };
    crate::window::screen_points_cut(
        bus,
        ch,
        setup.place(rec).single(),
        &win,
        record,
        crate::window::ScreenCut { points, skip, tail, start },
        emit,
    );
    points - skip - tail
}

/// `start_at_mean` for a setup without a relative trigger level, or with no mean read yet.
pub fn start<B: Bus>(bus: &mut B, cal: &Cal, setup: &Setup) -> scope_core::fe::Fe {
    start_at_mean(bus, cal, setup, [0; 2])
}

/// Trigger Force (HDS300 manual Trigger 'Force: forcibly generates a trigger signal, mainly used in
/// Normal and Single'): the cmd_force strobe (register 0x30, data ignored).
pub fn force<B: Bus>(bus: &mut B) {
    bus.strobe(regs::CMD_FORCE);
}

/// RUN/STOP key, scope running -> stopped (manual 'Stop: stop collecting waveform data'): the
/// read-out keeps serving the newest finished record. In deep mode there is one only while no
/// record is in flight: `Acquire::finish_stop` calls this while the read-out owns a finished
/// record, or after its time limit.
///
/// Abandon form (`stop_abandons`): RUN 0, CMD_RUN_HOLD, STOP_REQ 1: `run` falls while there is no
/// stop request, so the record in flight is dropped, also one that has its trigger; the STOP_REQ 1
/// write then finds no record in flight and the status says stopped. The read-out serves the last
/// finished record without a wait for the elements after the trigger. Not CMD_ARM: that applies the
/// pending settings and clears the Single hold. Otherwise (deep, roll): STOP_REQ 1 first, then RUN
/// 0, CMD_RUN_HOLD: only the stop rules govern (a finished deep record stays whole, one in flight
/// ends at once with what was written, without an element there is no record; the live record of a
/// roll stays readable). Segmented: the
/// abandon form, then the hold shows the newest finished segment (SEG_SEL = SEG_COUNT - 1, read
/// after the abandon: the count is final; a hold take of SEG_SEL >= SEG_COUNT would give no
/// record).
pub fn stop<B: Bus>(bus: &mut B, setup: &Setup) {
    if stop_abandons(setup) {
        bus.set(regs::RUN, 0);
        bus.strobe(regs::CMD_RUN_HOLD);
        bus.set(regs::STOP_REQ, 1);
        if setup.acq().derive().segments() > 1 {
            let finished = segment_count(bus);
            bus.set(regs::SEG_SEL, newest_segment(u32::from(finished)));
        }
    } else {
        bus.set(regs::STOP_REQ, 1);
        bus.set(regs::RUN, 0);
        bus.strobe(regs::CMD_RUN_HOLD);
    }
}

/// RUN/STOP key, stopped -> running, without rewriting the setup (unchanged while stopped); in
/// Single this arms one more record (one record, then hold). The order of STOP_REQ 0 and
/// CMD_RUN_HOLD against `start` has no effect in the FPGA: CMD_RUN_HOLD ends only the read-out
/// (`fpga/scope` module `readout`, `end`), the recorder does not see it; STOP_REQ 1 -> 0 restarts
/// the recorder, and CMD_ARM, last in both, restarts it again and ends the read-out too (module
/// `slot_manager`, `restart`).
pub fn resume<B: Bus>(bus: &mut B) {
    bus.set(regs::RUN, 1);
    bus.strobe(regs::CMD_RUN_HOLD);
    bus.set(regs::STOP_REQ, 0);
    bus.strobe(regs::CMD_ARM);
}

/// RUN/STOP key (or a finished Single re-armed) on the shown setup `shown`: a held record whose
/// split `split` (`RecordView::split`) is not that of h_pos (panned past its range) re-arms with
/// the split of h_pos: the record shape (PRE, POST) of `shown`, then `resume` (CMD_ARM applies
/// them). `split` follows. Segmented: SEG_SEL back to the newest segment of the new sequence (a
/// step or a STOP moved it), as `start`.
pub fn resume_setup<B: Bus>(bus: &mut B, shown: &Setup, split: &mut i16) {
    resume_prepare(bus, shown, split);
    resume_segments(bus, shown.acq().derive().segments());
}

/// The setup part of `resume_setup`: the record shape where the split changes, written (applied by
/// the next CMD_ARM;
/// nothing runs yet).
pub fn resume_prepare<B: Bus>(bus: &mut B, shown: &Setup, split: &mut i16) {
    let acq = shown.acq();
    if i32::from(*split) != acq.split {
        acq.derive().regs.write(bus);
        *split = acq.split_i16();
    }
}

/// `resume` of a sequence of `segments` segments: SEG_SEL to the newest one first (1 = no segments:
/// untouched).
pub fn resume_segments<B: Bus>(bus: &mut B, segments: u32) {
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

/// Time of the trigger of `segment` (the shown one of a held sequence) after segment 0's in core
/// clocks of 8 ns (0x54-0x56 SEG_TIME, 40 bits; segment 0 = 0). No take. The rows keep the moment
/// of the last SEG_SEL write (`fpga/scope` module `facade`, `_segment_time`), and the one of
/// `start` came before the segment finished: so SEG_SEL is written again first.
pub fn segment_time_clocks<B: Bus>(bus: &mut B, segment: u8) -> u64 {
    bus.set(regs::SEG_SEL, u16::from(segment));
    bus.read_wide(regs::SEG_TIME)
}

/// Select segment `k` of a held segmented record (playback through the held-record path): SEG_SEL =
/// k, the read-out's claim released, a hold take (it reads the ring SEG_SEL), and the caller bumps
/// the record generation once (`Acquire::select_segment`), so the take run in flight aborts and
/// spans, measure, FFT, decode and CSV take segment k with no new buffer. No CMD_ARM: the held
/// sequence stays. False (nothing written) when `k` is not a finished segment (>= SEG_COUNT).
/// `held` = `held` of the shown setup, checked by the caller.
pub fn select_segment<B: Bus>(
    bus: &mut B,
    k: u8,
    claim: &mut scope_core::readout::Claim<'_>,
) -> bool {
    if k >= segment_count(bus) {
        return false;
    }
    bus.set(regs::SEG_SEL, u16::from(k));
    crate::window::release(bus, claim);
    crate::window::take(bus, claim);
    true
}

/// Horizontal-position-only change from the shown setup `shown` to `user` (fw restart_with; `held`
/// = `held`, `stopped` = the RUN/STOP state): the h_pos_ps both have from now on. A running roll
/// ignores h_pos: that of `user`. A running record: None (the caller restarts it). A held record
/// keeps the split it was recorded with: user h_pos clamps to that record's own range
/// at the time base it is looked at with (`Window::pan_range_ps`; a held roll:
/// `Window::roll_range_ps`). Nothing is written: the record shape stays until `resume_setup`, and
/// the next take writes the window of the result.
// Use: a restart after a settings change (key, menu, remote message).
#[cfg_attr(target_os = "none", optimize(size))]
pub fn pan(shown: &Setup, user: &Setup, held: bool, rec: &RecordView) -> Option<i64> {
    let acq = shown.record_acq(rec.split);
    // the SHOWN timebase with the USER's sweep / XY (not `Setup::roll`)
    let roll = acq.roll(user.sweep, user.xy);
    if roll && !rec.stopped {
        return Some(user.h_pos_ps);
    }
    if !held {
        return None;
    }
    let (lo, hi) = if roll {
        Window::roll_range_ps(&acq)
    } else {
        Window::pan_range_ps(&acq, rec.picture_tb(acq.tb))
    };
    Some(user.h_pos_ps.clamp(lo, hi))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fpga_model::{Behaviour, RegFile, Status, Written};
    use scope_core::acq::{Depth, Sweep};
    use scope_core::timebase::Tb;

    impl Behaviour for RollRecord {
        /// The record contract: a FIFO word holds one sample of each channel, in SINGLE two samples
        /// of the one channel, the low byte first; the window point p of the test is stale
        /// (`stale_point`) or written.
        fn read(&mut self, reg: u8, _: &Written) -> Option<u16> {
            assert_eq!(reg, regs::addr::RECORD_FIFO, "the read-out pops the FIFO only");
            let code = |p: usize| if self.stale_point[p] { 100u16 } else { 1 };
            let word = if self.single {
                code(2 * self.pops) | code(2 * self.pops + 1) << 8
            } else {
                code(self.pops)
            };
            self.pops += 1;
            Some(word)
        }
    }

    impl Behaviour for Recorder {
        /// The stop rules of the record contract (normal mode): run 1 -> 0 without a stop request
        /// drops the record in flight; a stop request cuts a deep record at once (done_any), leaves
        /// a roll record alone, finishes a triggered normal record (it stays in flight until its
        /// FINISH, the test ends it) and drops a normal record without its trigger, AUTO included.
        fn write(&mut self, reg: u8, value: u16, _: &Written) {
            match reg {
                regs::addr::RUN => {
                    let falling = self.run && value == 0 && !self.stop_req;
                    self.run = value != 0;
                    if falling {
                        self.filling = false;
                    }
                }
                regs::addr::STOP_REQ => {
                    self.stop_req = value != 0;
                    if self.stop_req && self.filling && !self.roll {
                        if self.deep {
                            (self.filling, self.done_any) = (false, true);
                        } else if !self.trig_got {
                            self.filling = false;
                        }
                    }
                }
                regs::addr::ROLL => self.roll = value != 0,
                _ => {}
            }
        }
        /// `stopped` (record contract) = a stop request and no record in flight that can still
        /// finish; a roll record never finishes, so it does not hold `stopped` back.
        fn read(&mut self, reg: u8, _: &Written) -> Option<u16> {
            assert_eq!(reg, regs::addr::STATUS);
            let stopped = if self.stop_req && (!self.filling || self.roll) {
                regs::status::STOPPED
            } else {
                0
            };
            Some(stopped | if self.done_any { regs::status::DONE_ANY } else { 0 })
        }
    }

    /// A held roll record (STOPPED, no DONE_ANY) is taken again; a triggered hold with no record is
    /// not.
    #[test]
    fn take_record_follows_the_roll_of_the_setup() {
        let roll =
            Setup { tb: scope_core::acq::ROLL_FROM_TB, sweep: Sweep::Auto, ..Setup::default() };
        for (setup, taken) in [(roll, true), (Setup { tb: Tb::Ms20, ..roll }, false)] {
            let mut bus = RegFile::with(Status::ready(regs::status::STOPPED));
            assert_eq!(
                take_record(
                    &mut bus,
                    &setup,
                    &RecordView::STOPPED,
                    &mut scope_core::readout::test_claim(scope_core::readout::Holder::Console)
                ),
                taken,
                "{setup:?}"
            );
            assert_eq!(bus.writes_to(regs::addr::CMD_TAKE) > 0, taken, "{setup:?}");
        }
    }

    /// A triggered, still filling Normal record. Slot mode (abandon form) reads STOPPED on the
    /// first status read and is held; deep mode (one store, STOP_REQ first) too: the recorder cuts
    /// the record at the stop request, DONE as far as written (done_any 1 on that read); roll holds
    /// at once.
    #[test]
    fn stop_holds_on_the_first_status_read_except_in_deep_mode() {
        let cal = Cal::parse(TABLE).unwrap();
        let slot = Setup { sweep: Sweep::Normal, ..Setup::default() };
        let deep = Setup { depth: Depth::K32, ..slot };
        let roll =
            Setup { tb: scope_core::acq::ROLL_FROM_TB, sweep: Sweep::Auto, ..Setup::default() };
        assert!(!slot.acq().derive().deep() && !slot.roll());
        assert!(deep.acq().derive().deep() && !deep.roll());
        assert!(roll.roll());
        for (setup, abandons, held_first_read) in
            [(slot, true, true), (deep, false, true), (roll, false, true)]
        {
            let mut bus = RegFile::with(Recorder::new());
            bus.deep = setup.acq().derive().deep();
            start(&mut bus, &cal, &setup);
            if setup == roll {
                bus.filling = true; // the scan fill (no trigger)
            } else {
                bus.fill_triggered();
            }
            assert!(
                !held(&RecordView::RUNNING, &setup, bus.read_row(regs::STATUS)),
                "{setup:?}: running"
            );
            assert_eq!(stop_abandons(&setup), abandons, "{setup:?}");
            stop(&mut bus, &setup);
            // one display pass = one status read
            let status = bus.read_row(regs::STATUS);
            assert_eq!(held(&RecordView::STOPPED, &setup, status), held_first_read, "{setup:?}");
            if bus.deep {
                assert!(
                    status & regs::status::DONE_ANY != 0,
                    "deep: the cut record is DONE on the first status read"
                );
                assert!(!bus.filling, "deep: the record in flight ended at the stop request");
            }
            bus.filling = false; // the record in flight ended
            assert!(
                held(&RecordView::STOPPED, &setup, bus.read_row(regs::STATUS)),
                "{setup:?}: idle"
            );
            // without the key (AUTO / Normal) a stopped status alone is no hold
            assert!(
                !held(&RecordView::RUNNING, &setup, bus.read_row(regs::STATUS)),
                "{setup:?}: key not pressed"
            );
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
        assert!(!bus.filling, "RUN 1 -> 0 before the stop request drops the roll record too");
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
        // identity mapping: codes are screen pixels (V/div in the front-end gain, position in the
        // offset DAC)
        for (off, scale, pos) in [
            (regs::addr::XY_OFF_CH1, regs::addr::XY_SCALE_CH1, regs::addr::XY_POS_CH1),
            (regs::addr::XY_OFF_CH2, regs::addr::XY_SCALE_CH2, regs::addr::XY_POS_CH2),
        ] {
            assert_eq!(
                (last(&bus, off), last(&bus, scale), last(&bus, pos)),
                (Some(0), Some(0x400), Some(0))
            );
        }
        let at = |r: u8| bus.writes().iter().position(|w| w.0 == r).unwrap();
        assert!(
            at(regs::addr::XY_POS_CH2) < at(regs::addr::XY_ON)
                && at(regs::addr::XY_ON) < at(regs::addr::RUN),
            "rows, then xy_on, then run"
        );
    }

    #[test]
    fn start_writes_every_block_then_runs() {
        let cal = Cal::parse(TABLE).unwrap();
        let setup = Setup::default();
        let mut bus = RegFile::default();
        start(&mut bus, &cal, &setup);
        let pos = |r: u8| {
            bus.writes()
                .iter()
                .position(|w| w.0 == r)
                .unwrap_or_else(|| panic!("reg {r:#04x} not written"))
        };
        // Every block written, in block order.
        let order = [
            regs::addr::FE_CH1,
            regs::addr::GAIN_A,
            regs::addr::CH_ENABLE,
            regs::addr::RING_LOG2,
            regs::addr::PRE,
            regs::addr::POST,
            regs::addr::TRIG_HI_CH1,
            regs::addr::TRIG_SWEEP,
            regs::addr::XY_SCALE_CH1,
            regs::addr::XY_ON,
        ];
        for w in order.windows(2) {
            assert!(pos(w[0]) < pos(w[1]), "{:#04x} before {:#04x}", w[0], w[1]);
        }
        // No generator register touched: a restart keeps the output (generator block 0x80..0x8F).
        for (r, _) in bus.writes() {
            assert!(
                !(regs::addr::GEN_ON..=regs::addr::GEN_OFFSET).contains(&r),
                "start wrote gen reg {r:#04x}"
            );
        }
        // No window: every take writes its own (window::write); a start writes no window row and
        // takes nothing.
        for r in [
            regs::addr::ZIP_M1,
            regs::addr::WIN_OFFSET,
            regs::addr::WIN_WORDS,
            regs::addr::CMD_TAKE,
            regs::addr::CMD_REWINDOW,
        ] {
            assert_eq!(
                bus.writes().iter().filter(|w| w.0 == r).count(),
                0,
                "start wrote row {r:#04x}"
            );
        }
        // Run sequence last: ROLL 0, STOP_REQ 0, RUN 1, the run/hold strobe, CMD_ARM.
        let w = bus.writes();
        let n = w.len();
        assert_eq!(
            w[n - 5..],
            [
                (regs::addr::ROLL, 0),
                (regs::addr::STOP_REQ, 0),
                (regs::addr::RUN, 1),
                (regs::addr::CMD_RUN_HOLD, 0),
                (regs::addr::CMD_ARM, 0)
            ]
        );
        // Each register of the run sequence only there.
        for r in [regs::addr::RUN, regs::addr::CMD_ARM, regs::addr::STOP_REQ] {
            assert_eq!(bus.writes().iter().filter(|w| w.0 == r).count(), 1);
        }
    }

    /// The ROLL rows a start of `s` writes.
    fn roll_rows(s: &Setup) -> Vec<u16> {
        let cal = Cal::parse(TABLE).unwrap();
        let mut bus = RegFile::default();
        start(&mut bus, &cal, s);
        bus.writes().iter().filter(|w| w.0 == regs::addr::ROLL).map(|w| w.1).collect::<Vec<_>>()
    }

    /// The default setup at the first roll timebase.
    fn roll_setup() -> Setup {
        Setup { tb: scope_core::acq::ROLL_FROM_TB, ..Setup::default() }
    }

    /// Roll case: AUTO at 50 ms/div writes ROLL 1; Normal there and the phase scan setup stay ROLL
    /// 0; a roll ignores h_pos.
    #[test]
    fn start_writes_roll_1_in_auto_at_the_roll_timebase_only() {
        let cal = Cal::parse(TABLE).unwrap();
        let roll = roll_setup();
        assert_eq!(roll_rows(&roll), [1]);
        // a roll ignores h_pos: the same rows (the record has no split, the window is written by
        // the take)
        let (mut moved, mut still) = (RegFile::default(), RegFile::default());
        start(&mut moved, &cal, &Setup { h_pos_ps: 3_000_000_000, ..roll });
        start(&mut still, &cal, &roll);
        assert_eq!(moved.writes(), still.writes(), "roll, h_pos ignored");
        assert_eq!(roll_rows(&Setup { sweep: Sweep::Normal, ..roll }), [0]);
        assert_eq!(roll_rows(&Setup { xy: true, ..roll }), [0]);
        let scan = crate::phase::scan_setup(&roll);
        assert!(!scan.roll(), "phase scan setup is non-roll");
        assert_eq!(roll_rows(&scan), [0]);
    }

    #[test]
    fn display_window_of_a_stopped_roll_pans_to_older_samples_and_a_triggered_one_is_unchanged() {
        let (setup, roll) = (Setup::default(), roll_setup());
        // display_window: stopped roll at h_pos 0 = the running picture (no jump at STOP); h_pos
        // pans to older samples.
        let acq = roll.acq();
        assert_eq!(display_window(&roll, &RecordView::STOPPED), Window::roll(&acq));
        let older =
            display_window(&Setup { h_pos_ps: 3_000_000_000, ..roll }, &RecordView::STOPPED);
        assert!(older.first() < Window::roll(&acq).first() && older.first() >= 0, "{older:?}");
        assert_eq!(
            display_window(&Setup { h_pos_ps: -3_000_000_000, ..roll }, &RecordView::STOPPED),
            Window::roll(&acq),
            "no newer than newest"
        );
        assert_eq!(
            display_window(&setup, &RecordView::STOPPED),
            Window::at(&setup.acq(), setup.h_pos_ps),
            "triggered unchanged"
        );
    }

    #[test]
    fn image_save_in_roll_writes_no_stop_request_and_a_triggered_one_stops() {
        let (setup, roll) = (Setup::default(), roll_setup());
        // Image save in roll writes no STOP_REQ (the fw stops only when shot_stops); triggered
        // still stops.
        for (s, stops) in [(roll, false), (setup, true)] {
            let mut bus = RegFile::default();
            if shot_stops(&s) {
                stop(&mut bus, &s);
            }
            assert_eq!(bus.writes().iter().any(|w| w.0 == regs::addr::STOP_REQ), stops, "{s:?}");
        }
    }

    /// A screenshot stops the recorder only where a stop cuts nothing: never for a deep record (one
    /// store, a stop request cuts the record in flight) nor in roll; every other (slot, triggered)
    /// setup stops. Over Depth::ALL.
    #[test]
    fn shot_never_stops_a_deep_record() {
        let mut deep_seen = 0;
        for depth in Depth::ALL {
            for ch_on in [[true, true], [true, false]] {
                for sweep in [Sweep::Auto, Sweep::Normal, Sweep::Single] {
                    for tb in [Tb::Ns5, Tb::Us10, Tb::Ms20, scope_core::acq::ROLL_FROM_TB] {
                        let mut s = Setup { depth, tb, sweep, ..Setup::default() };
                        s.ch[0].on = ch_on[0];
                        s.ch[1].on = ch_on[1];
                        let a = s.acq();
                        let want = !a.derive().deep() && !s.roll();
                        assert_eq!(shot_stops(&s), want, "{s:?}");
                        let mut bus = RegFile::default();
                        if shot_stops(&s) {
                            stop(&mut bus, &s);
                        }
                        assert_eq!(
                            bus.writes().iter().any(|w| w.0 == regs::addr::STOP_REQ),
                            want,
                            "{s:?}"
                        );
                        deep_seen += u32::from(a.derive().deep());
                    }
                }
            }
        }
        assert!(deep_seen > 0, "deep setups covered");
    }

    #[test]
    fn stop_then_resume_sequences() {
        // slot mode, triggered: the abandon form
        let mut bus = RegFile::default();
        stop(&mut bus, &Setup::default());
        assert_eq!(
            bus.writes(),
            [(regs::addr::RUN, 0), (regs::addr::CMD_RUN_HOLD, 0), (regs::addr::STOP_REQ, 1)],
            "hold first, then the stop request"
        );
        // deep mode and roll: the stop request first (the deep record is cut as far as written /
        // the scan record freezes)
        for setup in [
            Setup { depth: Depth::K32, ..Setup::default() },
            Setup { tb: scope_core::acq::ROLL_FROM_TB, ..Setup::default() },
        ] {
            let mut bus = RegFile::default();
            stop(&mut bus, &setup);
            assert_eq!(
                bus.writes(),
                [(regs::addr::STOP_REQ, 1), (regs::addr::RUN, 0), (regs::addr::CMD_RUN_HOLD, 0)],
                "stop request before the hold: {setup:?}"
            );
        }
        let mut bus = RegFile::default();
        resume(&mut bus);
        assert_eq!(
            bus.writes(),
            [
                (regs::addr::RUN, 1),
                (regs::addr::CMD_RUN_HOLD, 0),
                (regs::addr::STOP_REQ, 0),
                (regs::addr::CMD_ARM, 0)
            ],
            "run, release, arm"
        );
    }

    /// K4 (200 us/div, both channels, 250 samples/div, 12 divisions = 3000 samples = ZIP 10 over
    /// 300 columns; pan range +-2 div). STOP with the trigger at +5 div (split 750 = 1250 samples -
    /// the pan range of 500: trigger sample 4000 / 2 + 750 = 2750, pre 2750, post 4000 - 2750 - 1 =
    /// 1249), then h_pos 0 = across the pan limit: the shown setup keeps the record's split, h_pos
    /// clamps to the held record's own range (+1 div), the display window stays inside the held
    /// record with its trigger h_pos right of the centre, and nothing is written (no record shape
    /// row, no run / arm write, no window: the next take writes its own). RUN then writes the new
    /// shape (h_pos +1 div = inside the pan range: split 0, pre 2000, post 1999) before CMD_ARM,
    /// and the shown setup becomes the user's. A running record restarts (pan None); a running roll
    /// ignores h_pos.
    #[test]
    fn held_record_keeps_its_split_until_run() {
        let cal = Cal::parse(TABLE).unwrap();
        let div = Tb::Us200.ns() as i64 * 1000;
        let user0 =
            Setup { tb: Tb::Us200, h_pos_ps: 5 * div, sweep: Sweep::Normal, ..Setup::default() };
        let rec = user0.acq();
        let r = rec.derive().regs;
        assert_eq!((rec.split, rec.derive().trig_sample, r.pre, r.post), (750, 2750, 2750, 1249));
        let mut bus = RegFile::default();
        start(&mut bus, &cal, &user0);
        let pre_row =
            |bus: &RegFile| bus.writes().iter().rev().find(|w| w.0 == regs::addr::PRE).map(|w| w.1);
        assert_eq!(pre_row(&bus), Some(2750), "start writes the record shape of the split");
        stop(&mut bus, &user0);
        // h_pos across the pan limit on the held record
        let held = RecordView { split: rec.split_i16(), ..RecordView::STOPPED };
        let centred = Setup { h_pos_ps: 0, ..user0 };
        let h_pos_ps = pan(&user0, &centred, true, &held).expect("held record: pan");
        let user = Setup { h_pos_ps, ..user0 };
        assert_eq!(h_pos_ps, div, "h_pos clamps to the held record's range (+1 div)");
        assert_eq!(Window::pan_range_ps(&rec, rec.tb), (div, 5 * div));
        assert_eq!(
            user.record_acq(held.split).derive().trig_sample,
            rec.derive().trig_sample,
            "the held record's trigger sample"
        );
        let w = display_window(&user, &held);
        assert!(w.first() >= 0 && w.first() + w.span() as i32 <= 4000, "{w:?}");
        assert_eq!(
            rec.derive().trig_sample - w.first() - w.half_span() as i32,
            250,
            "trigger 1 div right of the centre"
        );
        // RUN: the new split, the record shape rows before CMD_ARM
        let mut split = held.split;
        let mut bus = RegFile::default();
        resume_setup(&mut bus, &user, &mut split);
        assert_eq!(split, 0, "the records to come have the split of h_pos");
        assert_eq!(
            (user.acq().split, user.acq().derive().regs.pre, user.acq().derive().regs.post),
            (0, 2000, 1999)
        );
        let at = |r: u8, v: u16| {
            bus.writes()
                .iter()
                .position(|&w| w == (r, v))
                .unwrap_or_else(|| panic!("{r:#04x} = {v}: {:?}", bus.writes()))
        };
        let order =
            [at(regs::addr::PRE, 2000), at(regs::addr::POST, 1999), at(regs::addr::CMD_ARM, 0)];
        assert!(order.windows(2).all(|p| p[0] < p[1]), "{order:?}");
        assert_eq!(
            bus.writes()[bus.writes().len() - 4..],
            [
                (regs::addr::RUN, 1),
                (regs::addr::CMD_RUN_HOLD, 0),
                (regs::addr::STOP_REQ, 0),
                (regs::addr::CMD_ARM, 0)
            ]
        );
        // RUN with the split of the record = resume
        let mut bus = RegFile::default();
        resume_setup(&mut bus, &user, &mut split);
        assert_eq!(
            bus.writes(),
            [
                (regs::addr::RUN, 1),
                (regs::addr::CMD_RUN_HOLD, 0),
                (regs::addr::STOP_REQ, 0),
                (regs::addr::CMD_ARM, 0)
            ]
        );
        // running: the caller restarts (the split follows h_pos); a running roll ignores h_pos
        let moved = Setup { h_pos_ps: 5 * div, ..user };
        assert_eq!(pan(&user, &moved, false, &RecordView::RUNNING), None);
        let roll =
            Setup { tb: scope_core::acq::ROLL_FROM_TB, sweep: Sweep::Auto, ..Setup::default() };
        let roll_moved = Setup { h_pos_ps: 50 * div, ..roll };
        assert_eq!(pan(&roll, &roll_moved, false, &RecordView::RUNNING), Some(50 * div));
        assert!(roll_moved.acq().split == 0);
    }

    /// One channel on, any accepted match of the ADC halves: the FPGA limits each half to its clamp
    /// words, then multiplies by gain / 1024 and rounds. Both halves reach both band thresholds.
    #[test]
    fn band_thresholds_are_reached_with_every_accepted_halves_trim() {
        use scope_core::acq::{TrigKind, TrigQual};
        use scope_core::fe::HalfMatch;
        let mut cal = Cal::parse(TABLE).unwrap();
        cal.gain = [[952; scope_core::fe::RANGE_INDICES]; 2];
        let max = scope_core::selfcal::HALF_TRIM_MAX as i16;
        for (src, trim, level, band, invert) in [ChannelId::Ch1, ChannelId::Ch2]
            .into_iter()
            .flat_map(|s| (-max..=max).map(move |t| (s, t)))
            .flat_map(|(s, t)| [-100, 0, 100].map(|l| (s, t, l)))
            .flat_map(|(s, t, l)| [0, 3].map(|b| (s, t, l, b)))
            .flat_map(|(s, t, l, b)| [false, true].map(|i| (s, t, l, b, i)))
        {
            cal.halves = [HalfMatch::measured(HalfMatch::ONE as i16, trim); 2];
            let mut setup = Setup { trig_source: src, trig_level_px: level, ..Setup::default() };
            setup.ch[src.other().index()].on = false;
            setup.ch[src.index()].invert = invert;
            setup.trig_qual = TrigQual { kind: TrigKind::Window, band, ..TrigQual::EDGE };
            let mut bus = RegFile::default();
            let fe = start(&mut bus, &cal, &setup);
            let rows = match src {
                ChannelId::Ch1 => [regs::addr::TRIG_HI_CH1, regs::addr::TRIG_LO_CH1],
                ChannelId::Ch2 => [regs::addr::TRIG_HI_CH2, regs::addr::TRIG_LO_CH2],
            };
            let [hi, lo] = rows.map(|r| i32::from(bus.written().or(r, 0) as i8));
            let what = (src, trim, level, band, invert);
            assert_eq!(hi - lo, i32::from(scope_core::acq::band_codes(band)), "width {what:?}");
            for g in 0..2 {
                let gain = i32::from(fe.gain[g] as i16);
                let code = |clamp: u16| (i32::from(clamp as i16) * gain + 512) >> 10;
                let ends = [code(fe.clamp_hi[g]), code(fe.clamp_lo[g])];
                assert!(ends[0].max(ends[1]) >= hi, "hi {hi} {ends:?} {what:?}");
                assert!(ends[0].min(ends[1]) <= lo, "lo {lo} {ends:?} {what:?}");
            }
        }
    }

    /// One channel on, any accepted match of the ADC halves, absolute level or level + mean: the
    /// threshold that arms the edge trigger lies within the codes both halves reach, the other one
    /// is the level; where every code is reached the hysteresis is the full one.
    #[test]
    fn edge_trigger_arms_with_every_accepted_halves_trim() {
        use scope_core::acq::{MEAN_DEAD_BAND, Slope, TRIG_HYST};
        use scope_core::fe::HalfMatch;
        let mut cal = Cal::parse(TABLE).unwrap();
        cal.gain = [[952; scope_core::fe::RANGE_INDICES]; 2];
        let max = scope_core::selfcal::HALF_TRIM_MAX as i16;
        for (trim, level, slope, mean) in (-max..=max)
            .flat_map(|t| (-100..=100).map(move |l| (t, l)))
            .flat_map(|(t, l)| Slope::ALL.map(|s| (t, l, s)))
            .flat_map(|(t, l, s)| [None, Some(-10), Some(10)].map(|m| (t, l, s, m)))
        {
            cal.halves = [HalfMatch::measured(HalfMatch::ONE as i16, trim); 2];
            let ac = mean.unwrap_or(0);
            let mut setup =
                Setup { slope, trig_level_px: i32::from(level - ac), ..Setup::default() };
            setup.trig_ac = mean.is_some();
            setup.ch[1].on = false;
            let mut bus = RegFile::default();
            let top = start_at_mean(&mut bus, &cal, &setup, [ac; 2]).top_code();
            let [hi, lo] = [regs::addr::TRIG_HI_CH1, regs::addr::TRIG_LO_CH1]
                .map(|r| i16::from(bus.written().or(r, 0) as i8) + ac);
            let what = (trim, level, slope, mean, top);
            assert!(hi <= top && lo >= -top, "{hi} {lo} {what:?}");
            let end = if mean.is_some() { top - MEAN_DEAD_BAND } else { top };
            // a level + mean past the end is held at the end (an AC level of +- 100 at top 103)
            let level = if mean.is_some() { level.clamp(-end, end) } else { level };
            assert_eq!(if slope == Slope::Rising { hi } else { lo }, level, "{what:?}");
            let room = (end - if slope == Slope::Rising { -level } else { level }).max(0);
            assert_eq!(hi - lo, room.min(TRIG_HYST), "{what:?}");
        }
    }

    #[test]
    fn trigger_follows_source_position() {
        let mut setup = Setup::default();
        setup.ch[1].pos = 10;
        setup.trig_source = scope_core::channel::ChannelId::Ch2;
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

    /// Count and codes of the screen read-out of channel 1 of a roll record of `setup`; the window
    /// point p is stale where `stale[p]` (code 100, else 1).
    fn roll_readout(
        setup: &Setup,
        rec: &RecordView,
        take_len: u16,
        stale: &[bool],
    ) -> (usize, std::vec::Vec<i8>) {
        let mut bus = RegFile::with(RollRecord {
            stale_point: stale.to_vec(),
            single: setup.place(&crate::tests::started(setup)).single(),
            pops: 0,
        });
        let mut codes = std::vec::Vec::new();
        let count = screen_readout(
            &mut bus,
            setup,
            rec,
            Partial::Roll { take_len },
            ChannelId::Ch1,
            None,
            |c| codes.push(c),
        );
        (count, codes)
    }

    /// A running roll read-out gives the written screen points only (the right part of the full
    /// read-out, no stale code); take_len 0 = none, a full
    /// record = 600; non-roll = 600.
    #[test]
    fn screen_readout_of_a_running_roll_is_the_written_part() {
        use scope_core::{
            acq::{Depth, ROLL_FROM_TB},
            window::{SCREEN_POINTS, TakenRecord},
        };
        for depth in [Depth::K4, Depth::K32, Depth::K64] {
            let mut setup = Setup { tb: ROLL_FROM_TB, depth, ..Default::default() };
            setup.ch[0].on = true;
            let acq = setup.acq();
            assert!(setup.roll());
            let win = display_window(&setup, &RecordView::RUNNING);
            let (span, n) = (i64::from(win.span()), win.win_len as usize);
            let full = i64::from(acq.depth.samples());
            let mut partial = 0;
            for take_len in [0u16, 1, 100, 1000, 0x4000, 0xFFFF] {
                let stale = full - i64::from(acq.roll_filled(take_len)) - i64::from(win.first());
                // a SINGLE word holds two points: one more word than points when the count is odd
                let stale_point: std::vec::Vec<bool> =
                    (0..n as i64 + 1).map(|p| p * span < stale.clamp(0, span) * n as i64).collect();
                let (count, codes) =
                    roll_readout(&setup, &RecordView::RUNNING, take_len, &stale_point);
                assert_eq!(codes.len(), count, "{depth:?} take_len {take_len}");
                assert!(!codes.contains(&100), "{depth:?} take_len {take_len}: stale code emitted");
                assert!(codes.iter().all(|&c| c == 1), "{depth:?} take_len {take_len}");
                let part = Partial::Roll { take_len };
                assert_eq!(
                    screen_cut(&setup, &RecordView::RUNNING, part, None),
                    (SCREEN_POINTS - count, 0)
                );
                match take_len {
                    0 => assert_eq!(count, 0),
                    0xFFFF if depth != Depth::K64 => {
                        assert_eq!(count, SCREEN_POINTS);
                    }
                    _ => {}
                }
                partial += u32::from(count > 0 && count < SCREEN_POINTS);
            }
            assert!(partial > 0, "{depth:?}: no partial case covered");
            let triggered = Setup { tb: Tb::Ns5, ..setup };
            assert!(!triggered.roll());
            // not roll: never a roll part; a complete record (all elements, the trigger element in
            // the middle) leaves nothing out
            let a = triggered.acq().derive().regs;
            let elems = (a.samples / a.sample_dom()) as u16;
            let complete =
                TakenRecord { len: elems, start: 0, reference: elems / 2, triggered: true };
            let part = Partial::of(&triggered.acq(), triggered.roll(), || complete);
            assert!(!matches!(part, Partial::Roll { .. }), "{part:?}");
            assert_eq!(screen_cut(&triggered, &RecordView::RUNNING, part, None), (0, 0));
            // the window at the end of the record: the trace ends at the last sample, the read-out
            // goes on to 600 points (a complete SINGLE deep record counts without its last sample,
            // `TakenRecord::samples`)
            let acq = triggered.acq();
            let centre = display_window(&triggered, &RecordView::RUNNING);
            let to_end = centre.first() + centre.span() as i32 - acq.depth.samples() as i32;
            let end = Setup {
                h_pos_ps: i64::from(to_end) * acq.derive().sample_ps() as i64,
                ..triggered
            };
            let win = display_window(&end, &RecordView::RUNNING);
            assert!(win.interp_source().is_some() && end.acq() == acq, "{win:?}");
            assert!(part.mask(&acq, &win).1 > 0, "{win:?}");
            if part.samples(&acq).hi == acq.depth.samples() {
                assert_eq!(screen_cut(&end, &RecordView::RUNNING, part, None), (0, 0), "{win:?}");
            }
        }
    }

    /// The read-out rows of a taken record of `len` elements.
    struct TakeLength(u16);

    impl Behaviour for TakeLength {
        fn read(&mut self, reg: u8, _: &Written) -> Option<u16> {
            Some(if reg == regs::addr::TAKE_LEN { self.0 } else { 0 })
        }
    }

    /// STOP soon after the start of a roll: the read-out of the held record sends the points the
    /// display draws (`Partial::mask`), panned or not, and no stale code; a roll that filled its
    /// record sends 600.
    #[test]
    fn screen_readout_of_a_held_roll_is_what_the_display_draws() {
        use scope_core::{
            acq::{Depth, ROLL_FROM_TB},
            window::SCREEN_POINTS,
        };
        let held = RecordView::STOPPED;
        let mut partial = 0;
        for (depth, both) in
            [Depth::K4, Depth::K32, Depth::K64].into_iter().flat_map(|d| [(d, false), (d, true)])
        {
            let mut shown = Setup { tb: ROLL_FROM_TB, depth, ..Setup::default() };
            (shown.ch[0].on, shown.ch[1].on) = (true, both);
            let acq = shown.acq();
            for h_pos_ps in [0, Window::pan_range_ps(&acq, acq.tb).1 / 2] {
                let setup = Setup { h_pos_ps, ..shown };
                assert!(setup.roll());
                let win = display_window(&setup, &held);
                let n = usize::from(win.win_len);
                for take_len in [0u16, 1, 100, 1000, 0x4000, 0xFFFF] {
                    let what = (depth, both, h_pos_ps, take_len);
                    let mut claim =
                        scope_core::readout::test_claim(scope_core::readout::Holder::Console);
                    let part = screen_part(
                        &mut RegFile::with(TakeLength(take_len)),
                        &setup,
                        &held,
                        &mut setup.place(&held),
                        &mut claim,
                    );
                    let part = part.expect("a roll record has no trigger to wait for");
                    let record = setup.record_acq(held.split);
                    let mut bus = RegFile::with(TakeLength(take_len));
                    let display = crate::take::read_part(&mut bus, &record, true);
                    assert_eq!(part, display, "{what:?}");
                    let (empty, tail) = display.mask(&record, &win);
                    assert_eq!(tail, 0, "{what:?}");
                    // a SINGLE word holds two points: one more word than points when the count is
                    // odd
                    let stale: std::vec::Vec<bool> = (0..=n).map(|p| p < empty as usize).collect();
                    let (count, codes) = roll_readout(&setup, &held, take_len, &stale);
                    let drawn = (0..SCREEN_POINTS).filter(|k| !stale[k * n / SCREEN_POINTS]);
                    assert_eq!(count, drawn.count(), "{what:?}");
                    assert_eq!(codes, std::vec![1i8; count], "{what:?}: a stale code");
                    let (skip, end) = screen_cut(&setup, &held, part, None);
                    assert_eq!(SCREEN_POINTS - skip - end, count, "{what:?}: DATALEN");
                    if acq.roll_filled(take_len) == acq.depth.samples() {
                        assert_eq!(count, SCREEN_POINTS, "{what:?}: a full record");
                    }
                    partial += usize::from(count > 0 && count < SCREEN_POINTS);
                }
            }
        }
        assert!(partial > 0, "no partial case covered");
    }

    /// Read-out bus of a roll record: window point p pops 100 when it lies in the stale part (p x
    /// span < stale x win_len, stale = samples before the written tail), else 1; `single` = a
    /// SINGLE record (two points in a word).
    struct RollRecord {
        stale_point: std::vec::Vec<bool>,
        single: bool,
        pops: usize,
    }

    use crate::test_record::TABLE;

    /// The recorder's stop rules as a bus (the record contract, evaluated after every write: the
    /// writes are clocks apart). `filling` = a record in flight (triggered, `trig_got`, Normal
    /// sweep), set by the test.
    struct Recorder {
        run: bool,
        stop_req: bool,
        roll: bool,
        filling: bool,
        trig_got: bool,
        /// deep mode (one store, AcqDerived::deep) and the done_any status bit
        deep: bool,
        done_any: bool,
    }

    impl Recorder {
        fn new() -> Self {
            Recorder {
                run: false,
                stop_req: false,
                roll: false,
                filling: false,
                trig_got: false,
                deep: false,
                done_any: false,
            }
        }
        /// A record in flight with the trigger seen (the post-trigger part still filling).
        fn fill_triggered(&mut self) {
            (self.filling, self.trig_got) = (true, true);
        }
    }
}
