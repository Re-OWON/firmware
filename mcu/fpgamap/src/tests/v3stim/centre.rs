//! Lists of the trigger position in the display and in the record (truth TRIGPOS / CENTRE / LANE):
//! falling trigger on the default ramp (sh 11, no '# ramp' header: the sawtooth wrap = a one-sample
//! drop every 2^19 core clocks), Normal sweep.
use super::*;
use scope_core::acq::{Acq, tb_ns};
use scope_core::record_view::RecordView;
use scope_core::setup::{AcqMode, display_window};
use scope_core::timebase::Tb;
use scope_core::timebase::Tb;

pub(super) fn lists(inst: &Instrument) -> Vec<List> {
    let (dual, ch1) = (falling(), falling_ch1());
    let dual_k4 = |name, mode, hp, tb| centre(inst, name, k4(dual), (Fmt::Dual, mode), hp, tb);
    let single_k4 = |name, mode| centre(inst, name, k4(ch1), (Fmt::Single, mode), Hp::Centre, None);
    let deep = |name, depth, s, fmt| {
        centre(inst, name, Setup { depth, ..s }, (fmt, "zip"), Hp::Centre, None)
    };
    let peak = Setup { mode: AcqMode::Peak, ..k4(dual) };
    vec![
        dual_k4("centre_dual_zip", "zip", Hp::Centre, None),
        dual_k4("centre_dual_pass", "pass", Hp::Centre, None),
        dual_k4("centre_dual_interp", "interp", Hp::Centre, None),
        single_k4("centre_single_zip", "zip"),
        single_k4("centre_single_pass", "pass"),
        single_k4("centre_single_interp", "interp"),
        deep("centre_k32_zip", Depth::K32, dual, Fmt::Dual),
        deep("centre_k64_zip", Depth::K64, ch1, Fmt::Single),
        dual_k4("centre_hpos", "zip", Hp::Div2, None),
        // The recorder at the POST minimum / maximum (truth TRIGPOS, TAKELEN, CENTRE target header)
        dual_k4("centre_hpos_min", "zip", Hp::PostMin, Some(13)),
        dual_k4("centre_hpos_max", "zip", Hp::PostMax, Some(13)),
        // 500 us/div PEAK (truth tolerance 2 samples): the ramp wraps ~1.4 times per display take;
        // the first wrap in it is the trigger one, the PASS take of 1000 samples holds one wrap
        centre(inst, "centre_peak_zip", peak, (Fmt::Peak, "zip"), Hp::Centre, Some(15)),
        lane_single(inst, "lane_single_s0"),
        lane_single(inst, "lane_single_s1"),
    ]
}

/// Samples per ramp period: 2^19 core clocks at 125 MHz x the sample rate.
pub(super) fn ramp_period(a: &Acq) -> f64 {
    (1u64 << 19) as f64 * a.derive().rate_milli_sps() as f64 / 125e9
}

fn kind(m: Mode) -> &'static str {
    match m {
        Mode::Pass => "pass",
        Mode::Zip(_) => "zip",
        Mode::Interp(_) => "interp",
    }
}

/// The horizontal position of a centre list.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Hp {
    Centre,
    /// +2 div: trigger right of centre.
    Div2,
    /// The end of `Window::h_range_ps` whose record has the smallest / largest POST: the two
    /// extreme splits of the recorder.
    PostMin,
    PostMax,
}

/// `s` at time base `tb` and the position `hp`.
fn placed(s: Setup, tb: Tb, hp: Hp) -> Setup {
    let mut s = Setup { tb, ..s };
    match hp {
        Hp::Centre => {}
        // +2 div: trigger right of centre
        Hp::Div2 => s.h_pos_ps = 2 * s.acq().tb.ns() as i64 * 1000,
        Hp::PostMin | Hp::PostMax => {
            // the h_range end whose record has the smallest / largest POST (the other end = the
            // opposite)
            let (lo, hi) = Window::h_range_ps(&s.acq());
            let post = |h: i64| Setup { h_pos_ps: h, ..s }.acq().derive().regs.post;
            let (at_min, at_max) = if post(lo) < post(hi) { (lo, hi) } else { (hi, lo) };
            s.h_pos_ps = if hp == Hp::PostMin { at_min } else { at_max };
        }
    }
    s
}

/// `s` shows `mode` on `fmt` records, one ramp wrap per take, h_pos + 2 div unclamped.
fn fits(s: &Setup, (fmt, mode): (Fmt, &str), hp: Hp) -> bool {
    let hpos = hp == Hp::Div2;
    let a = s.acq();
    let w = Window::at(&a, s.h_pos_ps);
    let shift = f64::from(Window::of(&a).first() - w.first());
    let sps = a.derive().rate_milli_sps() as f64;
    Fmt::of(&a) == fmt
        && kind(w.mode) == mode
        && ramp_period(&a) > 2.0 * f64::from(w.span().max(1000))
        && (!hpos || (shift - s.h_pos_ps as f64 * sps / 1e15).abs() <= 1.0)
}

/// `s` at the time base `fixed`, or at the slowest one whose window has `shown` (`Fmt`, name of the
/// `Mode`) and whose ramp period exceeds twice the longest take (one wrap per take = the trigger).
fn centre_setup(name: &str, s: Setup, shown: (Fmt, &str), hp: Hp, fixed: Option<u8>) -> Setup {
    let (fmt, mode) = shown;
    let with_tb = |tb| placed(s, tb, hp);
    match fixed {
        Some(tb) => {
            let s = with_tb(tb);
            let a = s.acq();
            assert!(
                Fmt::of(&a) == fmt && kind(Window::at(&a, s.h_pos_ps).mode) == mode,
                "{name}: tb {tb} not {fmt:?} {mode}"
            );
            assert!(ramp_period(&a) > 1000.0, "{name}: one wrap per PASS take");
            s
        }
        None => Tb::ALL.into_iter().rev().map(with_tb).find(|s| fits(s, shown, hp)).unwrap_or_else(
            || panic!("{name}: no tb with {fmt:?} {mode} and one ramp wrap per take"),
        ),
    }
}

/// The headers '# hpos ...' and '# centre target C|none' of a `PostMin` / `PostMax` list with the
/// display window `w` and the PASS take from `start1`, clamped into the record (the trigger lies at
/// the record's edge).
fn post_headers(name: &str, s: &Setup, w: &Window, start1: i32) -> [String; 2] {
    let a = s.acq();
    let t = a.derive().trig_sample;
    let (ratio, depth) = (shown_ratio(w), a.depth.samples() as i32);
    let r = a.derive().regs;
    assert!(
        Fmt::of(&a) == Fmt::Dual && ratio == 10 && kind(w.mode) == "zip" && start1 + 1000 <= depth,
        "{name}"
    );
    assert!(
        u32::from(r.pre) + 1 + u32::from(r.post) == a.depth.samples(),
        "{name}: PRE, the trigger element and POST are the record"
    );
    assert!(start1 <= t && t < start1 + 1000, "{name}: trigger in the PASS take");
    let hpos =
        format!("# hpos h_pos_ps {} post {} pre {} split {}", s.h_pos_ps, r.post, r.pre, a.split);
    // the trigger marker column of the display take (Window::at): none where the trigger precedes
    // the first shown point (no wrap to see in take 0)
    let rel = t - w.first();
    let target = if rel >= 1 && rel < w.span() as i32 {
        format!("{:.2}", f64::from(rel) * 300.0 / f64::from(w.span()))
    } else {
        "none".into()
    };
    [hpos, format!("# centre target {target}")]
}

/// Record samples per point, of an interpolated window outputs per sample.
fn shown_ratio(w: &Window) -> u16 {
    w.interp_source().map_or(w.ratios().0, |(_, i)| i)
}

/// Take 0 = the display take (INTERP: its interp_source PASS take), take 1 = a PASS window of 1000
/// samples from trig_sample - 500. Header (replay ignores it): '# centre mode M ratio R win_len N
/// tb T' (the display window; INTERP: the interpolated window).
pub(super) fn centre(
    inst: &Instrument,
    name: &'static str,
    s: Setup,
    shown: (Fmt, &str),
    hp: Hp,
    fixed: Option<u8>,
) -> List {
    let s = centre_setup(name, s, shown, hp, fixed);
    let a = s.acq();
    let w = Window::at(&a, s.h_pos_ps);
    assert!(
        !s.roll() && w == display_window(&s, &RecordView::RUNNING),
        "{name}: the fw display window"
    );
    let t = a.derive().trig_sample;
    let ratio = shown_ratio(&w);
    let depth = a.depth.samples() as i32;
    // the PASS take inside the record (the trigger at its edge)
    let start1 = (t - 500).clamp(0, depth - 1000);
    let mut v = vec![format!(
        "# centre mode {} ratio {ratio} win_len {} tb {}",
        kind(w.mode),
        w.win_len,
        s.tb
    )];
    if matches!(hp, Hp::PostMin | Hp::PostMax) {
        v.extend(post_headers(name, &s, &w, start1));
    }
    v.extend(
        inst.ops(&s, &[scope_core::window::take_window(&w), Window::new(Mode::Pass, start1, 1000)]),
    );
    (name, v)
}

/// (truth LANE): SINGLE at 250 MSa/s (K4, CH1 falling, Normal), the same edge once on pair sample 0
/// and once on pair sample 1. Stimulus (`v3stim_lists` header, cosim_top.v ramp): sh 0 = one ramp
/// code per core clock; lane_single_s0 bofs 0: a = b = code k, merged stream x[n] = n / 2 (wrap 255
/// -> 0 on slot 0 = group a); lane_single_s1 bofs 1: b = k + 1, x[n] = (n + 1) / 2 = the s0 stream
/// one sample earlier (wrap on slot 1 = group b; trigger stage 1: SINGLE slot0 = group a, slot1 =
/// group b, hysteresis over slot 0 then slot 1). Same writes in both lists: 2 PASS takes of 1000
/// samples (500 words) from trig_sample - 500. The window counts from the trigger sample, whichever
/// of the two it is: the trigger is sample 500 of the take in both lists.
fn lane_single(inst: &Instrument, name: &'static str) -> List {
    let s = Tb::ALL
        .into_iter()
        .map(|tb| Setup { tb, ..k4(falling_ch1()) })
        .find(|s| {
            let a = s.acq();
            Fmt::of(&a) == Fmt::Single && a.derive().rate_milli_sps() == 250_000_000_000
        })
        .expect("a SINGLE 250 MSa/s K4 time base");
    let a = s.acq();
    let t = a.derive().trig_sample;
    let start1 = t - 500;
    assert!(
        start1 >= 0 && start1 + 1000 <= a.depth.samples() as i32,
        "{name}: PASS take in the record"
    );
    let pass = Window::new(Mode::Pass, start1, 1000);
    let mut v = vec![format!("# tb {}", s.tb)];
    v.extend(inst.ops(&s, &[pass, pass]));
    (name, v)
}
