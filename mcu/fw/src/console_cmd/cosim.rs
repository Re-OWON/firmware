//! The harness on the real FPGA design (feature `cosim`): the co-simulation model of the crate
//! fpga-cosim answers the bus and holds the only clock. A read of the cycle counter lets 1 us pass
//! in the model, so a firmware wait is simulated time. A process holds one model: each test here
//! is `#[ignore]`d and runs alone, by its exact name.
use super::capture_list::{SIGNAL_HZ, SIGNAL_LINE, STEPS_MS, TIME_BASE_LINE};
use super::host_harness::{Harness, drive_with};
use crate::clock;
use fpga_cosim::{AdcSource, Model};
use fpgamap::{Bus, regs};
use scope_core::channel::ChannelId;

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
        // `docs/47-record-contract.md`: the last element is the trigger + POST, the first one is at
        // least PRE before it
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
