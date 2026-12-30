//! Host test (FWHOST harness + the fpga-model FIFO): Average and Max hold over a change of zoom, on
//! the runs the loop's own start builds (`loop_run`).
use super::held_short_tests::{loop_run, model_of};
use crate::console_cmd::host_harness::Harness;
use scope_core::fft_mcu::COLUMNS;

/// The sample rate the columns are read with, in mHz.
const RATE_MILLI_SPS: u64 = 1_000_000_000;
/// The periods in samples of the tone before and of the tone at the change: both are in the view
/// from 0 Hz at every zoom.
const BEFORE: usize = 32;
const NOW: usize = 20;
/// 20 dB in codes of 1/64 octave of power.
const DB20: i32 = 425;

/// Loop runs on a record of a sine of `period` samples until `count` of them brought a new spectrum.
fn spectra(h: &mut Harness, ms: &mut u32, period: usize, count: u32) {
    let setup = h.s.acq.app.acq_setup().expect("the running setup");
    let sine = |k: usize, _| {
        let turn = (k % period) as f64 / period as f64;
        (60.0 * (turn * std::f64::consts::TAU).sin()).round() as i8
    };
    let mut fresh = 0;
    for _ in 0..4 * count {
        *ms += 1000;
        let carries = loop_run(&mut h.s.acq, &mut model_of(&setup, sine), &setup, *ms);
        fresh += u32::from(carries.expect("the run starts"));
        if fresh == count {
            return;
        }
    }
    panic!("{fresh} of {count} spectra");
}

/// The drawn trace: its zoom, and the level of the tone of `period` samples over the strongest
/// column more than 3 columns beside every tone of `tones`.
fn over_the_rest(h: &Harness, period: usize, tones: &[usize]) -> (u8, i32) {
    let run = &h.s.acq.take_run;
    let view = run.fft().expect("an FFT result").summary.view.expect("a view").0;
    let (trace, columns) = (&run.fft_traces()[0], scope_core::fft::columns(&view));
    let near = |c: usize, period: usize, off: usize| {
        let at = |c| columns.centre_milli_hz(c, RATE_MILLI_SPS);
        at(c).abs_diff(RATE_MILLI_SPS / period as u64) <= off as u64 * (at(1) - at(0))
    };
    let strongest = |of: &dyn Fn(usize) -> bool| {
        (0..COLUMNS).filter(|&c| of(c)).map(|c| trace.code(c)).max().expect("a column")
    };
    let rest = strongest(&|c| !tones.iter().any(|&p| near(c, p, 3)));
    (view.zoom, strongest(&|c| near(c, period, 1)) - rest)
}

/// Average and Max hold start afresh with a change of zoom: the next spectrum draws only the signal
/// of now, in the column of its frequency. A held trace kept over the change would show lines at frequencies that are not
/// in the signal.
#[test]
fn average_and_max_hold_start_afresh_with_a_change_of_zoom() {
    for mode in ["AVERage", "MAXHold"] {
        let mut h = Harness::boot(crate::test_drive::drive());
        assert_eq!(h.line(":FFT:DISP ON;:FFT:DISP?"), "ON\n");
        h.line(&format!(":FFT:MODE {mode}"));
        h.passes(300);
        let mut ms = 10_000;
        // both tones stand in the held trace: 5 steps of the average (1/8 each) bring the new one
        // up to where the old one has come down to
        let hold_both = |h: &mut Harness, ms: &mut u32, what: &str| {
            spectra(h, ms, BEFORE, 5);
            for period in [BEFORE, NOW] {
                let (_, level) = over_the_rest(h, period, &[BEFORE, NOW]);
                assert!(level > DB20, "{what}: the hold of 1 / {period} {level}");
            }
        };
        spectra(&mut h, &mut ms, NOW, 1);
        hold_both(&mut h, &mut ms, mode);
        for (zoom, factor) in [(1, 2), (2, 5), (3, 10), (0, 1)] {
            let what = format!("{mode}, zoom x{factor}");
            h.line(&format!(":FFT:ZOOM {factor}"));
            spectra(&mut h, &mut ms, NOW, 1);
            let (drawn, level) = over_the_rest(&h, NOW, &[NOW]);
            assert_eq!(drawn, zoom, "{what}");
            assert!(level > DB20, "{what}: only the tone of now {level}");
            hold_both(&mut h, &mut ms, &what);
        }
    }
}
