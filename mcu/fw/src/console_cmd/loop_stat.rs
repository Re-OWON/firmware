//! Console domain handler: main-loop pass statistics (LOOP*) (cold: memory.x slow block by module pattern).
//! The reply text is `console::reply::loop_stat` (plain values in, text pinned by the host tests there).
#[cfg(feature = "debug-deep")]
use crate::clock;
use crate::pass::state::{AcqState, DiagState, UiState};
use crate::{dma, stack_guard, usb};
use console::reply::loop_stat as reply;
use console::{Line, LoopCmd};

/// Console lines of the main-loop pass statistics (LOOP?, LOOP STEPS? / NS? / SUMS? / STAGES? / READY? / BINS? / SWEEP? / BANDS?, LOOP CLEAR).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn console_loop(
    out: &mut Line,
    cmd: LoopCmd,
    acq: &mut AcqState,
    ui: &mut UiState,
    diag: &mut DiagState,
) {
    match cmd {
        LoopCmd::LoopStat => {
            let (free, total) = stack_guard::stack_free();
            let s = &diag.loop_stat;
            // EP0 events of the USBD interrupt since boot (usbd Ep0Counters): status
            // ZLPs acked there, SETUPs, OUT packets without the SETUP flag and count != 0
            let ep0 = usb::USBD.ep0_counters();
            // FPGA events register 0x0F error bits read since boot, each shown up to 99999 (fields
            // appended at the end): ev <fifo underrun>/<stream overrun>
            out.say(reply::loop_status(&reply::LoopStatus {
                count: s.count,
                p99_us: s.percentile_bound_us(990),
                over5ms: s.over5ms(),
                max_us: s.max_us,
                exempt: s.exempt,
                exempt_max_us: s.exempt_max_us,
                stack_free: free,
                stack_total: total,
                // last complete sweep (render + upload of ui::BANDS bands), its passes, slowest band.
                sweep_us: ui.sweep.last_us,
                sweep_passes: u32::from(ui.sweep.last_passes),
                sweep_bands: u32::from(ui.sweep.last_bands),
                sweep_max_band_us: ui.sweep.max_band_us,
                push_errors: u32::from(ui.sweep.push_errors),
                last_push_error: match ui.sweep.last_push_error {
                    None => "none",
                    Some(dma::DmaError::Length) => "length",
                    Some(dma::DmaError::Bus) => "bus",
                    Some(dma::DmaError::Timeout) => "timeout",
                },
                // slowest-pass source: slowest shadow poll + its step tag (shadow.rs step_tag), shadow share of the max pass
                sh_max_us: diag.steps.max_us,
                sh_max_tag: diag.steps.max_tag,
                max_pass_sh_us: diag.max_pass_sh_us,
                ep0_zlp: ep0.zlp_acks,
                ep0_setup: ep0.setups,
                ep0_out: ep0.out_without_setup,
                ev: diag.events.shown(),
                ev_by: diag.events.underrun_by_shown(),
            }));
        }
        LoopCmd::LoopSteps => out.say(reply::numbers("STEPS", &diag.steps.step_us)),
        LoopCmd::LoopNs => out.say(reply::numbers("NS", &diag.steps.step_n)),
        #[cfg(feature = "debug-deep")]
        LoopCmd::LoopSums => {
            let (rd, cons) = acq.shadow.meas_split_cycles(false);
            let per_ms = u64::from(clock::CYCLES_PER_MS);
            out.say(reply::sums(&diag.steps.step_sum_us, rd / per_ms, cons / per_ms))
        }
        #[cfg(feature = "debug-deep")]
        LoopCmd::LoopStages => {
            out.say(reply::stages(&diag.stages.us_n(clock::CYCLES_PER_MS / 1000)))
        }
        #[cfg(feature = "debug-deep")]
        LoopCmd::LoopBins => out.say(reply::numbers("BINS", &diag.loop_stat.bins)),
        LoopCmd::LoopSweep => {
            let t = ui.sweep.max_band_text;
            out.say(reply::sweep(
                diag.max_pass_sw_us,
                diag.max_sw_us,
                ui.sweep.max_band,
                ui.sweep.max_band_us,
                (ui.sweep.max_band_text_us(), t.calls, t.glyphs),
                (ui.sweep.deferred_total, ui.sweep.full_sweeps, ui.sweep.last_wall_us),
            ));
        }
        #[cfg(feature = "debug-deep")]
        LoopCmd::LoopReady => {
            // cycles -> us (CYCLES_PER_MS / 1000 cycles per us)
            let us = |k: fpgamap::shadow::ReadyKind| {
                (
                    k.sum_cyc / u64::from(clock::CYCLES_PER_MS / 1000),
                    k.n,
                    k.max_cyc / (clock::CYCLES_PER_MS / 1000),
                )
            };
            let [first, rewin] = acq.shadow.ready_cycles(false);
            out.say(reply::ready(us(first), us(rewin)))
        }
        #[cfg(feature = "debug-deep")]
        LoopCmd::LoopEv => out.say(reply::events_rec(diag.events.record_done)),
        #[cfg(feature = "debug-deep")]
        LoopCmd::LoopBands => out.say(reply::numbers("BANDS", &ui.sweep.band_us)),
        LoopCmd::LoopClear => {
            diag.loop_stat = app::diag::LoopStat::new();
            (diag.steps, diag.max_pass_sh_us) = (app::diag::StepStats::new(), 0);
            diag.stages = app::diag::StageStats::new();
            // The sweep diagnostics restart with the pass statistics (max_band_us was since boot)
            ui.sweep.clear_slowest();
            // The deferred-pass counter, the full-sweep counter and the wall time restart too
            ui.sweep.clear_deferred();
            (diag.max_pass_sw_us, diag.max_sw_us) = (0, 0);
            let _ = acq.shadow.meas_split_cycles(true);
            let _ = acq.shadow.ready_cycles(true);
            out.say(console::reply_lit(console::lit!(b"LOOP CLEARED")));
        }
        #[cfg(not(feature = "debug-deep"))]
        _ => {} // the deep tail (console/Cargo.toml debug-deep): never parsed in this build
    }
}
