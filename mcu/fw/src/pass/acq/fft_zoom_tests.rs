//! Host test (FWHOST harness + the fpga-model FIFO): Average and Max hold over a change of zoom or
//! of the setup, on the runs the loop's own start builds (`loop_run`).
use super::held_short_tests::{LENGTH_8K, held_then_fft, loop_run, model_of};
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

/// Loop runs on a record of a sine of `period` samples until `count` of them took a spectrum.
fn spectra(h: &mut Harness, ms: &mut u32, period: usize, count: u32) {
    let setup = h.s.acq.app.acq_setup().expect("the running setup");
    let sine = |k: usize, _| {
        let turn = (k % period) as f64 / period as f64;
        (60.0 * (turn * std::f64::consts::TAU).sin()).round() as i8
    };
    let mut fresh = 0;
    for _ in 0..4 * count {
        *ms += 1000;
        let carries = loop_run(h.s.acq, &mut model_of(&setup, sine), &setup, *ms);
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

/// Both tones stand in the held trace: 5 steps of the average (1/8 each) bring the tone of `BEFORE`
/// up to where that of `NOW`, which ran before, has come down to.
fn hold_both(h: &mut Harness, ms: &mut u32, what: &str) {
    spectra(h, ms, BEFORE, 5);
    for period in [BEFORE, NOW] {
        let (_, level) = over_the_rest(h, period, &[BEFORE, NOW]);
        assert!(level > DB20, "{what}: the hold of 1 / {period} {level}");
    }
}

/// Average and Max hold start afresh with a change of zoom: the next spectrum draws only the signal
/// of now, in the column of its frequency. A held trace kept over the change would show lines at
/// frequencies that are not in the signal.
#[test]
fn average_and_max_hold_start_afresh_with_a_change_of_zoom() {
    for mode in ["AVERage", "MAXHold"] {
        let mut h = Harness::boot(crate::test_drive::drive());
        assert_eq!(h.line(":FFT:DISP ON;:FFT:DISP?"), "ON\n");
        h.line(&format!(":FFT:MODE {mode}"));
        h.passes(300);
        let mut ms = 10_000;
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

/// Average and Max hold start afresh with a change of what the spectrum of the source depends on
/// and go on over any other. A line held over the change would read another frequency (sample
/// rate) or level (range) than the signal had.
#[test]
fn average_and_max_hold_start_afresh_with_another_signal() {
    let changes = [
        ("CH1", ":HORizontal:SCALe 200us", true),
        ("CH1", ":CH1:SCALe 5", true),
        ("CH1", ":CH1:COUPling AC", true),
        ("CH1", ":CH1:BANDwidth ON", true),
        ("CH1", ":ACQuire:LPASs 2", true),
        ("CH1", ":CH2:SCALe 5;:CH2:COUPling AC;:CH2:BANDwidth ON", false),
        ("CH1", ":CH1:OFFSet 1", false),
        ("CH1", ":HORizontal:OFFSet 1", false),
        ("CH1", ":TRIGger:SINGle:EDGe FALL", false),
        ("BOTH", ":CH2:SCALe 5", true),
    ];
    let mut wrong = Vec::new();
    for mode in ["AVERage", "MAXHold"] {
        for (source, change, afresh) in changes {
            let what = format!("{mode} of {source}, {change}");
            let mut h = Harness::boot(crate::test_drive::drive());
            h.line(":HORizontal:SCALe 20us;:CH1:SCALe 1;:CH2:SCALe 1");
            h.line(&format!(":FFT:DISP ON;:FFT:SOURce {source};:FFT:MODE {mode}"));
            h.passes(300);
            let mut ms = 10_000;
            // with CH1+CH2 every other spectrum is of CH1
            let both = source == "BOTH";
            let one = if both { 2 } else { 1 };
            spectra(&mut h, &mut ms, NOW, one);
            if both {
                spectra(&mut h, &mut ms, BEFORE, 5);
            }
            hold_both(&mut h, &mut ms, &what);
            let setup = |h: &Harness| h.s.acq.app.acq_setup().expect("the running setup");
            let before = setup(&h);
            h.line(change);
            h.passes(300);
            assert_ne!(setup(&h), before, "{what}: no change");
            spectra(&mut h, &mut ms, NOW, one);
            let (_, level) = over_the_rest(&h, NOW, &[NOW]);
            if (level > DB20) != afresh {
                wrong.push(format!("{what}: the tone of now over the rest {level}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The FFT view over a held 8K record, then RUN: the running view takes a longer record at the same
/// sample rate, and Average and Max hold start afresh. A line of the short record is wider: held
/// over the change it would stand beside every later line. STOP and RUN at one length keep the
/// hold.
#[test]
fn average_and_max_hold_start_afresh_with_another_record_length() {
    use scope_core::acq::Depth;
    for mode in ["MAXHold", "AVERage"] {
        let mut h = held_then_fft(LENGTH_8K, false);
        h.line(&format!(":FFT:MODE {mode}"));
        let mut ms = 10_000;
        spectra(&mut h, &mut ms, BEFORE, 1);
        let of = |h: &Harness| {
            let setup = h.s.acq.app.acq_setup().expect("the setup");
            (setup.depth, setup.acq().derive().rate_index)
        };
        let (held, rate) = of(&h);
        assert_eq!(held, Depth::K8, "{mode}: the held record");
        assert!(h.line("KEY RUNSTOP").starts_with("KEY RUNSTOP"));
        h.passes(300);
        assert_eq!(of(&h), (Depth::S16K, rate), "{mode}: a longer record at the same rate");
        spectra(&mut h, &mut ms, NOW, 1);
        let (_, level) = over_the_rest(&h, NOW, &[NOW]);
        assert!(level > DB20, "{mode}: the tone of now over the rest {level}");
        for _ in ["STOP", "RUN"] {
            assert!(h.line("KEY RUNSTOP").starts_with("KEY RUNSTOP"));
            h.passes(300);
        }
        assert_eq!(of(&h), (Depth::S16K, rate), "{mode}: the same length");
        hold_both(&mut h, &mut ms, mode);
    }
}

/// What the user reads of the strongest line: its source, and its frequency in Hz on the axis of
/// the label and from `:FFT:PEAK?`.
fn read_line(h: &mut Harness) -> (scope_core::fft::Source, [f64; 2]) {
    let (acq, cursors) = (&*h.s.acq, &h.s.ui.cursors);
    let live = acq.app.acq_setup().expect("the running setup");
    let (of, fft) = crate::pass::screen::fft_shown(acq, &live, cursors);
    let (view, trace) = (fft.cfg.expect("a view"), &acq.take_run.fft_traces()[0]);
    let top = (0..COLUMNS).max_by_key(|&c| trace.code(c)).expect("a column");
    let rate = of.acq().derive().rate_milli_sps();
    let axis = scope_core::fft::columns(&view).centre_milli_hz(top, rate) as f64 / 1000.0;
    let peaks = h.line(":FFT:PEAK?");
    let peak = peaks.split(',').next().and_then(|f| f.trim().parse().ok());
    (view.source, [axis, peak.unwrap_or_else(|| panic!("PEAK? {peaks:?}"))])
}

/// A changed zoom, rate or source leaves the old spectrum on the screen until a take of the new one
/// comes, without a trigger for ever: the axis and the peaks are read with the view and the rate of
/// the spectrum that stands there, else the user reads a frequency that is not in the signal.
#[test]
fn a_spectrum_is_read_with_its_own_view_until_the_next_one_is_drawn() {
    use scope_core::fft::Source;
    let changes = [":FFT:ZOOM 5", ":HORizontal:SCALe 200us", ":FFT:SOURce CH2"];
    for change in changes {
        let mut h = Harness::boot(crate::test_drive::drive());
        h.line(":FFT:DISP ON;:FFT:SOURce CH1");
        h.line(":HORizontal:SCALe 20us");
        h.passes(300);
        let mut ms = 10_000;
        let tone_hz = |h: &Harness| {
            let setup = h.s.acq.app.acq_setup().expect("the running setup");
            setup.acq().derive().rate_milli_sps() as f64 / 1000.0 / NOW as f64
        };
        let check = |h: &mut Harness, source: Source, hz: f64, when: &str| {
            let (of, read) = read_line(h);
            assert_eq!(of, source, "{change}, {when}");
            for f in read {
                assert!((f / hz - 1.0).abs() < 0.03, "{change}, {when}: {read:?}, the tone {hz}");
            }
        };
        spectra(&mut h, &mut ms, NOW, 1);
        let before = tone_hz(&h);
        check(&mut h, Source::Ch1, before, "before");
        h.line(change);
        check(&mut h, Source::Ch1, before, "no take yet");
        spectra(&mut h, &mut ms, NOW, 1);
        let source = if change.contains("SOUR") { Source::Ch2 } else { Source::Ch1 };
        let after = tone_hz(&h);
        assert_eq!(change.contains("SCAL"), after != before, "{change}: the rate");
        check(&mut h, source, after, "a new spectrum");
    }
}
