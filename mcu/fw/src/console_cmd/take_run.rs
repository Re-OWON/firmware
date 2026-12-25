//! Console domain handler: take runs (cold: memory.x slow block by module pattern).
use super::held;
use crate::pass::screen::{ScanPage, draw_screen, screen_view};
use crate::pass::selfcal::{CancelCause, selfcal_cancel};
use crate::pass::state::{AcqState, FileState, Pass, PowerState, Store, Time, UiState, Work};
use crate::{Hw, shot_compare, take_run};
use console::reply::take_run as reply;
use console::{Line, TakeRunCmd};
use scope_core::acq::Depth;
use scope_core::channel::ChannelId;

/// Console lines of the take loop: single runs, loop mode, deferral and depth, run query,
/// measurements. Cold, size: was optimize(speed) only for its frame (past 1024 B at opt-level z);
/// the frame-heavy arms now have own frames (take_run_query_reply: the composite read-back;
/// take_run_depth_reply: the restart).
#[inline(never)]
pub(super) fn console_take_run(
    out: &mut Line,
    cmd: TakeRunCmd,
    hw: &mut Hw,
    w: &mut Work<'_>,
    power: &PowerState,
    t: Pass,
) {
    let Pass { ms, .. } = t;
    let Work { acq, ui, files, .. } = &mut *w;
    match cmd {
        TakeRunCmd::Start(f) => take_run_start_reply(out, hw, acq, f, ms),
        TakeRunCmd::Loop(mode) => {
            acq.take_loop = app::take_loop::LoopRunner::new(mode, ms);
            let on = mode != scope_core::take_loop_args::TakeLoop::Off;
            if !on {
                acq.take_run.abort(&mut hw.fpga);
            }
            out.say(reply::loop_set(on));
        }
        TakeRunCmd::LoopEnd => {
            // no abort: the run in flight ends normally (its frame uploads), then the loop is off
            acq.take_loop.end();
            out.say(console::reply_lit(console::lit!(b"SHADOW LOOP end")));
        }
        TakeRunCmd::LoopQuery => {
            take_loop_reply(
                out,
                &acq.take_loop,
                ms,
                ui.sweep.stats().last_us,
                acq.take_run.spans_owed(),
            );
        }
        TakeRunCmd::DecodeQuery => held::decode_query_reply(out, hw, acq, ms),
        TakeRunCmd::MaskQuery => held::mask_query_reply(out, acq),
        TakeRunCmd::EtsQuery => held::ets_query_reply(out, acq),
        TakeRunCmd::Defer(mode) => {
            acq.take_run_defer = mode;
            take_run_setting_reply(out, "DEFER", u32::from(mode.wire_code()));
        }
        TakeRunCmd::Spread(us) => {
            acq.defer_spread_us = us;
            take_run_setting_reply(out, "SPREAD", acq.defer_spread_us);
        }
        TakeRunCmd::Chain(on) => {
            if let Some(on) = on {
                acq.compute_chain = on;
            }
            take_run_setting_reply(out, "CHAIN", u32::from(acq.compute_chain));
        }
        TakeRunCmd::Depth(d) => take_run_depth_reply(out, d, hw, acq, ui, files),
        TakeRunCmd::Query => {
            take_run_query_reply(out, hw, w, power);
        }
        TakeRunCmd::MeasStats { ch, page } => take_run_meas_stats_reply(out, acq, ui, ch, page),
        TakeRunCmd::Meas(ch) => take_run_meas_reply(out, acq, ch),
    }
}

/// `SHADOW [FFT ..]`: one take run, refused while another reader holds the readout.
fn take_run_start_reply(
    out: &mut Line,
    hw: &mut Hw,
    acq: &mut AcqState,
    f: Option<scope_core::fft::FftRequest>,
    ms: u32,
) {
    if acq.acquire.readout().refusing(scope_core::readout::Holder::TakeRun).is_some() {
        out.say(reply::busy());
    } else {
        let held =
            acq.app.acq_setup().as_ref().is_some_and(|s| acq.acquire.engine.held(&mut hw.fpga, s));
        // a loop run it preempts is not counted (nor this run)
        acq.take_loop.preempted();
        let started = acq.take_run.start(
            &mut hw.fpga,
            fpgamap::take_run::RunRecord {
                setup: acq.app.acq_setup().as_ref(),
                held,
                view: acq.acquire.engine.record(),
            },
            fpgamap::take_run::RunReads { fft: f, ..Default::default() },
            ms,
            scope_core::readout::Holder::TakeRun,
        );
        // a frame still owed stays owed across this start (ping-pong spans); drops are counted at `finished`
        acq.take_loop.uploaded(false, acq.take_run.take_span_drops());
        match started {
            Ok(_) => {
                // The loop keeps this run's result (no loop run starts while it is the shown record's)
                acq.take_loop.console_started();
                out.say(reply::start(Ok(())));
            }
            Err(e) => out.say(reply::start(Err(&e))),
        }
    }
}

/// `SHADOW MEAS STATS <ch> <page>`: statistics of the chosen types of the Source channel.
fn take_run_meas_stats_reply(
    out: &mut Line,
    acq: &AcqState,
    ui: &UiState,
    ch: ChannelId,
    page: u8,
) {
    // Statistics of the chosen types of the Source channel (scope_core::measure::Stats)
    let src = acq.app.settings().measure_source();
    let mask = if src == scope_core::measure::Source::Channel(ch) {
        acq.app.settings().measures()
    } else {
        0
    };
    let none = reply::MeasStatRow { kind: 0, cur: None, mean: None, min: None, max: None, n: 0 };
    let mut rows = [none; 3];
    let mut n = 0;
    for (slot, k) in rows.iter_mut().zip(scope_core::measure::stats_page(mask, page as usize)) {
        let s = ui.readout.stats().kind(k);
        *slot = reply::MeasStatRow {
            kind: k as u8,
            cur: s.cur(),
            mean: s.mean(),
            min: s.min(),
            max: s.max(),
            n: s.count,
        };
        n += 1;
    }
    out.say(reply::meas_stats(ch, page, &rows[..n]));
}

/// `SHADOW DEPTH <n>`: the record depth override, then the acquisition restart. Own frame (the App start's ports and
/// the restart stay out of console_take_run's frame).
#[inline(never)]
fn take_run_depth_reply(
    out: &mut Line,
    d: u16,
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
) {
    // the record depth override goes through the menu choices, so every later
    // menu apply keeps it; a changed setup restarts the acquisition (as PHASE SCAN)
    if super::record::console_claim(&mut hw.fpga, acq).is_err() {
        // no restart under a claimed FIFO (refused as SHADOW; a loop run is aborted first, as for RDUMP?)
        out.say(reply::depth_busy());
    } else {
        acq.take_run.set_depth(match d {
            8192 => Some(Depth::S8K),
            16384 => Some(Depth::S16K),
            _ => None, // 0: the menu's depth
        });
        if acq.app.menu_apply(&acq.take_run, acq.acquire.engine.trig_means())
            && acq.app.acq_setup().is_some()
        {
            // before the restart
            selfcal_cancel(&mut hw.fpga, acq, ui, &files.saver.saved.selfcal, CancelCause::Restart);
            let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
            let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
            let _ = app.start(app::command::Start::Restart, &mut ports); // a running autoset ends
            if page.shown {
                ui.redraw.request();
            }
        }
        out.say(reply::depth(acq.app.user().depth.samples(), acq.app.acq_setup().is_some()));
    }
}

/// `SHADOW?`: the run state, or after finished spans the composite read-back compare (the screen
/// view, the REF words, the trace compare). Own frame: those locals stay out of console_take_run's
/// (frame limit of the stack-frame budget check).
#[inline(never)]
fn take_run_query_reply(out: &mut Line, hw: &mut Hw, w: &mut Work<'_>, power: &PowerState) {
    let acq = &w.acq;
    match (
        *acq.take_run.outcome(),
        acq.take_run.current(acq.app.acq_setup().as_ref(), acq.acquire.engine.record()),
    ) {
        (take_run::Outcome::Idle, _) => out.say(reply::state("idle", None)),
        (take_run::Outcome::Running, _) => out.say(reply::state("running", None)),
        (take_run::Outcome::Failed(e), _) => out.say(reply::state("failed", Some(&e.text()))),
        (take_run::Outcome::Waiting, _) => out.say(reply::state("waiting", None)),
        (take_run::Outcome::Spans { .. }, None) => out.say(reply::state("stale", None)),
        (take_run::Outcome::Spans { .. }, Some((win, gen))) => {
            take_run_compare_reply(out, hw, w, power, win, gen);
        }
    }
}

/// `SHADOW?` after finished spans: the composite read-back compare (the screen view, the REF
/// words, the trace compare). Own frame: with the state replies in one frame it is 1188 B, over
/// the 1024 B limit.
#[inline(never)]
fn take_run_compare_reply(
    out: &mut Line,
    hw: &mut Hw,
    w: &mut Work<'_>,
    power: &PowerState,
    win: scope_core::window::Window,
    gen: u32,
) {
    let Work { acq, ui, usb, files, pending } = w;
    // the composite read-back reads rows 0x60-0x65 as a `Shot` reader (as SHOT?): refused on a foreign image and while a
    // flash screenshot or CSV save owns the rows; the claim lasts until this handler returns
    let _readback = match console::ReadBack::TakeRunCompare.admit(&ui.image, acq.acquire.readout())
    {
        Ok(claim) => claim,
        Err(refusal) => return out.say(refusal),
    };
    pending.loop_exempt = true; // the composite read-back is a test command (as SHOT?)
    // as Action::Shot: finish a pending sweep, then the composite read-back; the key
    // pixels feed the trace compare (spans take-run)
    super::screen::finish_running_sweep(hw, acq, ui, power, files);
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    // 8.x-REF the shown REF slots' words into the arena (no run is active: the
    // outcome is Spans; none starts during this handler) so 'composed' models the REF layer
    let (view, held) = (screen_view!(ui, acq, power, files), ui.held_drawn);
    let mask = files.ref_io.shown().mask();
    let mut drive = Store::new(&hw.flash, &hw.port_a).drive(&mut kick, &mut usb.disk);
    let fpgamap::take_run::CompareBufs { own, arena, lane2 } = acq.take_run.compare_bufs(gen);
    let (words, seen) = match arena {
        Ok((words, seen)) => (Ok(words), Some(seen)),
        Err(owner) => (Err(owner), None),
    };
    // no slot shown: nothing to read, whoever owns the arena
    let refs = if mask == 0 {
        Ok(fpgamap::glass::compose::NO_REFS)
    } else {
        words.and_then(|words| files.ref_io.ref_words_into_arena(mask, words, &mut drive))
    };
    let mut draw = |f: &mut ui::Frame| draw_screen(f, &view, held);
    // The extents share the arena with the REF words: none while it is owned (SHADOWC? '-')
    let tc = match seen {
        Some(seen) => fpgamap::glass::trace_compare::TraceCompare::with_seen(own, seen),
        None => fpgamap::glass::trace_compare::TraceCompare::new(own),
    };
    let mut tc =
        tc.with_refs(*refs.as_ref().unwrap_or(&fpgamap::glass::compose::NO_REFS)).with_lane2(lane2);
    let mut link = super::screen::held_usb!(usb, hw);
    let r = shot_compare::capture_compare(
        &mut hw.fpga,
        ui.frame,
        &mut draw,
        &mut link,
        0,
        Some(&mut tc),
    );
    let t = tc.r;
    compare_record(
        out,
        &reply::Compare {
            gen,
            mode: win.mode,
            win_start: win.first(),
            win_len: win.win_len,
            matched: t.matched,
            missing: t.missing,
            extra: t.extra,
            near: t.near,
            far: t.far,
            overlay: r.mismatched,
            timeouts: u32::from(!r.complete),
            first: t.first,
            composed: t.composed,
            composed_first: t.composed_first,
        },
        mask,
        &refs,
    );
}

/// The SHCMP record of `SHADOW?` (counts + the shown REF words). Own frame: the record
/// builder's buffers stay out of the capture frame of take_run_compare_reply (limit 1024 B).
#[inline(never)]
fn compare_record(
    out: &mut Line,
    c: &reply::Compare,
    mask: u8,
    refs: &Result<
        [Option<&[u16; scope_core::refwave::COLS]>; scope_core::refwave::SLOTS],
        &'static str,
    >,
) {
    out.say(reply::compare(c, |out| write_compare_refs(out, mask, refs)));
}

/// `SHADOWM? <1|2>`: the measure results of the newest finished run of the shown record (same acquisition
/// setup and record generation, fpgamap::take_run::TakeRunner::latest_meas), also while the next
/// loop run is Running: the loop starts its next run in the pass its last one ends (pass::take_run
/// pass_take_run), so a gate on the Spans outcome (TakeRunner::current) answered '-' whenever the
/// loop was on. Own frame: the LatestMeas copy stays out of console_take_run's.
#[inline(never)]
fn take_run_meas_reply(out: &mut Line, acq: &AcqState, ch: ChannelId) {
    let Some(l) =
        acq.take_run.latest_meas(acq.app.acq_setup().as_ref(), acq.acquire.engine.record())
    else {
        return out.say(reply::meas_none(ch));
    };
    let m = l.ch[ch.index()];
    let sums = |v: scope_core::meas_stream::Sums| reply::MeasSums { sum: v.sum, count: v.count };
    out.say(reply::meas(
        ch,
        l.gen,
        m.levels.map(|l| reply::MeasLevels {
            n: l.n,
            min: l.min,
            max: l.max,
            top: l.top,
            base: l.base,
            sum: l.sum,
            sq: l.sq,
        }),
        m.timing.map(|t| reply::MeasTiming {
            rising: t.rising,
            first_rise: t.first_rise,
            last_rise: t.last_rise,
            sums: [sums(t.high), sums(t.low), sums(t.rise), sums(t.fall)],
        }),
    ));
}

/// SHADOW? tail of a compare with REF shown, as record tokens (reply::refs::compare_tail): the slots in the model or the error (the
/// compare then models no REF); nothing when no slot is shown (the data: files::refs::compare_have).
#[inline(never)]
fn write_compare_refs(
    out: &mut console::reply::raw::Rec,
    mask: u8,
    refs: &Result<
        [Option<&[u16; scope_core::refwave::COLS]>; scope_core::refwave::SLOTS],
        &'static str,
    >,
) {
    console::reply::refs::compare_tail(out, mask, files::refs::compare_have(refs));
}

/// `SHADOW <name> <value>` reply of a take-run scheduling setting (DEFER, SPREAD, CHAIN).
#[inline(never)]
pub(crate) fn take_run_setting_reply(out: &mut Line, name: &str, value: u32) {
    out.say(console::reply::take_run::setting(name, value));
}

/// The `SHADOW LOOP?` reply (field order fixed for the tools: new fields only at the end). Cold (console only; the
/// placement is by the module pattern of fw/memory.x).
#[inline(never)]
pub(crate) fn take_loop_reply(
    out: &mut Line,
    l: &app::take_loop::LoopRunner,
    ms: u32,
    sweep_us: u32,
    owed: bool,
) {
    let n = l.counts();
    out.say(console::reply::take_run::loop_status(&console::reply::take_run::LoopStatus {
        on: l.mode() != scope_core::take_loop_args::TakeLoop::Off,
        runs: n.ok,
        failed: n.failed,
        elapsed_ms: ms.wrapping_sub(n.since_ms),
        rate10: n.rate10(ms),
        last_fail: n.last_fail,
        sweep_us,
        fft: n.fft,
        gap_max_ms: n.gaps.max_ms,
        gap_long: n.gaps.long,
        up: n.up,
        drop: n.span_drop,
        owed,
        waiting: n.waiting,
    }));
}
