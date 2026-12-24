//! Console domain handler: shadow runs (cold: memory.x slow block by module pattern).
use crate::{Hw, display, shadow};
use console::{Action, ShadowCmd};
use crate::pass::acq::shadow_fft_args;
use crate::pass::screen::{draw_screen, screen_view};
use crate::pass::selfcal::selfcal_cancel;
use crate::pass::state::{AcqState, app_view, FileState, Pass, Pending, PowerState, store, time, UiState, UsbState};
use console::reply::shadow as reply;

/// Console lines of the shadow loop: single runs, loop mode, deferral and depth, run query, measurements.
/// Cold, size: was optimize(speed) only for its frame (past 1024 B at opt-level z); the
/// frame-heavy arms now have own frames (shadow_query_reply: the composite read-back; shadow_depth_reply: the restart).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn console_shadow(
    cmd: ShadowCmd, hw: &mut Hw, acq: &mut AcqState, ui: &mut UiState, usb: &mut UsbState, files: &mut FileState,
    power: &PowerState, pending: &mut Pending, t: Pass
) -> Action {
    let Pass { ms, .. } = t;
    match cmd {
        ShadowCmd::ShadowStart(f) => {
            if crate::readout::get().refusing(fpgamap::readout::Holder::Shadow).is_some() {
                reply::busy()
            } else {
                let held = acq.app.acq_setup().as_ref().is_some_and(|s| acq.acquire.engine.held(&mut hw.fpga, s));
                // a loop run it preempts is not counted (nor this run)
                acq.shadow_loop.preempted();
                let started = acq.shadow.start(&mut hw.fpga, acq.app.acq_setup().as_ref(), held, ms, f.map(shadow_fft_args), false, false, acq.acquire.engine.record(), fpgamap::readout::Holder::Shadow, None);
                // a frame still owed stays owed across this start (ping-pong spans); drops are counted at `finished`
                acq.shadow_loop.uploaded(false, acq.shadow.take_span_drops());
                match started {
                    Ok(_) => {
                        // The loop keeps this run's result (no loop run starts while it is the shown record's)
                        acq.shadow_loop.console_started();
                        reply::start(Ok(()))
                    }
                    Err(e) => reply::start(Err(&e)),
                }
            }
        }
        ShadowCmd::ShadowLoop(mode) => {
            acq.shadow_loop = app::shadow_loop::LoopRunner::new(mode, ms);
            let on = mode != fpgamap::shadow_args::ShadowLoop::Off;
            if !on {
                acq.shadow.abort(&mut hw.fpga);
            }
            reply::loop_set(on)
        }
        ShadowCmd::ShadowLoopEnd => {
            // no abort: the run in flight ends normally (its frame uploads), then the loop is off
            acq.shadow_loop.end();
            console::reply_lit(console::lit!(b"SHADOW LOOP end"))
        }
        ShadowCmd::ShadowLoopQuery => {
            shadow_loop_reply(&acq.shadow_loop, ms, ui.sweep.last_us, acq.shadow.spans_owed())
        }
        ShadowCmd::DecodeQuery => {
            // The job's list (empty until done); first = <= 16 entries (UART bytes / kind tokens)
            let o = acq.app.settings().decode();
            let want = crate::pass::shadow::decode_want(&mut hw.fpga, acq);
            let held = acq.app.acq_setup().as_ref().is_some_and(|s| acq.acquire.engine.held(&mut hw.fpga, s));
            let phase = acq.decode.phase();
            let st = acq.decode.stats();
            let (entries, _) = acq.decode.entries();
            let (live, age) = acq.decode.live_stats(ms);
            reply::decode_status(&reply::DecodeStatus {
                on: fpgamap::decode_menu::is_on(o), held, done: phase == fpgamap::decode_job::Phase::Done, n: entries.len() as u32,
                state: phase.tag(), why: acq.decode.why(want.err()), fed: st.fed, span: st.span, takes: st.takes, live, age,
                err: entries.iter().filter(|e| e.fault != fpgamap::decode_uart::Fault::None).count() as u32,
                baud: fpgamap::decode_menu::bus_rate(o), input: fpgamap::decode_menu::input_name(o), proto: fpgamap::decode_menu::protocol(o),
                first: &entries[..entries.len().min(16)],
            })
        }
        ShadowCmd::MaskQuery => {
            // The menu's Hold mode (the menu value, as the fw reads it at every shadow start) + the counts
            let (tested, failed) = acq.shadow.hold().mask_counts();
            let u = acq.app.settings();
            reply::mask_status(fpgamap::hold::HOLD_OPTIONS[u.hold() as usize], tested, failed, u.on_fail_stop())
        }
        #[cfg(feature = "debug-deep")]
        ShadowCmd::EtsQuery => {
            // the Hold's ETS facts (scope-core hold_ets.rs Hold::ets_report)
            let r = acq.shadow.hold().ets_report();
            reply::ets_status(r.state.name(), r.filled, r.total, r.fed, r.rejected, &r.hist)
        }
        #[cfg(feature = "debug-deep")]
        ShadowCmd::ShadowDefer(mode) => {
            acq.shadow_defer = mode;
            shadow_setting_reply("DEFER", mode as u32)
        }
        #[cfg(feature = "debug-deep")]
        ShadowCmd::ShadowSpread(us) => {
            acq.defer_spread_us = us;
            shadow_setting_reply("SPREAD", acq.defer_spread_us)
        }
        #[cfg(feature = "debug-deep")]
        ShadowCmd::ShadowChain(on) => {
            if let Some(on) = on {
                acq.compute_chain = on;
            }
            shadow_setting_reply("CHAIN", acq.compute_chain as u32)
        }
        ShadowCmd::ShadowDepth(d) => shadow_depth_reply(d, hw, acq, ui, files),
        ShadowCmd::ShadowQuery => shadow_query_reply(hw, acq, ui, usb, files, power, pending),
        ShadowCmd::ShadowMeasStats(ch, page) => {
            // Statistics of the chosen types of the Source channel (fpgamap::measure::Stats)
            let src = acq.app.settings().measure_source();
            let mask = if usize::from(ch) == src { acq.app.settings().measures() } else { 0 };
            let none = reply::MeasStatRow { kind: 0, cur: None, mean: None, min: None, max: None, n: 0 };
            let mut rows = [none; 3];
            let mut n = 0;
            for (slot, k) in rows.iter_mut().zip(fpgamap::measure::stats_page(mask, page as usize)) {
                let s = ui.readout.meas_stats.kind(k);
                let some = s.count > 0;
                *slot = reply::MeasStatRow { kind: k as u8, cur: s.cur, mean: s.mean(), min: some.then_some(s.min), max: some.then_some(s.max), n: s.count };
                n += 1;
            }
            reply::meas_stats(ch, page, &rows[..n])
        }
        ShadowCmd::ShadowMeas(ch) => shadow_meas_reply(acq, ch),
        #[cfg(not(feature = "debug-deep"))]
        _ => Action::None, // the deep tail (console/Cargo.toml debug-deep): never parsed in this build
    }
}

/// `SHADOW DEPTH <n>`: the record depth override, then the acquisition restart. Own frame (the App start's ports and
/// the restart stay out of console_shadow's frame).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn shadow_depth_reply(d: u16, hw: &mut Hw, acq: &mut AcqState, ui: &mut UiState, files: &mut FileState) -> Action {
    // the record depth override goes through the menu choices, so every later
    // menu apply keeps it; a changed setup restarts the acquisition (as PHASE SCAN)
    if super::record::console_claim(&mut hw.fpga, acq).is_err() {
        // no restart under a claimed FIFO (refused as SHADOW; a loop run is aborted first, as for RDUMP?)
        reply::depth_busy()
    } else {
        acq.shadow.set_depth(d);
        if acq.app.menu_apply(&acq.shadow, acq.acquire.engine.trig_means()) && acq.app.acq_setup().is_some() {
            selfcal_cancel(&mut hw.fpga, acq, ui, &files.saver.saved.selfcal); // before the restart
            let (app, mut ports) = app_view!(acq, &mut hw.fpga);
            let _ = app.start(app::command::Start::Restart, &mut ports); // a running autoset ends
        }
        reply::depth(acq.app.user().depth.samples(), acq.app.acq_setup().is_some())
    }
}

/// `SHADOW?`: the run state, or after finished spans the composite read-back compare (the screen
/// view, the REF words, the trace compare). Own frame: those locals stay out of console_shadow's
/// (frame limit of the stack-frame budget check).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn shadow_query_reply(
    hw: &mut Hw, acq: &mut AcqState, ui: &mut UiState, usb: &mut UsbState, files: &mut FileState, power: &PowerState,
    pending: &mut Pending,
) -> Action {
    match (acq.shadow.outcome, acq.shadow.current(acq.app.acq_setup().as_ref(), acq.acquire.engine.record())) {
        (shadow::Outcome::Idle, _) => reply::state("idle", None),
        (shadow::Outcome::Running, _) => reply::state("running", None),
        (shadow::Outcome::Failed(e), _) => reply::state("failed", Some(&e)),
        (shadow::Outcome::Waiting, _) => reply::state("waiting", None),
        (shadow::Outcome::Spans { .. }, None) => reply::state("stale", None),
        (shadow::Outcome::Spans { .. }, Some((win, gen))) => shadow_compare_reply(hw, acq, ui, usb, files, power, pending, win, gen),
    }
}

/// `SHADOW?` after finished spans: the composite read-back compare (the screen view, the REF
/// words, the trace compare). Own frame: with the state replies in one frame it is 1188 B, over
/// the 1024 B limit.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
#[allow(clippy::too_many_arguments)]
fn shadow_compare_reply(
    hw: &mut Hw, acq: &mut AcqState, ui: &mut UiState, usb: &mut UsbState, files: &mut FileState, power: &PowerState,
    pending: &mut Pending, win: fpgamap::window::Window, gen: u32,
) -> Action {
        // the composite read-back reads rows 0x60-0x65 as a `Shot` reader (as SHOT?): refused on a foreign image and while a
        // flash screenshot or CSV save owns the rows; the claim lasts until this handler returns
        let _readback = match console::shadow_readback_claim(crate::readout::get(), &ui.image) {
            Ok(claim) => claim,
            Err(refusal) => return refusal,
        };
        pending.loop_exempt = true; // the composite read-back is a test command (as SHOT?)
        // as Action::Shot: finish a pending sweep, then the composite read-back; the key
        // pixels feed the trace compare (spans shadow)
        super::screen::finish_running_sweep(hw, acq, ui, power, files);
        let mut kick = time!(hw).kick();
        // 8.x-REF the shown REF slots' words into the arena (no run is active: the
        // outcome is Spans; none starts during this handler) so 'composed' models the REF layer
        let (view, held) = (screen_view!(ui, acq, power, files), ui.held_drawn);
        let mask = files.ref_io.shown().mask();
        let mut drive = store!(hw).drive(&mut kick, &mut usb.disk);
        let (own, seen, words, lane2) = acq.shadow.compare_bufs(gen);
        let refs = files.ref_io.ref_words_into_arena(mask, words, &mut drive);
        let mut draw = |f: &mut ui::Frame| draw_screen(f, &view, held);
        // The extents share the arena with the REF words: none while it is owned (SHADOWC? '-')
        let tc = match seen {
            Some(seen) => fpgamap::glass::trace_compare::TraceCompare::with_seen(own, seen),
            None => fpgamap::glass::trace_compare::TraceCompare::new(own),
        };
        let mut tc = tc.with_refs(*refs.as_ref().unwrap_or(&fpgamap::glass::compose::NO_REFS)).with_lane2(lane2);
        let mut link = super::screen::held_usb!(usb, hw);
        let r = display::capture_compare(&mut hw.fpga, ui.frame, &mut draw, |us| hw.clock.wait_us(us), 50_000, 0, &mut || link.serve(), Some(&mut tc));
        let t = tc.r;
        compare_record(&reply::Compare {
            gen, mode: win.mode, win_start: win.win_start, win_len: win.win_len, matched: t.matched, missing: t.missing,
            extra: t.extra, near: t.near, far: t.far, overlay: r.mismatched, timeouts: r.ready_timeouts, first: t.first,
            composed: t.composed, composed_first: t.composed_first,
        }, mask, &refs)
}

/// The SHCMP record of `SHADOW?` (counts + the shown REF words). Own frame: the record
/// builder's buffers stay out of the capture frame of shadow_compare_reply (limit 1024 B).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn compare_record(
    c: &reply::Compare, mask: u8,
    refs: &Result<[Option<&[u16; fpgamap::refwave::COLS]>; fpgamap::refwave::SLOTS], &'static str>,
) -> Action {
    reply::compare(c, |out| write_compare_refs(out, mask, refs))
}

/// `SHADOWM? <1|2>`: the measure results of the newest finished run of the shown record (same acquisition
/// setup and record generation, fpgamap::shadow::Shadow::latest_meas), also while the next loop run is Running: the
/// loop starts its next run in the pass its last one ends (pass::shadow pass_shadow), so a gate on the Spans outcome
/// (Shadow::current) answered '-' whenever the loop was on. Own frame: the LatestMeas copy stays out of console_shadow's.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn shadow_meas_reply(acq: &AcqState, ch: u8) -> Action {
    let Some(l) = acq.shadow.latest_meas(acq.app.acq_setup().as_ref(), acq.acquire.engine.record()) else {
        return reply::meas_none(ch);
    };
    let m = l.ch[usize::from(ch) & 1];
    let sums = |v: fpgamap::meas_stream::Sums| reply::MeasSums { sum: v.sum, count: v.count };
    reply::meas(
        ch, l.gen,
        m.levels.map(|l| reply::MeasLevels { n: l.n, min: l.min, max: l.max, top: l.top, base: l.base, sum: l.sum, sq: l.sq }),
        m.timing.map(|t| reply::MeasTiming { rising: t.rising, first_rise: t.first_rise, last_rise: t.last_rise,
                                             sums: [sums(t.high), sums(t.low), sums(t.rise), sums(t.fall)] }),
    )
}

/// SHADOW? tail of a compare with REF shown, as record tokens (reply::refs::compare_tail): the slots in the model or the error (the
/// compare then models no REF); nothing when no slot is shown (the data: files::refs::compare_have).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn write_compare_refs(
    out: &mut console::reply::raw::Rec,
    mask: u8,
    refs: &Result<[Option<&[u16; fpgamap::refwave::COLS]>; fpgamap::refwave::SLOTS], &'static str>,
) {
    console::reply::refs::compare_tail(out, mask, files::refs::compare_have(refs));
}

#[cfg(feature = "debug-deep")]
/// `SHADOW <name> <value>` reply of a shadow scheduling setting (DEFER, SPREAD, CHAIN).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn shadow_setting_reply(name: &str, value: u32) -> Action {
    console::reply::shadow::setting(name, value)
}

/// The `SHADOW LOOP?` reply (field order fixed for the tools: new fields only at the end). Cold (console only):
/// own section, out of the fast-flash main loop (the inline formatting was ~0.8 KB of main).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn shadow_loop_reply(l: &app::shadow_loop::LoopRunner, ms: u32, sweep_us: u32, owed: bool) -> Action {
    console::reply::shadow::loop_status(&console::reply::shadow::LoopStatus {
        on: l.mode != fpgamap::shadow_args::ShadowLoop::Off, runs: l.ok, failed: l.failed, elapsed_ms: ms.wrapping_sub(l.since_ms),
        rate10: l.rate10(ms), last_fail: l.last_fail, sweep_us, fft: l.fft, gap_max_ms: l.gaps.max_ms,
        gap_long: l.gaps.long, up: l.up, drop: l.span_drop, owed, waiting: l.waiting,
    })
}
