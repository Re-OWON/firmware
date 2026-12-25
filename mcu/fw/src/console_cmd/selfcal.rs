//! Console domain handler: Self-cal and generator calibration (cold: memory.x slow block by module pattern).
use crate::pass::screen::ScanPage;
use crate::pass::selfcal::{CancelCause, selfcal_cancel};
use crate::pass::state::{AcqState, FileState, Pass, UiState};
use crate::pass::take_run::{scan_gate_now, scan_preempt};
use crate::{Hw, acquire};
use app::selfcal::NoStart;
use console::{Line, SelfcalCmd, lit, reply_lit};
use scope_core::channel::ChannelId;

/// Console lines of self-cal and the capture phase.
#[inline(never)]
pub(super) fn console_selfcal(
    out: &mut Line,
    cmd: SelfcalCmd,
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    t: Pass,
) {
    let Pass { ms, .. } = t;
    match cmd {
        SelfcalCmd::Clear => selfcal_clear(out, hw, acq, ui, files, ms),
        SelfcalCmd::Query(None) => selfcal_query(out, acq, ui, files),
        SelfcalCmd::Query(Some(console::CellQuery { ch, cell: end })) => {
            // The correction in force: the running model's, else the applied one (the stored one, or
            // a console SCAL SET override in RAM).
            selfcal_end_reply(
                out,
                acq.app.selfcal().run().map(|r| r.model().current()),
                &acq.acquire,
                ch,
                end,
            );
        }
        SelfcalCmd::Set { ch, range, end, code } => {
            // RAM only: saver.saved.selfcal (what the saver writes) stays, so no store write follows.
            let cell = scope_core::selfcal::CellAt { ch, range, cell: end };
            if acq.app.selfcal().active() {
                out.say(console::reply::selfcal::set(console::reply::selfcal::SetOutcome::Running));
            } else {
                selfcal_set_cell(out, cell, code, acq, ui, hw); // a running acquisition restarts: a running autoset ends
            }
        }
        SelfcalCmd::HalfSweep { ch, range } => half_sweep_reply(out, hw, acq, ui, ms, ch, range),
        SelfcalCmd::HalfGain { ch } => half_gain_reply(out, hw, acq, ui, files, ms, ch),
        SelfcalCmd::HalfTrim { ch } => half_trim_reply(out, hw, acq, ui, files, ms, ch),
        SelfcalCmd::HalfProbe { ch, range } => half_probe_reply(out, hw, acq, ui, ms, ch, range),
        SelfcalCmd::FeQuery => {
            out.say(console::reply::selfcal::fe(acq.acquire.engine.last_fe()));
        }
        SelfcalCmd::PhaseQuery => phase_reply(out, &acq.acquire),
        SelfcalCmd::PhaseLog(page) => phase_log_reply(out, &acq.acquire, page),
        SelfcalCmd::PhaseSet(p) => {
            // Another image has no phase register: the refusal says so
            if acquire::scope_image(&mut hw.fpga) {
                acq.acquire.engine.set_phase(&mut hw.fpga, p);
                phase_reply(out, &acq.acquire);
            } else {
                out.say(console::reply::record::err("PHASE", &"no scope image"));
            }
        }
        SelfcalCmd::PhaseScan => phase_scan_reply(out, hw, acq, ui, files),
    }
}

/// `SCAL CLEAR`: back to the factory master.
fn selfcal_clear(
    out: &mut Line,
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    ms: u32,
) {
    // back to the factory master (a bad Done is otherwise only replaced by
    // another Done; factory reset keeps the correction). A running cal ends first.
    selfcal_cancel(&mut hw.fpga, acq, ui, &files.saver.saved.selfcal, CancelCause::Restart);
    files.saver.update(ms, |s| (s.selfcal, s.selfcal_on) = (None, None));
    acq.acquire.set_correction(&scope_core::selfcal::ZERO);
    if acq.app.acq_setup().is_some() {
        let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
        let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
        let _ = app.start(app::command::Start::Restart, &mut ports); // a running autoset ends
        if page.shown {
            ui.redraw.request();
        }
    }
    out.say(console::reply::selfcal::cleared(files.saver.has_store()));
}

/// `SCAL?` without a cell: the run or the last run, its end and steps.
fn selfcal_query(out: &mut Line, acq: &AcqState, ui: &UiState, files: &FileState) {
    use console::reply::selfcal::{End, Pos, query};
    let pos = |m: &scope_core::selfcal::SelfCal| {
        let (range, point, iter) = m.position();
        Pos { range, point, iter }
    };
    let (running, last) = (acq.app.selfcal().run(), acq.app.selfcal().last());
    let run = running.map(|r| (r.model().percent(), pos(r.model())));
    let shown = running.or(last).map(|r| r.model());
    // where the last run ended (reached correction there, failing channel); idle only.
    let end = match last {
        Some(l) => {
            let p = pos(l.model());
            let c = l.model().current();
            let (rg, pt) = (p.range as usize, p.point.cell());
            Some(End {
                pos: p,
                fail_ch: l.fail_ch(),
                corr: [c.cell(0, rg, pt), c.cell(1, rg, pt)],
                m: l.last_samples(),
            })
        }
        _ => None,
    };
    // Steps (oldest first): r p iterations, both means (mc), corrections before>after.
    let steps = shown.iter().flat_map(|m| m.trace());
    // steps done of total: the running model's, else the last run's (0 of total before any run)
    let prog = shown.map(|m| m.progress()).unwrap_or((0, scope_core::selfcal::PROGRESS_TOTAL));
    out.say(query(
        run,
        ui::selfcal_note::console_tag(&ui.menu, &ui.note),
        files.saver.saved.selfcal.is_some(),
        end.as_ref(),
        prog,
        steps,
    ));
}

/// `SCAL HALF? <ch> <range>` sweep: the answer of the half sweep.
fn half_sweep_reply(
    out: &mut Line,
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    ms: u32,
    ch: ChannelId,
    range: u8,
) {
    use app::selfcal::SweepEvent;
    let in_force = acq.acquire.correction();
    let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
    let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
    let answer = app.half_sweep(&mut ports, ms, ch.index() as u8, range, &in_force);
    if page.shown {
        ui.redraw.request();
    }
    match answer {
        Ok(None) => out.say(console::reply::selfcal::sweep(ch, range, None)),
        Ok(Some(SweepEvent::Point(p))) => {
            out.say(console::reply::selfcal::sweep(
                ch,
                range,
                Some(Ok((p.idx, p.even_mc, p.odd_mc))),
            ));
        }
        Ok(Some(SweepEvent::Failed(i, f))) => {
            out.say(console::reply::selfcal::sweep(ch, range, Some(Err((i, f)))));
        }
        Err(why) => no_start_reply(out, "SCAL HALF?:", why),
    }
}

/// The one place of the `ERR SCAL HALF?: ..` and `ERR SCAL TRIM: ..` refusals (`command` with its
/// colon).
fn no_start_reply(out: &mut Line, command: &str, why: NoStart) {
    let text = match why {
        NoStart::Busy => "Self-cal, probe or autoset running",
        NoStart::NoCal => "no cal",
        NoStart::NoAcq => "no acq",
    };
    out.say(console::reply::record::err(command, &text));
}

/// `SCAL GAIN`: the half-gain run and its stored result.
fn half_gain_reply(
    out: &mut Line,
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    ms: u32,
    ch: ChannelId,
) {
    use app::selfcal::{GainAnswer, GainStop};
    use console::reply::selfcal::{Gain, gain};
    let in_force = acq.acquire.correction();
    let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
    let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
    let answer = app.half_gain(&mut ports, ms, ch.index() as u8, &in_force);
    if page.shown {
        ui.redraw.request();
    }
    match answer {
        GainAnswer::Run => out.say(gain(ch, Gain::Run)),
        GainAnswer::Done(Ok(h)) => {
            // stored for this and every later Self-cal; the stored correction with it takes effect at once
            let mut in_force = false;
            files.saver.update(ms, |s| in_force = s.set_half_gain(ch.index(), h.gain));
            if let (true, Some(c)) = (in_force, &files.saver.saved.selfcal) {
                acq.acquire.set_correction(c);
                if acq.app.acq_setup().is_some() {
                    let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
                    let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
                    let _ = app.start(app::command::Start::Restart, &mut ports);
                    if page.shown {
                        ui.redraw.request();
                    }
                }
            }
            out.say(gain(ch, Gain::Done { h, in_force, has_store: files.saver.has_store() }));
        }
        GainAnswer::Done(Err(GainStop::Signal(f))) => out.say(gain(ch, Gain::Failed(f))),
        GainAnswer::Done(Err(GainStop::GenChanged)) => out.say(gain(ch, Gain::GenChanged)),
        GainAnswer::Done(Err(GainStop::NoAcq)) => out.say(gain(ch, Gain::NoAcq)),
        GainAnswer::Busy => {
            out.say(reply_lit(lit!(b"ERR SCAL GAIN: Self-cal, probe, autoset or sweep running")));
        }
        GainAnswer::NoCal => out.say(reply_lit(lit!(b"ERR SCAL GAIN: no cal"))),
        GainAnswer::GenOff => out.say(reply_lit(lit!(b"ERR SCAL GAIN: gen off"))),
        GainAnswer::GenNotSine => out.say(reply_lit(lit!(b"ERR SCAL GAIN: gen not sine"))),
        GainAnswer::GenModulated => {
            out.say(reply_lit(lit!(b"ERR SCAL GAIN: gen modulation on")));
        }
        GainAnswer::GenFreq => {
            out.say(reply_lit(lit!(b"ERR SCAL GAIN: gen not 1.003 MHz")));
        }
        GainAnswer::NoAcq => out.say(reply_lit(lit!(b"ERR SCAL GAIN: no acq"))),
    }
}

/// `SCAL TRIM`: the half-trim run and its stored result.
fn half_trim_reply(
    out: &mut Line,
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    ms: u32,
    ch: ChannelId,
) {
    use app::selfcal::HALF_RANGE;
    let in_force = acq.acquire.correction();
    let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
    let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
    let answer = app.half_probe(&mut ports, ms, ch.index() as u8, HALF_RANGE, &in_force);
    if page.shown {
        ui.redraw.request();
    }
    match answer {
        Ok(None) => out.say(console::reply::selfcal::trim(ch, None)),
        Ok(Some(h)) => out.say(console::reply::selfcal::trim(
            ch,
            Some(h.trim().map(|t| store_trim(hw, acq, ui, files, ms, ch, t))),
        )),
        Err(why) => no_start_reply(out, "SCAL TRIM:", why),
    }
}

/// `SCAL HALF? <ch> <range>` probe: the answer of the half probe.
fn half_probe_reply(
    out: &mut Line,
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    ms: u32,
    ch: ChannelId,
    range: u8,
) {
    let in_force = acq.acquire.correction();
    let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
    let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
    let answer = app.half_probe(&mut ports, ms, ch.index() as u8, range, &in_force);
    if page.shown {
        ui.redraw.request();
    }
    match answer {
        Ok(None) => out.say(console::reply::selfcal::half(ch, range, None)),
        Ok(Some(h)) => out.say(console::reply::selfcal::half(ch, range, Some(h.out))),
        Err(why) => no_start_reply(out, "SCAL HALF?:", why),
    }
}

/// `PHASE SCAN`: a rescan of the phase after the gate, then the restart.
fn phase_scan_reply(
    out: &mut Line,
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
) {
    // the gate first: a refusal changes nothing (PHASE?, Self-cal, acq_setup, STOPPED)
    if let Some(busy) = scan_gate_now(app::scangate::ScanEntry::PhaseScan, acq, &mut hw.fpga) {
        out.say(console::reply::record::err("PHASE SCAN", &super::scan_busy_text(busy)));
    } else {
        scan_preempt(&mut hw.fpga, &mut acq.take_run, &mut acq.take_loop);
        acq.acquire.engine.rescan_phase(); // a clean result replaces the stored phase (main loop take_scan)
        // before the restart
        selfcal_cancel(&mut hw.fpga, acq, ui, &files.saver.saved.selfcal, CancelCause::Restart);
        let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
        let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
        let outcome = app.start(app::command::Start::Restart, &mut ports); // a running autoset ends
        if page.shown {
            ui.redraw.request();
        }
        match outcome {
            acquire::Outcome::Started => phase_reply(out, &acq.acquire),
            // ScanDue: never here, a start pauses only with its page (AppPorts::start)
            acquire::Outcome::NoCal | acquire::Outcome::ScanDue => {
                out.say(console::reply::selfcal::phase_err(None));
            }
            acquire::Outcome::NotClean { id, map_rev } => {
                out.say(console::reply::selfcal::phase_err(Some((id, map_rev))));
            }
        }
    }
}

/// `SCAL TRIM` result `trim` of channel `ch`: stored into the settings (`Saved::set_half_trim`), the stored correction in force
/// at once as after `SCAL GAIN`; returns (trim, the one in force before, stored, has a settings store). Out of line: main's frame.
#[inline(never)]
fn store_trim(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    ms: u32,
    ch: ChannelId,
    trim: i16,
) -> (i16, i16, bool, bool) {
    let was = acq.acquire.correction().halves[ch.index()].trim();
    let mut stored = false;
    files.saver.update(ms, |s| stored = s.set_half_trim(ch.index(), trim));
    if let (true, Some(c)) = (stored, &files.saver.saved.selfcal) {
        acq.acquire.set_correction(c);
        if acq.app.acq_setup().is_some() {
            let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
            let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
            let _ = app.start(app::command::Start::Restart, &mut ports);
            if page.shown {
                ui.redraw.request();
            }
        }
    }
    (trim, was, stored, files.saver.has_store())
}

/// `PHASE <p> <how>[ check <clean|glitch|unproven>] [att <n> settle <records>[ noready][ budget] void <phase|-> ms <ms>
/// trim <milli a>/<milli b> steps <n>[ centrebudget]]` (how: scan / fallback / set / unsettled / stored; check = the
/// stored-phase check of this configuration; the bracket = the last scan's or check's trace: budget = the scan's total
/// or the check's settle + judge budget ran out, centrebudget = the check's centring budget ran out) or `PHASE none`
/// before the first one.
pub(crate) fn phase_reply(out: &mut Line, ac: &acquire::Acquire) {
    use console::reply::selfcal::{Phase, phase};
    let Some((p, how)) = ac.engine.phase().state() else {
        return out.say(phase(None));
    };
    let how = match how {
        acquire::How::Scan => "scan",
        acquire::How::Fallback => "fallback",
        acquire::How::Set => "set",
        acquire::How::Unsettled => "unsettled",
        acquire::How::Stored => "stored",
    };
    let check = ac.engine.phase().check_result().map(|check| match check {
        acquire::Check::Clean => "clean",
        acquire::Check::Glitch => "glitch",
        acquire::Check::Unproven => "unproven",
    });
    // The configuration key the phase was chosen on (image id / build / kind, hex) and what the
    // stored phase was at that choice: match (used, after its check), mismatch (another key: scanned), none
    let key = ac.phase_key().map(|(k, used)| {
        let used = match used {
            acquire::KeyUse::Match => "match",
            acquire::KeyUse::Mismatch => "mismatch",
            acquire::KeyUse::None => "none",
        };
        ([k.image, k.build, k.kind], used)
    });
    let trace = ac.engine.phase().trace();
    out.say(phase(Some(&Phase { phase: p, how, check, key, trace })));
}

/// `PLOG <page> n <records> from <first>: <phase>[g]:<neg a>/<neg b>@<ms> ...` (12 per page: <= 20 B each in LINE_CAP 336, oldest kept first; g =
/// glitches; negative samples of 512 per lane).
pub(crate) fn phase_log_reply(out: &mut Line, ac: &acquire::Acquire, page: u8) {
    const PAGE: u32 = console::PHASE_LOG_PAGE_RECORDS as u32;
    // the console's `PHASE LOG? <page>` limit is these pages of this log
    const _: () = assert!(
        acquire::PHASE_LOG_LEN.div_ceil(console::PHASE_LOG_PAGE_RECORDS)
            == console::PHASE_LOG_PAGES as usize
    );
    let count = ac.engine.phase().log_count();
    let first = count.saturating_sub(acquire::PHASE_LOG_LEN as u32) + PAGE * u32::from(page);
    let entries = (first..(first + PAGE).min(count)).filter_map(|n| ac.phase_log(n));
    out.say(console::reply::selfcal::plog(page, count, first, entries));
}

/// Console `SCAL? <1|2> <LO|HI|BW|AD|MI>`: one cell of one channel over the 16 ranges, from `running` (a Self-cal run's
/// model) or else the correction applied (stored, or a SCAL SET override). Cold (console only): placed by the memory.x cold block.
#[inline(never)]
pub(crate) fn selfcal_end_reply(
    out: &mut Line,
    running: Option<&scope_core::selfcal::Correction>,
    ac: &acquire::Acquire,
    ch: ChannelId,
    end: scope_core::selfcal::Cell,
) {
    let corr = running.copied().unwrap_or_else(|| ac.correction());
    out.say(console::reply::selfcal::end_codes(
        ch,
        end,
        &scope_core::selfcal::end_codes(&corr, ch, end),
    ));
}

/// Console `SCAL SET`: one cell of the correction in force set to `code` and applied by a restart
/// of the running acquisition (acquire::start writes the corrected offset DAC ends, the stored
/// correction's path). RAM only, lost at power-off, reboot, a Self-cal run or SCAL CLEAR. Returns
/// the reply (or ERR). Own frame (the master record copy; stack-frame budget check); cold (console
/// only; placed by the module pattern of fw/memory.x).
#[inline(never)]
pub(crate) fn selfcal_set_cell(
    out: &mut Line,
    cell: scope_core::selfcal::CellAt,
    code: i16,
    acq: &mut AcqState,
    ui: &mut UiState,
    hw: &mut Hw,
) {
    let ac = &mut acq.acquire;
    use console::reply::selfcal::{SetOutcome, set};
    use scope_core::selfcal::CellRefusal;
    let Some(master) = ac.master() else {
        return out.say(set(SetOutcome::NoCal));
    };
    let in_force = ac.correction();
    match scope_core::selfcal::with_cell(&master, &in_force, cell, code) {
        Ok(c) => {
            // with_cell took the cell (range in RANGE_MIN..=RANGE_MAX): no mask
            let was = in_force.cell(cell.ch.index(), cell.range as usize, cell.cell);
            ac.set_correction(&c);
            if acq.app.acq_setup().is_some() {
                let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
                let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
                // a running autoset ends too. A refused restart (NoCal: the master is
                // there; ScanDue: never, as at PHASE) leaves the cell in RAM: the reply says so
                let started = app.start(app::command::Start::Restart, &mut ports);
                if page.shown {
                    ui.redraw.request();
                }
                if let acquire::Outcome::NotClean { id, map_rev } = started {
                    return out.say(set(SetOutcome::NotClean { id, map_rev }));
                }
            }
            out.say(set(SetOutcome::Applied {
                ch: cell.ch,
                range: cell.range,
                end: cell.cell,
                code,
                was,
            }));
        }
        Err(CellRefusal::NoSuchCell) => out.say(set(SetOutcome::NoSuchCell {
            min: scope_core::fe::RANGE_MIN,
            max: scope_core::fe::RANGE_MAX,
        })),
        Err(CellRefusal::NoSpan) => {
            out.say(set(SetOutcome::NoSpan { range: cell.range, end: cell.cell }));
        }
        Err(CellRefusal::Code { limit }) => {
            out.say(set(SetOutcome::Code { range: cell.range, end: cell.cell, code, limit }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::no_start_reply;
    use crate::console_cmd::host_harness::{Harness, drive_with};
    use app::selfcal::NoStart;

    /// The refusal bytes of `SCAL HALF?` and `SCAL TRIM`, the texts of the code before 732c327905
    /// (literals per command): `ERR <command> <why>` and the line end.
    #[test]
    fn no_start_refusals_keep_their_bytes() {
        for (command, why, bytes) in [
            ("SCAL HALF?:", NoStart::Busy, "ERR SCAL HALF?: Self-cal, probe or autoset running"),
            ("SCAL HALF?:", NoStart::NoCal, "ERR SCAL HALF?: no cal"),
            ("SCAL HALF?:", NoStart::NoAcq, "ERR SCAL HALF?: no acq"),
            ("SCAL TRIM:", NoStart::Busy, "ERR SCAL TRIM: Self-cal, probe or autoset running"),
            ("SCAL TRIM:", NoStart::NoCal, "ERR SCAL TRIM: no cal"),
            ("SCAL TRIM:", NoStart::NoAcq, "ERR SCAL TRIM: no acq"),
        ] {
            let mut out = console::Line::new();
            no_start_reply(&mut out, command, why);
            assert_eq!(out.as_bytes(), std::format!("{bytes}\r\n").as_bytes(), "{command} {why:?}");
        }
    }

    /// `PHASE <p>` on an image that is not this map's is refused and writes nothing;
    /// on the scope image it answers with the phase.
    #[test]
    fn phase_set_without_the_scope_image_is_refused() {
        let mut h = Harness::boot(drive_with(&[]));
        assert!(h.line("PHASE 5").starts_with("%PHASE"), "scope image: the phase record");
        h.s.hw.fpga.ungated().0.rows.answer(fpgamap::regs::IMAGE_ID.addr(), 0x53C3);
        assert_eq!(h.line("PHASE 5"), "ERR PHASE no scope image\r\n");
    }

    /// `SCAL SET` while the restart that applies it is refused (another image): the reply
    /// says "not applied" (kind 6, image id, map rev), no `Applied`; on the scope image: Applied.
    #[test]
    fn scal_set_with_a_refused_restart_is_not_applied() {
        let mut h = Harness::boot(drive_with(&[]));
        assert_eq!(h.line("SCAL SET 1 7 HI -30"), "%SCALSET 0 0 7 1 -1e 0\r\n");
        h.s.hw.fpga.ungated().0.rows.answer(fpgamap::regs::IMAGE_ID.addr(), 0x53C3);
        assert_eq!(h.line("SCAL SET 1 7 HI -31"), "%SCALSET 6 53c3 0\r\n");
    }

    /// With the backlight dark a console `KEY` only wakes it (as a panel key does): it does not cancel
    /// a running Self-cal; the next key (lit) cancels, as on the panel path.
    #[test]
    fn console_key_on_a_dark_backlight_does_not_cancel_the_selfcal() {
        let mut h = Harness::boot(drive_with(&[]));
        let ms = h.ms;
        let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
        assert!(app.selfcal_begin(&mut ports, ms), "a Self-cal run starts");
        let limits =
            app::timers::Limits { backlight: 0, shutdown: 3, dim: scope_core::user::AUTO_DIM_OFF };
        h.s.ui.timers.poll(ms + 31_000, false, limits, false);
        assert_eq!(h.s.ui.timers.lamp(), app::timers::Lamp::Dark);
        let dark = h.line("KEY F1");
        assert!(h.s.acq.app.selfcal().active(), "a dark backlight: the key only woke it: {dark:?}");
        assert!(!dark.contains("cancel"), "{dark:?}");
        let lit = h.line("KEY F1");
        assert!(!h.s.acq.app.selfcal().active(), "a lit backlight: the key cancels: {lit:?}");
        assert_eq!(lit, "KEY F1 Cancel(SelfCal)\r\n");
    }
}
