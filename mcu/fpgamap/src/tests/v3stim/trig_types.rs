//! Lists of the non-edge trigger types (truth TQPOS / TQHOLD): pulse width, timeout, runt, slope
//! and window, each with a holdoff. The expected event of a type on the ramp is derived from the
//! trigger spec and checked against the trigger model before the list is written.
use super::*;
use fpga_model::trigger::{RowWrite, TrigModel, TrigRows, TrigSettings};
use scope_core::acq::{TrigKind, TrigQual, TrigRegs};
use scope_core::setup::SegLp;
use scope_core::timebase::Tb;

/// The trigger spec: clocks after the ramp wrap (raw -128) where the type's event lies, for a
/// rising sawtooth of 2^sh clocks per code (first clock at code x: (x + 128) << sh); None = the
/// type does not fire on this stimulus. `binv`: SINGLE stream (a, -1 - a) (cosim ADC b = ~ramp).
fn tq_window(r: &TrigRegs, sh: u32, binv: bool) -> Option<(u32, u32)> {
    let (hi, lo) = (i32::from(r.hi as u8 as i8), i32::from(r.lo as u8 as i8));
    let c = |x: i32| ((x + 128) as u32) << sh;
    let (kind, shorter, falling) = (r.kind & 7, r.kind & 8 != 0, r.slope & 1 == 1);
    let cond = |elapsed: u32| if shorter { elapsed < r.time } else { elapsed > r.time };
    match (kind, falling, binv) {
        // pulse width, falling = a low pulse: from the wrap (state 1 -> 0 at <= lo) back to idle at
        // >= hi
        (1, true, false) => cond(c(hi)).then_some((c(hi), c(hi))),
        // timeout, rising: idle (low) from the wrap (edge to idle) until >= hi; fires once the time
        // has passed (or at the first armed / holdoff-free clock after it, in the same idle stay)
        (2, false, false) => (r.time < c(hi)).then_some((r.time, c(hi) - 1)),
        // runt, rising, SINGLE (a, -1 - a): both samples mid while lo < a < -1 - lo; the stretch
        // ends at a = -1 - lo (b = lo: back to idle) without reaching hi (-2 - lo < hi), depth: the
        // peak -2 - lo >= lo + 4 (RUNT_DEPTH)
        (3, false, true) => (-2 - lo < hi && -2 - lo >= lo + 4).then_some((c(-1 - lo), c(-1 - lo))),
        // slope, rising: from the last idle sample (code lo + 1 = first above lo) to the first
        // active one (>= hi)
        (4, false, false) => cond(c(hi) - c(lo + 1)).then_some((c(hi), c(hi))),
        // window, falling: the inside set = the first sample in [lo + 4, hi - 4] on the rising ramp
        (5, true, false) => (hi - lo >= 8).then_some((c(lo + 4), c(lo + 4))),
        _ => panic!(
            "no trigger rule (docs/developer/33-trigger.md) derived for type {kind} falling {falling} \
                 binv {binv}"
        ),
    }
}

/// The events of the FPGA trigger model on the rows `r` with holdoff `holdoff` in `n` clocks of the
/// ramp. One event per arm rise: arm drops for 4 clocks after each event (the recorder's re-arm).
fn model_events(name: &str, r: &TrigRegs, holdoff: u32, n: u32, sh: u32, binv: bool) -> Vec<u32> {
    let ramp = |t: u32| (((t >> sh) & 0xFF) as i32 - 128) as i8;
    let rows = TrigRows {
        type_word: r.kind,
        time: r.time,
        holdoff,
        source: r.source,
        slope: r.slope,
        hi: [r.hi, r.hi],
        lo: [r.lo, r.lo],
    };
    let (mut m, st) = (TrigModel::new(), TrigSettings::from_rows(rows, binv));
    let (mut ev, mut rearm) = (vec![], 0u32);
    for t in 0..n {
        let row = if t == 0 { RowWrite::Restart } else { RowWrite::None };
        let x = ramp(t);
        if let Some(e) =
            m.clock(&st, x, if binv { !x } else { x }, t >= 16 && t >= rearm, false, row)
        {
            assert!(!e.forced, "{name}");
            ev.push(e.idx);
            rearm = t + 4;
        }
    }
    ev
}

/// One list of a non-edge trigger type with a non-zero holdoff, Normal sweep, CH1 source, on a fast
/// cosim ramp (header '# ramp sh N'; SINGLE runt: '# ramp binv 1' = ADC b = ~ramp, so the SINGLE
/// stream a, b, a, b holds a runt). Every type fires once per ramp period at a fixed phase after
/// the ramp wrap (`tq_window`); the K4 record is segmented (4 segments) so the SEG_TIME rows give
/// the spacing of consecutive triggers: holdoff H < spacing <= H + one ramp period (the trigger
/// spec, holdoff; H above the segment re-arm, so the holdoff is the binding gap). List: start()
/// (segments 2 = 4), a PASS window over the whole record, one run take (the newest finished
/// segment), the sequence wait, SEG_COUNT, then per segment k of 3, 0, 1, 2: SEG_SEL k, its
/// SEG_TIME rows, a hold take.
fn tq(inst: &Instrument, name: &'static str, s: Setup, sh: u32, binv: bool) -> List {
    let seg_lp = SegLp::of_segments(2);
    let s = Setup { sweep: Sweep::Normal, depth: Depth::K4, seg_lp, ..s };
    let a = s.acq();
    let r = s.trig().regs();
    let ar = a.derive().regs;
    let single = ar.interleave;
    assert_eq!(single, binv, "{name}: binv = the SINGLE runt list");
    let segments = a.derive().segments();
    assert_eq!(segments, 4, "{name}");
    let period = 256u32 << sh; // ramp period in clocks
    let (w0, w1) = tq_window(&r, sh, binv)
        .unwrap_or_else(|| panic!("{name}: does not fire by docs/developer/33-trigger.md §2.1"));
    // the fpga trigger model on the same rows and stimulus agrees (holdoff 0: one event per period;
    // then the holdoff)
    let run = |h: u32, n: u32| model_events(name, &r, h, n, sh, binv);
    assert!(4 * period < 1 << 17, "{name}: beat idx unwrapped");
    let ev = run(0, 4 * period);
    assert!(
        ev.len() >= 3 && ev[1..].iter().all(|&i| (w0..=w1).contains(&(i % period))),
        "{name}: model {ev:?} vs {w0}..{w1}"
    );
    // spc = samples per clock (DUAL: one per reload interval; SINGLE: two)
    let spc = f64::from(1 + u32::from(single)) / f64::from(ar.sample_reload() + 1);
    let depth = a.depth.samples() as i32;
    let t = a.derive().trig_sample;
    assert!(
        (f64::from(w1) * spc) as i32 + 8 < t,
        "{name}: the wrap before the trigger lies in the record"
    );
    let per_seg = (f64::from(depth + 64) / (f64::from(period) * spc)).ceil() as u32 + 1;
    assert!(
        r.holdoff > per_seg * period,
        "{name}: holdoff {} above the segment re-arm {} periods",
        r.holdoff,
        per_seg
    );
    let hev = run(r.holdoff, 4 * r.holdoff.max(4 * period));
    assert!(hev.len() >= 3, "{name}: holdoff model events {hev:?}");
    for p in hev.windows(2) {
        let d = (p[1] + (1 << 17) - p[0]) % (1 << 17);
        assert!(
            d > r.holdoff && d <= r.holdoff + period,
            "{name}: holdoff model spacing {d} {hev:?}"
        );
    }
    let sels = [3u8, 0, 1, 2];
    let whole = Window::new(Mode::Pass, 0, depth as u16);
    let mut v = Vec::<String>::new();
    v.extend(inst.ops(&s, &[whole]));
    for (row, val) in [(0x35u8, r.hi), (0x36, r.lo), (0x32, r.slope), (0x3F, r.kind)] {
        assert!(
            v.iter().any(|l| *l == format!("W {row:02x} {val:04x}")),
            "{name}: truth.py reads row {row:#x}"
        );
    }
    let wait_clk = (per_seg + 1) * period + (segments - 1) * (r.holdoff + period);
    v.push(format!("D {}", (u64::from(wait_clk) * 8).div_ceil(1000) + 50));
    v.push(format!("R {:02x}", crate::regs::addr::SEG_COUNT));
    for k in sels {
        v.extend(segment_time(k));
        v.extend(take(&s, &whole));
    }
    (name, v)
}

/// time / holdoff indices (`scope_core::acq::trig_time_ns`): 6 = 2 us, 7 = 5 us; holdoff 11 = 50
/// us, 12 = 100 us, 13 = 200 us.
fn qualifier(kind: TrigKind, time: u8, holdoff: u8) -> TrigQual {
    TrigQual { kind, time, holdoff, ..TrigQual::EDGE }
}

pub(super) fn lists(inst: &Instrument) -> Vec<List> {
    let fast = Setup { tb: Tb::Ns50, ..Setup::default() };
    let low = Setup { slope: Slope::Falling, ..fast };
    let pulse = Setup { trig_qual: qualifier(TrigKind::Pulse, 7, 12), ..low };
    let timeout =
        Setup { trig_level_px: -40, trig_qual: qualifier(TrigKind::Timeout, 6, 13), ..fast };
    let runt = Setup { trig_qual: qualifier(TrigKind::Runt, 0, 11), ..single() };
    let slope_qual = TrigQual { shorter: true, band: 2, ..qualifier(TrigKind::Slope, 7, 12) };
    let slope = Setup { trig_level_px: -20, trig_qual: slope_qual, ..fast };
    let window_qual = TrigQual { band: 1, ..qualifier(TrigKind::Window, 0, 12) };
    let window = Setup { trig_qual: window_qual, ..low };
    vec![
        tq(inst, "trig_pulse", pulse, 3, false),
        tq(inst, "trig_timeout", timeout, 3, false),
        tq(inst, "trig_runt", runt, 2, true),
        tq(inst, "trig_slope", slope, 3, false),
        tq(inst, "trig_window", window, 3, false),
    ]
}
