//! Runs over a held PEAK record, whose pops are pairs (min, max) and no samples: the Math measure
//! combines them one by one (`pop_each_to`), the FFT view takes none.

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

/// The held PEAK record of `s`, the fine sample `fine(c, f)` of channel c: the pair of 8 fine
/// samples is their min and max.
fn peak_model(s: &Setup, fine: impl Fn(usize, usize) -> f64) -> Model {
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
    let (a, b) = (lane(0), lane(1));
    let regs = s.acq().derive().regs;
    let trigger = Some((s.acq().derive().trig_sample as usize / 2, 0));
    let record =
        fpga_model::Record::new(fpga_model::Fmt::Peak, regs.ring_log2(), START, [&a, &b], trigger);
    let take = fpga_model::Take::held(vec![record], regs::status::STOPPED | regs::status::DONE_ANY);
    fpga_model::RegFile::with(take)
}

/// The levels of the Math measure of two sines of amplitude 50 codes, CH2 `deg` behind CH1, a
/// period of 4 pairs.
fn math_levels(deg: f64) -> (Setup, scope_core::meas_stream::SignalLevels) {
    let s = peak_setup();
    let mut m = peak_model(&s, |c, f| {
        let ph = if c == 0 { 0.0 } else { deg.to_radians() };
        f64::from(s.ch[c].pos) + 50.0 * libm::sin(f as f64 / 32.0 * core::f64::consts::TAU - ph)
    });
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    sh.set_math(OpChoice::of(3), [1, 1], true); // AxB, Measure Source Math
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
