//! Console domain handler: main-loop pass statistics (LOOP*) (cold: memory.x slow block by module pattern).
//! The reply text is `console::reply::loop_stat` (plain values in, text pinned by the host tests there).
#[cfg(feature = "debug-deep")]
use crate::clock;
use crate::pass::state::{AcqState, DiagState, UiState};
use crate::{dma, stack_guard, usb};
use console::reply::loop_stat as reply;
use console::{Line, LoopCmd};

/// `LOOP?`: the pass statistics, the stack, the USBD EP0 and FPGA event counters.
fn loop_status_reply(out: &mut Line, ui: &UiState, diag: &DiagState) {
    let (free, total) = stack_guard::stack_free();
    // EP0 events of the USBD interrupt since boot (usbd Ep0Counters): status
    // ZLPs acked there, SETUPs, OUT packets without the SETUP flag and count != 0
    let ep0 = usb::USBD.ep0_counters();
    // FPGA events register 0x0F error bits read since boot, each shown up to 99999 (fields
    // appended at the end): ev <fifo underrun>/<stream overrun>
    out.say(reply::loop_status(&reply::LoopStatus {
        passes: &diag.loop_stat,
        stack_free: free,
        stack_total: total,
        // last complete sweep (render + upload of ui::BANDS bands), its passes, slowest band.
        sweep_us: ui.sweep.stats().last_us,
        sweep_passes: u32::from(ui.sweep.stats().last_passes),
        sweep_bands: u32::from(ui.sweep.stats().last_bands),
        sweep_max_band_us: ui.sweep.stats().max_band_us,
        push_errors: u32::from(ui.sweep.stats().push_errors),
        last_push_error: match ui.sweep.stats().last_push_error {
            None => "none",
            Some(dma::DmaError::Length) => "length",
            Some(dma::DmaError::Alignment) => "alignment",
            Some(dma::DmaError::Bus) => "bus",
            Some(dma::DmaError::Timeout) => "timeout",
        },
        // slowest-pass source: slowest shadow poll + its step tag (shadow.rs step_tag), shadow share of the max pass
        sh_max_us: diag.steps.max_us,
        sh_max_tag: diag.steps.max_tag as u8,
        max_pass_sh_us: diag.max_pass_sh_us,
        ep0_zlp: ep0.zlp_acks,
        ep0_setup: ep0.setups,
        ep0_out: ep0.out_without_setup,
        events: &diag.events,
    }));
}

/// Console lines of the main-loop pass statistics (LOOP?, LOOP STEPS? / NS? / SUMS? / STAGES? / READY? / BINS? / SWEEP? / BANDS?, LOOP CLEAR).
#[inline(never)]
pub(super) fn console_loop(
    out: &mut Line,
    cmd: LoopCmd,
    acq: &mut AcqState,
    ui: &mut UiState,
    diag: &mut DiagState,
) {
    match cmd {
        LoopCmd::Stat => loop_status_reply(out, ui, diag),
        LoopCmd::Steps => out.say(reply::numbers("STEPS", &diag.steps.step_max_us)),
        LoopCmd::Ns => out.say(reply::numbers("NS", &diag.steps.step_n)),
        #[cfg(feature = "debug-deep")]
        LoopCmd::Sums => {
            let (rd, cons) = acq.shadow.meas_split_cycles();
            let per_ms = u64::from(clock::CYCLES_PER_MS);
            out.say(reply::sums(&diag.steps.step_sum_us, rd / per_ms, cons / per_ms));
        }
        #[cfg(feature = "debug-deep")]
        LoopCmd::Stages => out.say(reply::stages(&diag.stages.us_n(clock::CYCLES_PER_MS / 1000))),
        #[cfg(feature = "debug-deep")]
        LoopCmd::Bins => out.say(reply::numbers("BINS", &diag.loop_stat.bins)),
        LoopCmd::Sweep => {
            let t = ui.sweep.stats().max_band_text;
            out.say(reply::sweep(
                diag.max_pass_sw_us,
                diag.max_sw_us,
                ui.sweep.stats().max_band,
                ui.sweep.stats().max_band_us,
                (ui.sweep.max_band_text_us(), t.calls, t.glyphs),
                (
                    ui.sweep.stats().deferred_total,
                    ui.sweep.stats().full_sweeps,
                    ui.sweep.stats().last_wall_us,
                ),
            ));
        }
        #[cfg(feature = "debug-deep")]
        LoopCmd::Ready => {
            // cycles -> us (CYCLES_PER_MS / 1000 cycles per us)
            let us = |k: fpgamap::shadow::ReadyKind| {
                (
                    k.sum_cyc / u64::from(clock::CYCLES_PER_MS / 1000),
                    k.n,
                    k.max_cyc / (clock::CYCLES_PER_MS / 1000),
                )
            };
            let [first, rewin] = acq.shadow.ready_cycles();
            out.say(reply::ready(us(first), us(rewin)));
        }
        #[cfg(feature = "debug-deep")]
        LoopCmd::Ev => out.say(reply::events_rec(diag.events.record_done)),
        #[cfg(feature = "debug-deep")]
        LoopCmd::Bands => out.say(reply::numbers("BANDS", ui.sweep.band_us())),
        LoopCmd::Clear => {
            diag.clear_statistics();
            // The sweep diagnostics restart with the pass statistics (max_band_us was since boot)
            ui.sweep.clear_slowest();
            // The deferred-pass counter, the full-sweep counter and the wall time restart too
            ui.sweep.clear_deferred();
            acq.shadow.clear_step_times();
            out.say(console::reply_lit(console::lit!(b"LOOP CLEARED")));
        }
        // no parser of this build makes these (console/Cargo.toml)
        #[cfg(not(feature = "debug-deep"))]
        LoopCmd::Sums
        | LoopCmd::Stages
        | LoopCmd::Bins
        | LoopCmd::Ready
        | LoopCmd::Ev
        | LoopCmd::Bands => {}
    }
}
