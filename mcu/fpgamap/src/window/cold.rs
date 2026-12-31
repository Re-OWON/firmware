//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use scope_core::acq::Acq;
use scope_core::channel::ChannelId;
use scope_core::trig_align::{Edge, SRC_MAX, Take, phase_of, trig_index};

/// Where the trace of a screen read-out starts in an INTERP window (`scope_core::trig_align`).
#[derive(Clone, Copy)]
pub enum TraceStart<'a> {
    /// At the nominal place; so is every other window.
    Nominal,
    /// After this skip: the place of a held record.
    Skip(u16),
    /// Where the display draws the running record of `acq`: with the crossing of `edge` or `other`
    /// (`Edge::of_record`) in the lane of `source` at the trigger column. Nominal without a
    /// crossing, and in a window that the display does not align (`spans::aligned_ratio`).
    Crossing { acq: &'a Acq, source: ChannelId, edge: Edge, other: Option<Edge> },
}

/// How many screen points a read-out makes and which of them it leaves out: `points` in all,
/// without the first `skip` and the last `tail`.
#[derive(Clone, Copy)]
pub struct ScreenCut<'a> {
    pub points: usize,
    pub skip: usize,
    pub tail: usize,
    pub start: TraceStart<'a>,
}

/// The taken, READY record of lane `ch` (a take of `take_window(display)`, see `screen_take`;
/// `single` = the record format, `Place`; `record` = the samples of the record,
/// `scope_core::setup::Partial::samples`) as `points` screen points; the caller releases the take.
/// The window's win_len points (`window_points`: INTERP = the MCU interpolation of the PASS source
/// take, as the display draws it) map to the `points` nearest-left: point k = window point k *
/// win_len / points (a ZIP window's (max, min) pairs stay in order). The first `skip` points
/// (`Window::screen_skip`: a running roll record's stale part) and the last `tail` points (a cut
/// deep record's points after its written part, `Window::screen_cut`) are popped but not emitted:
/// `emit` gets exactly `points - skip - tail` codes (skip + tail <= points). A code is a screen
/// pixel (25 per division, 0 = the centre, the trace position included; as csv.rs), i.e. one signed
/// byte.
// Use: SCPI read-out only.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn screen_points_cut<B: Bus>(
    bus: &mut B,
    ch: ChannelId,
    single: bool,
    display: &Window,
    record: Samples,
    cut: ScreenCut<'_>,
    mut emit: impl FnMut(i8),
) {
    let ScreenCut { points, skip, tail, start } = cut;
    let n = (display.win_len as usize).clamp(1, WIN_MAX as usize);
    let end = points.saturating_sub(tail);
    let (mut j, mut k) = (0usize, 0usize);
    let mut push = |code: i8| {
        // window point j emits the screen points that map to it
        while k < points && k * n / points == j {
            if k >= skip && k < end {
                emit(code);
            }
            k += 1;
        }
        j += 1;
    };
    let count = take_pops(display);
    match (start, crate::spans::aligned_ratio(display, count)) {
        (TraceStart::Crossing { acq, source, edge, other }, Some(ratio)) => {
            // the whole source first: the crossing of the source channel places both
            let mut buf = [[0i8; SRC_MAX]; 2];
            crate::spans::read_source(bus, single, display, record, count, &mut buf);
            let [x, shown] = [source, ch].map(|ch| &buf[ch.index()][..count as usize]);
            let edge = edge.nearest(other, x, trig_index(display, acq));
            let skip = phase_of(&Take { x, win: display, acq, ratio, edge }).skip;
            let mut trace = scope_core::interp::Shift::<1>::with_skip(ratio, display.win_len, skip);
            for &v in shown {
                trace.push([v], |[code]| push(code));
            }
        }
        _ => {
            let skip = if let TraceStart::Skip(skip) = start { Some(skip) } else { None };
            window_points(bus, single, display, record, count, skip, |lanes| {
                push(lanes[ch.index()]);
            });
        }
    }
    // a short take (cannot happen with take_pops) still answers `points` codes
    while k < points {
        if k >= skip && k < end {
            emit(0);
        }
        k += 1;
    }
}

/// Screen read-out take of the window `win` (`take_window` of the display window), placed `at`;
/// `roll` and `rec` as `take_record`. False = no take (no record held).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn screen_take<B: Bus>(
    bus: &mut B,
    win: &Window,
    at: Place,
    roll: bool,
    rec: &RecordView,
    claim: &mut Claim<'_>,
) -> bool {
    write(bus, win, at);
    take_record(bus, roll, rec, claim)
}
