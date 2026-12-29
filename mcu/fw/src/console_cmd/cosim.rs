//! The harness on the real FPGA design (feature `cosim`): the co-simulation model of the crate
//! fpga-cosim answers the bus and holds the only clock. A read of the cycle counter lets 1 us pass
//! in the model, so a firmware wait is simulated time. A process holds one model: each test here
//! is `#[ignore]`d and runs alone, by its exact name.
use super::capture_list::STEPS_MS;
use super::host_harness::{Harness, drive_with};
use crate::clock;
use fpga_cosim::{AdcSource, Model};

impl Harness {
    /// The fw booted on the design with an empty drive, its generator on both inputs, and the PC
    /// attached.
    pub(crate) fn boot_simulated() -> Harness {
        let model = Model::open(AdcSource::GeneratorLoop).unwrap_or_else(|e| panic!("{e}"));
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

/// The harness time and the time of the design stay together: a firmware timeout that ran on a
/// clock of its own would show as a record that ends too early or never.
#[test]
#[ignore = "needs the co-simulation library (S7TOP_LIB), one test per process"]
fn cosim_clock_is_the_time_of_the_design() {
    let mut h = Harness::boot_simulated();
    let start_ms = h.ms;
    h.passes(100);
    let design_ms = fpga_cosim::now_ns() as f64 / 1e6;
    std::println!("boot {start_ms} ms, harness {} ms, design {design_ms:.3} ms", h.ms);
    assert!(h.ms > start_ms, "the passes take time");
    assert!((f64::from(h.ms) - design_ms).abs() <= 1.0, "{} ms, {design_ms} ms", h.ms);
}
