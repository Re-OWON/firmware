//! A Math measure of a PEAK record: the pop pairs (min, max) of the two lanes are combined as
//! samples (`pop_each_to`), so the mean of A x B of two sines 90 degrees apart must still be 0.

use super::*;
use scope_core::acq::AcqMode;

/// A setup whose record is a PEAK one (`AcqDerived::peak_active`) of 8K samples, DUAL, whole.
fn peak_setup() -> Setup {
    let base = Setup { depth: Depth::S8K, mode: AcqMode::Peak, ..Setup::default() };
    for tb in 0..scope_core::acq::TIMEBASES as u8 {
        let s = Setup { tb, ..base };
        let acq = s.acq();
        if acq.derive().peak_active() && !acq.roll(s.sweep, s.xy) {
            return s;
        }
    }
    panic!("no PEAK timebase at 8K");
}

/// The levels of the Math measure of two sines of amplitude 50 codes, CH2 `deg` behind CH1,
/// a period of 4 pairs (8 fine samples per pair, the pair = min / max of them).
fn math_levels(deg: f64) -> (Setup, scope_core::meas_stream::SignalLevels) {
    let s = peak_setup();
    let n = s.acq().depth.samples() as usize;
    let fine = |c: usize, f: usize, ph: f64| {
        f64::from(s.ch[c].pos) + 50.0 * libm::sin(f as f64 / 32.0 * core::f64::consts::TAU - ph)
    };
    let lane = |c: usize| -> Vec<i8> {
        let ph = if c == 0 { 0.0 } else { deg.to_radians() };
        (0..n / 2)
            .flat_map(|e| {
                let v: Vec<f64> = (8 * e..8 * e + 8).map(|f| fine(c, f, ph)).collect();
                let lo = v.iter().copied().fold(f64::MAX, f64::min);
                let hi = v.iter().copied().fold(f64::MIN, f64::max);
                [libm::round(lo) as i8, libm::round(hi) as i8]
            })
            .collect()
    };
    let (a, b) = (lane(0), lane(1));
    let regs = s.acq().derive().regs;
    let trigger = Some((s.acq().derive().trig_sample as usize / 2, 0));
    let record =
        fpga_model::Record::new(fpga_model::Fmt::Peak, regs.ring_log2(), START, [&a, &b], trigger);
    let take = fpga_model::Take::held(vec![record], regs::status::STOPPED | regs::status::DONE_ANY);
    let mut m = fpga_model::RegFile::with(take);
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    sh.set_math(OpChoice::of(3), [1, 1], true); // AxB, Measure Source Math
    sh.start(
        &mut m,
        RunRecord { setup: Some(&s), held: true, view: REC },
        RunReads::default(),
        0,
        scope_core::readout::Holder::TakeRun,
    )
    .unwrap();
    run(&mut sh, &mut m, &s);
    let levels = sh.meas(Lane::Math.slot()).levels.expect("Math levels");
    (s, levels)
}

/// The pairs (min, max) of the lanes are multiplied one by one: the mean of this product of two
/// sines 90 degrees apart is not the real power (0) but about 20 codes, in phase it is right only
/// by chance of the pair phase. So the reader gives no Mean / RMS of A x B in a PEAK record.
#[test]
fn product_mean_and_rms_of_a_peak_record_are_not_shown() {
    use scope_core::chan_math::Unit;
    use scope_core::measure::{Kind, StatsRaw, Update, math_value};
    for deg in [0.0, 90.0] {
        let (s, levels) = math_levels(deg);
        let u = Update::of(Some(levels), None, None, StatsRaw::default()).unwrap();
        for k in [Kind::Mean, Kind::Rms] {
            assert_eq!(math_value(&u, &s, Unit::Product(1_000_000_000), k), None, "{deg} {k:?}");
            assert!(math_value(&u, &s, Unit::Uv(1_000_000), k).is_some(), "{deg} A+B {k:?}");
        }
        assert!(math_value(&u, &s, Unit::Product(1_000_000_000), Kind::Min).is_some());
    }
}
