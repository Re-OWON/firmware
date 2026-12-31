//! The Math low-pass over a held record: the measured values and the spectrum are those of the
//! settled trace.

use super::*;
use scope_core::take::FftSource;

/// The cutoff option Fs/399, the slowest: its start transient is the longest.
const SLOWEST: u8 = 4;

/// The packed Math choices of the low-pass of CH1 and of CH2.
const LOW_PASSES: [u8; 2] =
    [scope_core::chan_math::pack(4, SLOWEST), scope_core::chan_math::pack(5, SLOWEST)];

/// A held record with `signal(k)` codes above the ground on both channels, and on it an alternation
/// of +-`noise` codes from sample to sample, which the low-pass takes out. A stream that starts at
/// a raw sample begins `noise` codes beside the signal.
fn noisy(s: &Setup, noise: i32, signal: impl Fn(usize) -> i32) -> Model {
    let n = s.acq().depth.samples() as usize;
    let lane = |c: usize| -> Vec<i8> {
        let code = |k: usize| s.ch[c].pos + signal(k) + if k % 2 == 0 { noise } else { -noise };
        (0..n).map(|k| code(k) as i8).collect()
    };
    model_of(s, [&lane(0), &lane(1)])
}

/// The runner after the runs that measure Math over the record of `m`; with `window` each run takes
/// the 8K FFT of Math too. A run with an FFT measures one lane: CH1, CH2, then Math.
fn math_runs(s: &Setup, mut m: Model, op: u8, window: Option<fft::Window>) -> TakeRunner<'static> {
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    sh.set_math(OpChoice::of(op), [1, 1], true);
    let take = FftTake { size: FftSize::K8, source: FftSource::Math };
    for _ in 0..if window.is_some() { 3 } else { 1 } {
        let reads =
            RunReads { fft: window.map(|w| fft::FftRequest::new(take, w)), ..RunReads::default() };
        let record = RunRecord { setup: Some(s), view: REC };
        sh.start(&mut m, record, reads, 0, Holder::TakeRun).unwrap();
        run(&mut sh, &mut m, s);
        // the read of the next run waits until the Math lane of this one is sent
        sh.upload_spans(&mut m, true);
    }
    sh
}

/// Without an FFT the values come from the measure reads, with one from the points and codes of the
/// FFT. A stream that starts anew at a step of the read, or gives its first points, shows Max or
/// Min up to 10 codes beside the flat trace.
#[test]
fn extremes_of_the_math_low_pass_are_those_of_the_settled_trace() {
    let s = setup();
    for op in LOW_PASSES {
        for window in [None, Some(fft::Window::Hann)] {
            let sh = math_runs(&s, noisy(&s, 10, |_| 30), op, window);
            let levels = sh.meas(Lane::Math.slot()).levels.expect("Math levels");
            let (min, max) = (levels.min, levels.max);
            let at = std::format!("op {op}, FFT {window:?}: Min {min} Max {max}, level 30");
            assert!(max - min <= 1 && (29..=31).contains(&min), "{at}");
        }
    }
}

/// The times of a filtered square wave are the same with and without an FFT. The record starts in
/// the low half with a raw sample above the middle: taken for a point of the signal it is an edge.
#[test]
fn times_of_the_math_low_pass_are_the_same_beside_an_fft() {
    let s = setup();
    let wave = |k: usize| if k % 4096 < 2048 { -40 } else { 40 };
    for op in LOW_PASSES {
        let of = |window| {
            let got = math_runs(&s, noisy(&s, 80, wave), op, window).meas(Lane::Math.slot());
            got.timing.expect("Math times")
        };
        let alone = of(None);
        assert_eq!(alone.rising, 2, "op {op}");
        assert_eq!(alone.fall.count, 1, "op {op}");
        assert_eq!(of(Some(fft::Window::Hann)), alone, "op {op}");
    }
}

/// The 8K FFT of a longer record lies in its middle: the low-pass settles on the samples before it,
/// and the flat trace has no line but DC. A stream that starts at the first sample of the FFT puts
/// lines of up to -59 dBFS beside DC, seen with the rectangular window; the others hide the start.
#[test]
fn spectrum_of_the_math_low_pass_has_no_start_transient() {
    let s = Setup { depth: Depth::S16K, ..setup() };
    for op in LOW_PASSES {
        let sh = math_runs(&s, noisy(&s, 10, |_| 30), op, Some(fft::Window::Rect));
        let RunFft { summary, .. } = sh.fft().expect("an FFT");
        assert_eq!(summary.take.source, FftSource::Math);
        let line = (summary.peak_bin, summary.peak_code);
        assert_eq!(line, (0, fft_mcu::FLOOR_CODE), "op {op}: a line beside DC");
    }
}
