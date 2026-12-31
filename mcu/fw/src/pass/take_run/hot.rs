//! The parts that run in every pass or take: `mcu/fw/memory.x` places each module of this name in
//! the fast flash.
use super::*;

/// The decode job's key now, or why there is none (the conditions live in `decode::job::want`,
/// shared with `DECODE?`). The held check reads the bus only when every earlier condition holds.
/// With Measure > Decode List on, or while the UART rate is searched, a held key becomes the event
/// list's whole-record key of the record's written part (`listing_key`).
pub(crate) fn decode_want(
    fpga: &mut impl fpgamap::Bus,
    acq: &AcqState,
) -> Result<scope_core::decode::job::Key, scope_core::decode::job::Idle> {
    let setup = acq.app.acq_setup();
    let rec = acq.acquire.engine.record();
    let key = scope_core::decode::job::want(
        acq.app.settings().decode(),
        acq.loop_hold.held(),
        setup.as_ref(),
        &rec,
        |setup| acq.acquire.engine.held(&mut *fpga, setup),
    )?;
    match setup {
        Some(s) if !key.live() && (acq.app.settings().decode_list() || acq.decode.finds_baud()) => {
            Ok(listing_key(fpga, key, s, rec.split))
        }
        _ => Ok(key),
    }
}

/// The event list's key of a held record `key` of `s` (pre/post split `split`): the whole record
/// but for the samples outside its written part (decode::job::Key::listing_part). The part is read
/// as the display's take reads it (fpgamap take::read_part): a cut deep record or a roll record,
/// running or held, holds stale samples outside it.
fn listing_key(
    fpga: &mut impl fpgamap::Bus,
    key: scope_core::decode::job::Key,
    s: &scope_core::setup::Setup,
    split: i16,
) -> scope_core::decode::job::Key {
    let a = s.record_acq(split);
    let written = fpgamap::take::read_part(fpga, &a, s.roll()).samples(&a);
    key.listing_part(a.depth, (written.lo, written.hi))
}

/// What the loop run that starts now reads: the FFT take, and the decode read of the job's key
/// `want` (`run_take`: held until Done, RUN paced; dropped on an FFT run by `start`). While a
/// screenshot holds the recorder every take answers the record it holds: a live key stays, but
/// reads nothing, or the decode log would list that record again.
pub(crate) fn loop_reads(
    acq: &mut AcqState,
    want: Option<scope_core::decode::job::Key>,
    ms: u32,
) -> RunReads {
    let fft = loop_fft_take(acq);
    let shot_hold = acq.acquire.engine.run_state() == fpgamap::acquire::RunState::ShotHold;
    let yields = shot_hold || fft.is_some() && acq.take_loop.decode_granted;
    // The decode thresholds of the newest finished run are codes of its channel settings
    if let (Some(was), Some(now)) = (acq.take_run.shown_setup(), acq.app.acq_setup()) {
        if was.ch != now.ch {
            acq.decode.drop_thresholds();
        }
    }
    let decode = acq.decode.run_take(want, ms, yields);
    acq.take_loop.decode_granted = decode.is_some();
    RunReads {
        fft,
        // The FFT take goes on every run and `start` drops the decode read of a run that carries
        // it: only a run that may keep the last FFT result gets its decode read done
        may_keep: decode.is_some(),
        defer: acq.take_run_tuning().defer_mode != DeferMode::Off,
        decode,
    }
}

/// The start of the next take run (`pass_loop_tick` got a Start action): set the run's views, start
/// it, chain its first take. Not named pass_*: once per run start, with its own row in
/// mcu/fw/memory.x. Own frame.
#[inline(never)]
pub(super) fn loop_start(
    p: &mut TakeRunPass<'_>,
    want: Result<scope_core::decode::job::Key, scope_core::decode::job::Idle>,
) {
    if p.acq.acquire.readout().refusing(scope_core::readout::Holder::TakeLoop).is_some() {
        return;
    }
    let acq = &mut *p.acq;
    let rec = acq.acquire.engine.record();
    // a stop without a record of this acquisition: nothing to take until the next start
    if acq.app.acq_setup().is_some_and(|s| fpgamap::window::no_record(&mut *p.fpga, s.roll(), &rec))
    {
        return;
    }
    // FFT pacing: the FFT take on every run (FFT rate = run rate; over a pending deferred compute
    // the run's FFT pops wait for it: fpgamap::take_run FftWait); a run with the decode read keeps
    // the last result when `start` can (same setup / take / window / view), else it carries the
    // take too. The Math trace (CH menu page 2) is on span lane 2 of this run when on
    let u = acq.app.settings();
    let math = scope_core::chan_math::OpChoice::of(u.math_packed());
    acq.take_run.set_math(
        math,
        scope_core::channel::ChannelId::each(|c| u.probe(c).factor()),
        acq.app.runs_measure_math(),
    );
    // The HOR page 2 Hold mode of this run's finished frame (a change resets the held state)
    if u.trend_excludes_mask() {
        acq.take_run.hold().trend_ends_mask();
    }
    acq.take_run.set_hold(scope_core::hold::HoldMode::of(u.hold()));
    acq.take_run.hold().set_mask_paused(acq.app.bode().own_record());
    // Acquisition ETS (fpgamap hold_ets.rs): the bins live in the hold buffer (Hold is Normal then)
    acq.take_run.set_ets(u.ets());
    // Trend draws on span lane 2 (Measure > Auto > Trend); a switch resets lane 1's half of the
    // hold buffer
    acq.take_run.set_trend(u.trend());
    // Gain / Phase / Delay and the Bode sweep: the measure reads bin the generator tone
    // (scope_core::tone)
    acq.take_run.set_tone(acq.app.tone_uhz(p.pair_asked));
    let reads = loop_reads(acq, want.ok(), p.ms);
    let started = acq.take_run.start(
        &mut *p.fpga,
        RunRecord { setup: acq.app.acq_setup().as_ref(), view: acq.acquire.engine.record() },
        reads,
        p.ms,
        scope_core::readout::Holder::TakeLoop,
    );
    // a frame still owed stays owed across this start (ping-pong spans); drops are counted at
    // `finished`
    acq.take_loop.uploaded(false, acq.take_run.take_span_drops());
    acq.take_loop.started(p.ms, started);
    // the new run's CMD_TAKE in this pass when it fits (app::take_loop::take_at_start). A run-mode
    // take answers the first record DONE after it (the readout block marks the slot), so a take one
    // pass later can miss a record and wait a whole record period.
    let next = acq.take_run.step_tag();
    p.note_time();
    if app::take_loop::take_at_start(
        started.is_ok(),
        next,
        p.diag.pass_sh_us,
        PASS_BUDGET_US,
        p.diag.step_costs.est_us(next),
    ) {
        let t0 = p.clock.now_cycles();
        p.poll();
        p.step_done(next, t0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console_cmd::host_harness::fpga;
    use scope_core::acq::{Depth, ROLL_FROM_TB};
    use scope_core::decode::job::Key;
    use scope_core::record_view::RecordView;
    use scope_core::setup::Setup;

    /// A roll record that stopped with TAKE_LEN 100 lists the samples it wrote, not the whole
    /// record (the rest is data of an earlier fill).
    #[test]
    fn a_stopped_roll_lists_its_filled_samples() {
        let mut s = Setup { tb: ROLL_FROM_TB, depth: Depth::K8, ..Setup::default() };
        s.ch[0].on = true;
        assert!(s.roll());
        let a = s.record_acq(0);
        let mut bus = fpga();
        bus.ungated().0.rows.answer(fpgamap::regs::TAKE_LEN.addr(), 100);
        let filled = a.roll_filled(100);
        assert!(0 < filled && filled < a.depth.samples(), "a part-filled record");
        let win = scope_core::setup::display_window(&s, &RecordView::STOPPED);
        let key = Key::new(1, scope_core::decode::menu::DEFAULT, win, 0);
        let depth = a.depth.samples();
        assert_eq!(
            listing_key(&mut bus, key, &s, 0),
            key.listing_part(a.depth, (depth - filled, depth))
        );
    }
}
