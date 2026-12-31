//! Runs over a held PEAK record, whose pops are pairs (min, max) and no samples: the Math measure
//! reads the bounds the display draws (`pop_each_to`), the FFT view takes none.

use super::*;
use scope_core::acq::AcqMode;

/// A setup whose record is a PEAK one (`AcqDerived::peak_active`) of 8K samples, DUAL, whole.
fn peak_setup() -> Setup {
    let base = Setup { depth: Depth::S8K, mode: AcqMode::Peak, ..Setup::default() };
    for tb in scope_core::timebase::Tb::ALL {
        let s = Setup { tb, ..base };
        let acq = s.acq();
        if acq.derive().peak_active() && !acq.roll(s.sweep, s.xy) {
            return s;
        }
    }
    panic!("no PEAK timebase at 8K");
}

/// The codes of a PEAK record of `s`, the fine sample `fine(c, f)` of channel c: the pair of 8 fine
/// samples is their min and max.
fn peak_lanes(s: &Setup, fine: impl Fn(usize, usize) -> f64) -> [Vec<i8>; 2] {
    let n = s.acq().depth.samples() as usize;
    let lane = |c: usize| -> Vec<i8> {
        (0..n / 2)
            .flat_map(|e| {
                let v: Vec<f64> = (8 * e..8 * e + 8).map(|f| fine(c, f)).collect();
                let lo = v.iter().copied().fold(f64::MAX, f64::min);
                let hi = v.iter().copied().fold(f64::MIN, f64::max);
                [libm::round(lo) as i8, libm::round(hi) as i8]
            })
            .collect()
    };
    [lane(0), lane(1)]
}

/// The held PEAK record of `s` with the codes `peak_lanes`.
fn peak_model(s: &Setup, fine: impl Fn(usize, usize) -> f64) -> Model {
    let [a, b] = peak_lanes(s, fine);
    let regs = s.acq().derive().regs;
    let trigger = Some((s.acq().derive().trig_sample as usize / 2, 0));
    let record =
        fpga_model::Record::new(fpga_model::Fmt::Peak, regs.ring_log2(), START, [&a, &b], trigger);
    let take = fpga_model::Take::held(vec![record], regs::status::STOPPED | regs::status::DONE_ANY);
    fpga_model::RegFile::with(take)
}

/// The fine sample `f` of channel `c` of two sines of amplitude 50 codes, CH2 `deg` behind CH1, a
/// period of 4 pairs.
fn sines(s: &Setup, deg: f64) -> impl Fn(usize, usize) -> f64 + '_ {
    move |c, f| {
        let ph = if c == 0 { 0.0 } else { deg.to_radians() };
        f64::from(s.ch[c].pos) + 50.0 * libm::sin(f as f64 / 32.0 * core::f64::consts::TAU - ph)
    }
}

/// The levels of the Math measure (the packed choice `op`) of `sines`.
fn math_levels(op: u8, deg: f64) -> (Setup, scope_core::meas_stream::SignalLevels) {
    let s = peak_setup();
    let mut m = peak_model(&s, sines(&s, deg));
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    sh.set_math(OpChoice::of(op), [1, 1], true); // Measure Source Math
    sh.start(
        &mut m,
        RunRecord { setup: Some(&s), view: REC },
        RunReads::default(),
        0,
        scope_core::readout::Holder::TakeRun,
    )
    .unwrap();
    run(&mut sh, &mut m, &s);
    let levels = sh.meas(Lane::Math.slot()).levels.expect("Math levels");
    (s, levels)
}

/// Min, Max, Pk-pk and Ampl are the extremes of the band the display draws. For A-B of two sines
/// 180 degrees apart the pairs taken one by one (max with max, min with min) read far too small.
#[test]
fn math_extremes_of_a_peak_record_are_those_of_the_drawn_band() {
    use scope_core::chan_math::{PairStream, STAGE_POPS, pack};
    for op in [1, 2, 3, pack(4, 4), pack(5, 4)] {
        let (s, got) = math_levels(op, 180.0);
        let math = OpChoice::of(op).expect("an op").math(&s, [1, 1]);
        let lanes = peak_lanes(&s, sines(&s, 180.0))
            .map(|l| -> Vec<u16> { l.into_iter().map(|c| u16::from(c as u8)).collect() });
        let (mut display, mut band) = (PairStream::new(math, true), vec![]);
        for (a, b) in lanes[0].chunks(STAGE_POPS).zip(lanes[1].chunks(STAGE_POPS)) {
            let mut out = [0i16; STAGE_POPS];
            display.lane_a(a);
            let n = display.lane_b(b, &mut out);
            band.extend_from_slice(&out[..n]);
        }
        let drawn = &band[2 * math.settle_points() as usize..];
        let (lo, hi) = (*drawn.iter().min().unwrap(), *drawn.iter().max().unwrap());
        assert_eq!((got.min.into(), got.max.into()), (lo, hi), "op {op}");
        assert_eq!(i16::from(got.pkpk()), hi - lo, "Pk-pk, op {op}");
    }
}

/// The band of a product does not tell its mean: of two sines 90 degrees apart it is not the real
/// power (0). No op has an RMS: A+B of two sines 180 degrees apart is 0, its band is not.
#[test]
fn values_a_peak_band_does_not_tell_are_not_shown() {
    use scope_core::chan_math::Unit;
    use scope_core::measure::{Kind, StatsRaw, Update, math_value};
    for deg in [0.0, 90.0] {
        let (s, levels) = math_levels(3, deg);
        let u = Update::of(Some(levels), None, None, StatsRaw::default()).unwrap();
        for k in [Kind::Mean, Kind::Rms] {
            assert_eq!(math_value(&u, &s, Unit::Product(1_000_000_000), k), None, "{deg} {k:?}");
        }
        assert!(math_value(&u, &s, Unit::Uv(1_000_000), Kind::Mean).is_some(), "{deg} A+B");
        assert_eq!(math_value(&u, &s, Unit::Uv(1_000_000), Kind::Rms), None, "{deg} A+B");
        assert!(math_value(&u, &s, Unit::Product(1_000_000_000), Kind::Min).is_some());
    }
}

/// Acquisition Peak, RUN/STOP, then the FFT view on: the pairs (min, max) of a sine of 256 pairs
/// would give a line at half the sample rate that is not in the signal. The record has no FFT, the
/// label says so and the time traces stay; the same setup at a time base whose record holds samples
/// (`AcqDerived::peak_active` false) has one.
#[test]
fn a_held_peak_record_has_no_spectrum() {
    let view = fft::Fft { on: true, size: fft::Size::K8, ..fft::Fft::DEFAULT };
    let start = |s: &Setup, m: &mut Model| {
        let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
        sh.set_fft_view(&view);
        let fft = fft::view_take(Some(view), [true, true], Some(s.depth.samples()));
        let reads = RunReads { fft, ..RunReads::default() };
        let record = RunRecord { setup: Some(s), view: REC };
        sh.start(&mut *m, record, reads, 0, Holder::TakeLoop).unwrap();
        run(&mut sh, m, s);
        assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{:?}", sh.outcome);
        sh
    };
    let pairs = peak_setup();
    // noise of 20 codes on the tone: each pair holds its extremes
    let mut m = peak_model(&pairs, |_, f| {
        let tone = 50.0 * libm::sin(f as f64 / 2048.0 * core::f64::consts::TAU);
        tone + if f % 2 == 0 { 20.0 } else { -20.0 }
    });
    let sh = start(&pairs, &mut m);
    // the strongest column of the upper quarter of the span, far from the tone
    let line = (scope_core::fft_mcu::COLUMNS * 3 / 4..scope_core::fft_mcu::COLUMNS)
        .filter_map(|c| sh.fft_traces()[0].dbfs_code(c).map(|v| (fft::code_db_tenths(v as i16), c)))
        .max();
    assert_eq!(line, None, "(tenths of a dBFS, column) of a line that is not in the signal");
    assert!(sh.fft_peak().is_none() && sh.fft_lacks_record(&pairs, &REC));
    let ch2 = scope_core::channel::ChannelId::Ch2; // the lane of one spectrum
    assert!(sh.shown_spectrum(ch2).is_none(), "the time trace stays");
    // a fast time base: no column holds two pairs, so the record is one of samples
    let samples = Setup { tb: scope_core::timebase::Tb::Us5, ..pairs };
    assert!(samples.mode.is_peak() && !samples.acq().derive().peak_active());
    let sh = start(&samples, &mut model(&samples));
    assert!(sh.fft_peak().is_some() && !sh.fft_lacks_record(&samples, &REC));
    assert!(sh.shown_spectrum(ch2).is_some(), "the spectrum");
}
