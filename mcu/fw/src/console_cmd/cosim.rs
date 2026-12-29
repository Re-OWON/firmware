//! The harness on the real FPGA design (feature `cosim`): the co-simulation model of the crate
//! fpga-cosim answers the bus and holds the only clock. A read of the cycle counter lets 1 us pass
//! in the model, so a firmware wait is simulated time. A process holds one model: each test here
//! is `#[ignore]`d and runs alone, by its exact name.
use super::capture_list::{SIGNAL_HZ, SIGNAL_LINE, STEPS_MS, TIME_BASE_LINE};
use super::host_harness::{Harness, drive_with};
use crate::clock;
use fpga_cosim::{AdcSource, InputBoard, InputNoise, InputRange, Model, Shape, Signal};
use fpgamap::{Bus, regs};
use scope_core::channel::ChannelId;
use scope_core::fe;
use scope_core::spans::{SPAN_COLS, Span};
use scope_core::timebase::Tb;
use std::vec::Vec;

impl Harness {
    /// The fw booted on `model` with an empty drive, and the PC attached.
    fn boot_simulated(model: Model) -> Harness {
        clock::host::follow(clock::host::Source {
            now_ns: fpga_cosim::now_ns,
            advance_ns: fpga_cosim::advance_ns,
        });
        let map_rev = fpgamap::regs::MAP_REV_V3;
        let mut h = Harness::boot_changed(drive_with(&[]), None, map_rev, |hw| {
            hw.fpga.ungated().3 = Some(model);
        });
        h.next_ms(0);
        h.attach();
        h
    }

    /// One main pass, padded to the pass time of the scope: `STEPS_MS` in turn (a multiple of ms,
    /// the mean of three passes is the measured one).
    pub(crate) fn simulated_pass(&mut self) {
        self.main_pass();
        let turn = self.simulated_passes % STEPS_MS.len();
        self.simulated_passes += 1;
        self.next_ms(STEPS_MS[turn]);
    }
}

/// Prints the simulated time at the end of a test, a failed one too: the script that runs
/// the tests reads the line.
struct TimeReport;

impl Drop for TimeReport {
    fn drop(&mut self) {
        std::println!("simulated {:.3} s", fpga_cosim::now_ns() as f64 / 1e9);
    }
}

/// Noise of the inputs, in ADC codes: an input at GND must flip between the codes -1 and 0, or the
/// capture phase scan of the start waits for that for 9.4 s and gives up.
const INPUT_NOISE_CODES: f64 = 1.0;
/// Core clocks a noise value stays (0.5 us): the model runs fast only while its inputs stand still.
const INPUT_NOISE_HOLD: u16 = 64;

/// Start of the message of the assertion a scenario is there for: with its fix taken out it has to
/// fail with this one, not with a missing record or frame.
const FAULT_SHOWN: &str = "FAULT SHOWN:";

/// Runs `test` on the fw booted on the design, the generator on both inputs.
fn simulated(test: impl FnOnce(&mut Harness)) {
    let mut model = Model::open(AdcSource::GeneratorLoop).unwrap_or_else(|e| panic!("{e}"));
    model.adc_noise(INPUT_NOISE_CODES, INPUT_NOISE_HOLD).unwrap_or_else(|e| panic!("{e}"));
    let _report = TimeReport;
    let mut h = Harness::boot_simulated(model);
    std::println!("booted at {} ms", h.ms);
    test(&mut h);
}

/// The harness time and the time of the design stay together: a firmware timeout that ran on a
/// clock of its own would show as a record that ends too early or never.
#[test]
#[ignore = "needs the co-simulation library (S7TOP_LIB), one test per process"]
fn cosim_clock_is_the_time_of_the_design() {
    simulated(|h| {
        let start_ms = h.ms;
        h.passes(100);
        let design_ms = fpga_cosim::now_ns() as f64 / 1e6;
        std::println!("harness {} ms, design {design_ms:.3} ms", h.ms);
        assert!(h.ms > start_ms, "the passes take time");
        assert!((f64::from(h.ms) - design_ms).abs() <= 1.0, "{} ms, {design_ms} ms", h.ms);
    });
}

/// Main passes in which the first measured record of a new setting has to come, 1.4 s: above the
/// auto timeout of 0.54 s, so a missing trigger shows as untriggered records, not as none.
const MEASURED_PASSES_MAX: u32 = 600;

/// A firmware that sets up the design wrongly, or takes its records wrongly, shows the user no
/// trigger, a cut trace or a wrong frequency here, while every test on the stand-in passes.
#[test]
#[ignore = "needs the co-simulation library (S7TOP_LIB), one test per process"]
fn cosim_sine_of_the_generator_is_triggered_and_measured() {
    simulated(|h| {
        let phase = h.s.acq.acquire.engine.phase();
        std::println!("capture phase {:?}, {:?}", phase.state(), phase.trace());
        let replies = [SIGNAL_LINE, TIME_BASE_LINE, "SCPI :HORizontal:SCALe?"].map(|l| h.line(l));
        std::println!("{replies:?}");
        let mut left = MEASURED_PASSES_MAX;
        let (setup, runs) = loop {
            let acq = &h.s.acq;
            let triggered = acq.acquire.engine.triggered();
            let latest =
                acq.take_run.latest_meas(acq.app.acq_setup().as_ref(), acq.acquire.engine.record());
            if let Some(l) = latest.filter(|l| triggered && l.ch.iter().all(|m| m.timing.is_some()))
            {
                break (l.setup, l.ch);
            }
            if left == 0 {
                let (seen, means) =
                    (latest.map(|l| (l.seq, l.ch)), acq.acquire.engine.trig_means());
                let fpga = h.s.hw.fpga.ungated();
                let rows = [regs::STATUS, regs::TAKE_LEN, regs::TAKE_REF].map(|r| fpga.read_row(r));
                panic!(
                    "triggered {triggered}, means {means:?}, STATUS TAKE_LEN TAKE_REF {rows:04x?}, \
                     last measured {seen:?}"
                );
            }
            left -= 1;
            h.passes(1);
        };
        std::println!("measured {} passes after the lines", MEASURED_PASSES_MAX - left);
        let derived = setup.acq().derive();
        let fpga = h.s.hw.fpga.ungated();
        let (elements, reference) = (fpga.read_row(regs::TAKE_LEN), fpga.read_row(regs::TAKE_REF));
        let (pre, post) = (u32::from(derived.regs.pre), u32::from(derived.regs.post));
        let record = scope_core::window::TakenRecord {
            len: elements,
            start: fpga.read_row(regs::TAKE_START),
            reference: reference & !regs::take_ref::TAKE_TRIGGERED,
            triggered: reference & regs::take_ref::TAKE_TRIGGERED != 0,
        };
        let (lo, hi) = record.samples(&setup.acq());
        std::println!("record {elements} elements, samples {lo}..{hi}; setup {pre} + 1 + {post}");
        assert!(record.triggered, "the record has a trigger");
        // `docs/developer/47-record-contract.md`: the last element is the trigger + POST, the first
        // one is at least PRE before it
        assert_eq!(hi, (pre + 1 + post) as i32, "the end of the record");
        assert!(lo <= 0, "{} elements are missing before the trigger", lo);
        for ch in ChannelId::BOTH {
            let m = &runs[ch.index()];
            let (span, periods) = m.timing.and_then(|t| t.periods()).expect("two rising edges");
            let hz = derived.rate_milli_sps() as f64 / 1000.0
                * scope_core::meas_stream::SUB as f64
                * periods as f64
                / span as f64;
            std::println!("{ch:?} {hz:.3} Hz over {periods} periods, {:?}", m.levels);
            assert!((hz / SIGNAL_HZ - 1.0).abs() < 0.01, "{ch:?} {hz} Hz");
        }
    });
}

/// Writes the picture on the display of `h` as raw pins (`Model::lcd_pins`, little endian) for the
/// script that runs the tests, which makes a PNG of it; nothing without `COSIM_LCD`, its path.
fn save_picture(h: &mut Harness) {
    let Ok(path) = std::env::var("COSIM_LCD") else { return };
    let model = h.s.hw.fpga.ungated().3.as_mut().expect("the harness runs on the model");
    let bytes: Vec<u8> = model.lcd_pins().iter().flat_map(|pins| pins.to_le_bytes()).collect();
    std::fs::write(&path, bytes).unwrap_or_else(|e| panic!("{path}: {e}"));
}

const PULSE_LINE: &str = "GEN PULS 100000 2000 0 DUTY=500 RISE=20";
const EDGE_TIME_BASE_LINE: &str = "SCPI :HORizontal:SCALe 5e-9";
/// The plot column of the trigger point at horizontal position 0.
const TRIGGER_COLUMN: f64 = (SPAN_COLS / 2) as f64;
/// Row of the trigger level 0 V at channel position 0.
const TRIGGER_ROW: f64 = 0.0;
/// Main passes from the last setting to the first judged frame, 1 s: the frames right after the
/// change of the time base show no edge yet.
const SETTLE_PASSES: u32 = 430;
/// Different frames that are judged: the noise of the inputs moves the edge in each.
const EDGE_FRAMES: usize = 12;
/// Main passes in which they have to come, 4.7 s.
const EDGE_PASSES_MAX: u32 = 2000;

/// The column in which the drawn edge crosses `TRIGGER_ROW`: a line through the middle of each
/// column within a quarter of the height of the trace around that row. None = no edge.
fn drawn_crossing(trace: &[Span; SPAN_COLS]) -> Option<f64> {
    let drawn = || trace.iter().enumerate().filter(|(_, s)| !s.is_empty());
    let top = drawn().map(|(_, s)| f64::from(s.top)).reduce(f64::max)?;
    let bottom = drawn().map(|(_, s)| f64::from(s.bottom)).reduce(f64::min)?;
    let points: Vec<(f64, f64)> = drawn()
        .map(|(column, s)| (column as f64, (f64::from(s.top) + f64::from(s.bottom)) / 2.0))
        .filter(|(_, row)| (row - TRIGGER_ROW).abs() <= (top - bottom) / 4.0)
        .collect();
    if top - bottom < 20.0 || points.len() < 6 {
        return None;
    }
    let n = points.len() as f64;
    let mean_column = points.iter().map(|p| p.0).sum::<f64>() / n;
    let mean_row = points.iter().map(|p| p.1).sum::<f64>() / n;
    let square = points.iter().map(|p| (p.0 - mean_column).powi(2)).sum::<f64>();
    let product = points.iter().map(|p| (p.0 - mean_column) * (p.1 - mean_row)).sum::<f64>();
    let slope = product / square;
    (slope.abs() >= 1e-3).then(|| mean_column + (TRIGGER_ROW - mean_row) / slope)
}

/// An alignment that computes with other columns than the drawn ones shows every fast edge beside
/// the trigger mark: the user reads a wrong delay from the trigger, at 5 ns/div 0.2 ns a column.
#[test]
#[ignore = "needs the co-simulation library (S7TOP_LIB), one test per process"]
fn cosim_a_fast_edge_is_drawn_at_the_trigger_mark() {
    simulated(|h| {
        let replies = [
            PULSE_LINE,
            EDGE_TIME_BASE_LINE,
            "SCPI :HORizontal:SCALe?",
            "SCPI :TRIGger:EDGe:LEVel?",
            "SCPI :CH1:OFFSet?",
        ]
        .map(|l| h.line(l));
        std::println!("{replies:?}");
        h.passes(SETTLE_PASSES);
        let mut frames = std::vec![h.s.acq.take_run.shown_spans()[0]];
        let mut left = EDGE_PASSES_MAX;
        while frames.len() < EDGE_FRAMES && left > 0 {
            left -= 1;
            h.passes(1);
            let trace = h.s.acq.take_run.shown_spans()[0];
            if !frames.contains(&trace) {
                frames.push(trace);
            }
        }
        save_picture(h);
        let found: Vec<f64> = frames.iter().filter_map(drawn_crossing).collect();
        std::println!("{} frames, {} passes left, crossings {found:.2?}", frames.len(), left);
        assert_eq!(frames.len(), EDGE_FRAMES, "different frames");
        assert_eq!(found.len(), EDGE_FRAMES, "frames with an edge");
        let mean = found.iter().sum::<f64>() / found.len() as f64;
        let (low, high) =
            found.iter().fold((f64::MAX, f64::MIN), |(lo, hi), &x| (lo.min(x), hi.max(x)));
        let off = mean - TRIGGER_COLUMN;
        std::println!("mean crossing {mean:.2}, spread {:.2} columns", high - low);
        assert!(
            high - low <= 1.25 && off.abs() <= 0.5,
            "{FAULT_SHOWN} the edge is {off:.2} columns from the trigger mark, spread {:.2}",
            high - low
        );
    });
}

/// Noise of an open input at 125 MSa/s in screen codes, as (sigma of the samples, sigma of the
/// means of 16 samples) of CH1 and CH2.
type NoiseRow = [(f64, f64); 2];
/// Per range from 10 mV/div on, with the bandwidth limit off, on. 200 mV/div is not measured and
/// has the noise of 100 mV/div, the ranges above 500 mV/div have that of 500 mV/div.
const NOISE: [[NoiseRow; 2]; 6] = [
    [[(2.54, 0.65), (1.70, 0.58)], [(0.91, 0.51), (0.60, 0.28)]],
    [[(1.41, 0.31), (1.04, 0.30)], [(0.55, 0.28), (0.70, 0.38)]],
    [[(0.68, 0.25), (0.68, 0.24)], [(0.08, 0.02), (0.50, 0.21)]],
    [[(0.80, 0.38), (0.58, 0.23)], [(0.41, 0.17), (0.47, 0.15)]],
    [[(0.80, 0.38), (0.58, 0.23)], [(0.41, 0.17), (0.47, 0.15)]],
    [[(0.62, 0.12), (0.59, 0.14)], [(0.56, 0.10), (0.79, 0.16)]],
];

/// The board whose calibration record is `cal`: a signal of one division is `PX_PER_DIV` codes tall
/// after the gain word of the record, and the offset DAC moves 0 V over the position range.
fn board(cal: &fe::Cal) -> InputBoard {
    let mut board = InputBoard::default();
    for ch in ChannelId::BOTH {
        let c = ch.index();
        for range in fe::RANGE_MIN..=fe::RANGE_MAX {
            let r = usize::from(range);
            // ADC codes per screen code: the FPGA multiplies by the gain word / 1024
            let adc = 1024.0 / f64::from(cal.gain[c][r]);
            let per_step = adc * f64::from(2 * fe::POS_SPAN) / f64::from(cal.dac_span(ch, r));
            let noise = NOISE[fe::range_slot(r).min(NOISE.len() - 1)].map(|row| {
                let (sample, mean) = row[c];
                // sample^2 = white^2 + slow^2, mean^2 = white^2 / 16 + slow^2
                let white = (sample * sample - mean * mean) * 16.0 / 15.0;
                let slow = (mean * mean - white / 16.0).max(0.0);
                InputNoise { white: adc * white.sqrt(), slow: adc * slow.sqrt() }
            });
            let bits = fe::RANGE_BITS[r];
            board.set(
                c,
                bits.atten,
                bits.gain_code,
                InputRange {
                    codes_per_volt: adc * f64::from(fe::PX_PER_DIV) * 1e6
                        / f64::from(fe::vdiv_uv(range)),
                    dac_zero_code: -adc * f64::from(fe::POS_SPAN)
                        - per_step * f64::from(cal.dac_lo[c][r]),
                    codes_per_dac_step: per_step,
                    noise,
                },
            );
        }
    }
    board
}

/// 20 mVpp, the smallest signal AUTO has to find. Its period is no whole number of core clocks.
const SMALL_SINE: Signal = Signal { shape: Shape::Sine, volts: 0.020, hz: 1000.37 };
/// Time (ms) in which AUTO has to end: its own limit and the pass that sees it reached.
const AUTO_MS_MAX: u32 = scope_core::autoset::DEADLINE_MS + 10;
const TRIGGER_POLLS: usize = 20;
/// Main passes between two polls, 47 ms: above the length of a record at 1 ms/div.
const POLL_PASSES: u32 = 20;

/// AUTO that judges a look before the change of the range is through, or sets a trigger level the
/// signal does not reach, leaves the user with a flat or a running trace after the key.
#[test]
#[ignore = "needs the co-simulation library (S7TOP_LIB), one test per process"]
fn cosim_auto_fits_a_sine_of_20_mvpp() {
    simulated(|h| {
        let replies = [
            "SCPI :CH1:PROBe 1X",
            "SCPI :CH2:PROBe 1X",
            "SCPI :CH1:DISPlay ON",
            "SCPI :CH2:DISPlay ON",
            "SCPI :CH1:BANDwidth OFF",
            "SCPI :CH2:BANDwidth OFF",
            "SCPI :CH1:SCALe 1",
            "SCPI :CH2:SCALe 1",
            "SCPI :HORizontal:SCALe 1e-3",
            "SCPI :CH1:SCALe?",
            "SCPI :CH2:SCALe?",
        ]
        .map(|l| h.line(l));
        std::println!("{replies:?}");
        let cal = h.s.acq.acquire.master().expect("a calibration record");
        let model = h.s.hw.fpga.ungated().3.as_mut().expect("the harness runs on the model");
        model.connect(board(&cal), [SMALL_SINE; 2]).unwrap_or_else(|e| panic!("{e}"));
        h.line("SCPI :AUToseton");
        assert!(h.s.acq.app.autoset().is_some(), "AUTO runs");
        let (start_ms, mut shown) = (h.ms, None);
        while h.s.acq.app.autoset().is_some() {
            assert!(h.ms - start_ms <= AUTO_MS_MAX, "AUTO ends");
            let now = h.s.acq.app.acq_setup().map(|s| (s.ch.map(|c| (c.range, c.pos)), s.tb));
            if now != shown {
                shown = now;
                std::println!("AUTO {} ms: {now:?}", h.ms - start_ms);
            }
            h.passes(1);
        }
        let mut triggered = 0;
        for _ in 0..TRIGGER_POLLS {
            h.passes(POLL_PASSES);
            triggered += usize::from(h.s.acq.acquire.engine.triggered());
        }
        save_picture(h);
        let user = h.s.acq.app.user();
        let ranges = user.ch.map(|c| c.range);
        std::println!(
            "AUTO took {} ms: ranges {ranges:?}, {:?}, triggered {triggered} of {TRIGGER_POLLS}",
            h.ms - start_ms,
            user.tb
        );
        assert!(
            ranges == [fe::RANGE_MIN; 2] && user.tb == Tb::Us200 && triggered >= 18,
            "{FAULT_SHOWN} ranges {ranges:?}, {:?}, triggered {triggered} of {TRIGGER_POLLS}",
            user.tb
        );
    });
}
