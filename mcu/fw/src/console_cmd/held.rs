//! Console domain handler: the Hold / decode query lines `DECODE?`, `MASK?`, `ETS?` (cold: memory.x
//! slow block by module pattern). The reply texts are `console::reply::held`.
use crate::Hw;
use crate::pass::state::AcqState;
use console::reply::held as reply;
use console::{HeldCmd, Line};

/// The held-record queries; each reply is built in its own function.
#[inline(never)]
pub(super) fn console_held(out: &mut Line, cmd: HeldCmd, hw: &mut Hw, acq: &mut AcqState, ms: u32) {
    match cmd {
        HeldCmd::Decode => decode_query_reply(out, hw, acq, ms),
        HeldCmd::Mask => mask_query_reply(out, acq),
        HeldCmd::Ets => ets_query_reply(out, acq),
    }
}

/// `DECODE?`: the decode job state and its first entries.
fn decode_query_reply(out: &mut Line, hw: &mut Hw, acq: &mut AcqState, ms: u32) {
    // The job's list (empty until done); first = <= 16 entries (UART bytes / kind tokens)
    let o = acq.app.settings().decode();
    let want = crate::pass::take_run::decode_want(&mut hw.fpga, acq);
    let held =
        acq.app.acq_setup().as_ref().is_some_and(|s| acq.acquire.engine.held(&mut hw.fpga, s));
    let phase = acq.decode.phase();
    let st = acq.decode.stats();
    let (entries, _) = acq.decode.entries();
    let (live, age) = acq.decode.live_stats(ms);
    out.say(reply::decode_status(&reply::DecodeStatus {
        on: scope_core::decode::menu::is_on(o),
        held,
        done: phase == scope_core::decode::job::Phase::Done,
        n: entries.len() as u32,
        state: phase.tag(),
        why: acq.decode.why(want.err()),
        fed: st.fed,
        span: st.span,
        takes: st.takes,
        live,
        age,
        err: entries.iter().filter(|e| e.fault != scope_core::decode::uart::Fault::None).count()
            as u32,
        baud: scope_core::decode::menu::bus_rate(o),
        input: scope_core::decode::menu::input_name(o),
        proto: scope_core::decode::menu::protocol(o),
        first: &entries[..entries.len().min(16)],
    }));
}

/// `MASK?`: the menu's Hold mode (as the fw reads it at every take-run start) and the mask counts.
fn mask_query_reply(out: &mut Line, acq: &mut AcqState) {
    let counts = acq.take_run.hold().mask_counts();
    let u = acq.app.settings();
    out.say(reply::mask_status(
        scope_core::hold::HOLD_OPTIONS[u.hold() as usize],
        counts.tested,
        counts.failed,
        u.on_fail_stop(),
    ));
}

/// `ETS?`: the Hold's ETS facts (scope-core hold_ets.rs `Hold::ets_report`).
fn ets_query_reply(out: &mut Line, acq: &mut AcqState) {
    let r = acq.take_run.hold().ets_report();
    out.say(reply::ets_status(r.state.name(), r.filled, r.total, r.fed, r.rejected, &r.hist));
}
