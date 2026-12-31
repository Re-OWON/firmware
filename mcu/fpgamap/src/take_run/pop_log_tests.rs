//! The recorded pops of the take runs that `poll_log_tests` leaves out: every Math option on Sample
//! and Peak-detect records, drawn and measured, an FFT view over each (a Peak-detect record gets no
//! FFT take), and the decode reads beside them. Per run: the pops, the bursts and the digests of
//! the bus accesses in order, the decode pops, the drawn lanes, the results and the arena.

use super::*;
use scope_core::acq::AcqMode;
use scope_core::chan_math::{MATH_OPTIONS, pack};
use scope_core::timebase::Tb;

/// One run a Math option, `cutoff` = the filter's option: the display read alone, then measured.
fn math_run(s: &Setup, option: u8, cutoff: u8, reads: RunReads) -> String {
    let mut log = Log::new();
    set_math(&mut log.sh, pack(option, cutoff));
    let mut m = pairs_model(s);
    log.run(&mut m, Case::of(s, reads), None);
    assert!(log.text.contains(" spans 7"), "the run failed: {}", log.text);
    log.text.lines().skip_while(|l| !l.contains("pops")).fold(String::new(), |t, l| t + l + "\n")
}

/// `model` also for a Peak-detect setup: its FIFO words are pairs of both channels alike.
fn pairs_model(s: &Setup) -> Model {
    let (acq, chans) = (s.acq(), [record(0), record(1)]);
    let n = acq.depth.samples() as usize;
    let (ring, trigger) =
        (acq.derive().regs.ring_log2(), Some((acq.derive().trig_sample as usize, 0)));
    let codes = [&chans[0][..n], &chans[1][..n]];
    let record = fpga_model::Record::new(fpga_model::Fmt::Dual, ring, START, codes, trigger);
    let ended = regs::status::STOPPED | regs::status::DONE_ANY;
    fpga_model::RegFile::with(fpga_model::Take::held(vec![record], ended))
}

/// The one call of the option setter.
fn set_math(sh: &mut TakeRunner, op: u8) {
    sh.set_math(OpChoice::of(op), [10, 1], true);
}

fn all_pops() -> String {
    let dual = Setup { trig_source: scope_core::channel::ChannelId::Ch2, ..setup() };
    let math = scope_core::take::FftSource::Math;
    let mut text = String::new();
    for mode in [AcqMode::Sample, AcqMode::Peak] {
        // the fastest timebases interpolate, the slow ones bin many points a column
        for tb in [Tb::Ns10, dual.tb, dual.tb.slower(4)] {
            let s = Setup { mode, tb, ..dual };
            for option in 1..MATH_OPTIONS.count() as u8 {
                writeln!(text, "{mode:?} tb {tb:?} {}", MATH_OPTIONS.get(option as usize)).unwrap();
                text += &math_run(&s, option, 1, decode_of(Lane::DecodePairs));
            }
        }
        let s = Setup { mode, ..dual };
        text += &math_run(&s, 2, 0, fft_of(FftSize::K8, math, false));
        for lane in [Lane::Ch1, Lane::Ch2] {
            text += &math_run(&s, 0, 0, decode_of(lane));
        }
    }
    text
}

/// What the runs gave when they were recorded (as `poll_log_tests::RECORDED`).
const RECORDED: &str = include_str!("pop_log.txt");

#[test]
fn every_math_option_repeats_the_recorded_pops() {
    let text = all_pops();
    for (k, (now, recorded)) in text.lines().zip(RECORDED.lines()).enumerate() {
        assert_eq!(now, recorded, "line {k} of\n{text}");
    }
    assert_eq!(text.lines().count(), RECORDED.lines().count(), "\n{text}");
}

/// The timing of each measured channel is that of its record read as pairs in PEAK mode and as
/// plain samples in Sample mode; the other reading gives another result.
#[test]
fn a_peak_record_is_timed_as_pairs_and_a_sample_record_is_not() {
    let dual = Setup { trig_source: scope_core::channel::ChannelId::Ch2, ..setup() };
    for (mode, pairs) in [(AcqMode::Sample, false), (AcqMode::Peak, true)] {
        let s = Setup { mode, ..dual };
        let (mut log, mut m) = (Log::new(), pairs_model(&s));
        log.run(&mut m, Case::of(&s, RunReads::default()), None);
        assert!(log.text.contains(" spans 7"), "the run failed: {}", log.text);
        for slot in 0..2 {
            let pops = lane_pops(&m, slot, s.acq().depth.samples() as usize);
            let timing = log.sh.meas(slot).timing;
            assert_eq!(timing, Some(direct_timing(&pops, pairs)), "{mode:?} channel {slot}");
            assert_ne!(timing, Some(direct_timing(&pops, !pairs)), "{mode:?} channel {slot}");
        }
    }
}
