//! Fw port of the acquisition engine `fpgamap::acquire::Acquire` (host-tested there), held in
//! `AcqState.acquire` (pass/state.rs) and reached by crate `app` through `AppPorts`.
//! `Fw` supplies the internal-flash calibration record (GENZ trim, self-cal correction), the stored
//! phase, the read-out arbiter, the watchdog kick and the DWT scan time base.
//! `Acquire.engine` is a public field (no `Deref`). Submodules: `scan_host.rs`, `generator.rs`.
//! Gate (`fpgamap::image::Loaded::is_match`): no settings write unless 0x49 = 1 (an image answers);
//! 0xBE reads the interface v3 image ID and 0x04 its map revision, so the same app runs harmlessly
//! on a foreign image or a dead FPGA.
use crate::clock::Clock;
use fpgamap::acquire::StartPort;
use fpgamap::fe::Cal;
use fpgamap::gen;
use fpgamap::phase::{self, ScanHost, Stored};
use fpgamap::readout::ReadOut;
use fpgamap::selfcal::{self, Correction};
use fpgamap::start::Setup;
use settings::{CapPhase, PhaseKey};

#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(dead_code, reason = "debug-cmds off: helpers only the dropped debug handlers call")
)]
mod generator;
pub use generator::{calibration, master_settings_crc};
#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(dead_code, reason = "debug-cmds off: helpers only the dropped debug handlers call")
)]
mod scan_host;

use scan_host::ClockScanHost;
pub use scan_host::PHASE_LOG_LEN; // PHASE LOG? pages

use app::command::GenError;
pub use fpgamap::phase::{How, KeyUse};

/// The BUNDLE gate (`fpgamap::image::Loaded::is_match`); Err = another image, with the id read.
fn scope_check(bus: &mut impl fpgamap::Bus) -> Result<(), GenError> {
    let image = fpgamap::image::Loaded::read(bus);
    if image.is_match() { Ok(()) } else { Err(GenError::OtherImage { id: image.id() }) }
}

pub use fpgamap::image::scope_image;

pub use fpgamap::acquire::Outcome;

/// The RUN/STOP state and record generation of the readers of the record (fpgamap::acquire).
pub use fpgamap::acquire::RecordView;

/// The fw side of the acquisition owner and the port of its starts (fpgamap::acquire::StartPort).
pub(crate) struct Fw {
    /// The phase scan's host (`ScanHost`): the clock time base and the log ring.
    host: ClockScanHost,
    /// The read-out arbiter (`Acquire::readout`).
    readout: &'static ReadOut,
    /// Generator zero trim in band-ref counts, on the gen-off value and the gen-on offset line
    /// (console GENZ; stored in NSETUP.BIN, set at boot by `load_gen_trim` before the first gen write).
    pub(crate) gen_trim: i32,
    /// The running generator setting (None = off), so a trim change reaches the live output.
    pub(crate) gen_live: Option<gen::Gen>,
    /// The file slot a Gen write asked for and the load mirror (files::arb `Link`; the main-loop pass loads it).
    pub(crate) arb: files::arb::Link,
    /// The self-cal correction every start applies on top of the master (stored in the settings file; ZERO = none).
    correction: Correction,
    /// The phase stored for a configuration key (settings::PhaseKey: image id 0xBE + build 0x06 + image kind 0x05),
    /// applied after a check instead of a scan (phase::Choice::establish). None = none (boot loads it).
    stored: Option<CapPhase>,
    /// The modulation run (sweep / AM / FM time origin, armed / dirty / trigger-toggle bits; 8 B).
    pub(crate) modrun: gen::ModRun,
}

impl StartPort for Fw {
    fn cal(&self, bw_limit: [bool; 2]) -> Option<Cal> {
        self.master().map(|m| selfcal::corrected(&m, &self.correction, bw_limit))
    }
    fn stored(&self, key: PhaseKey) -> Stored {
        settings::stored_phase_for(self.stored, key)
    }
    fn readout(&self) -> &ReadOut {
        self.readout
    }
    fn host(&self) -> &dyn ScanHost {
        &self.host
    }
}

/// Acquisition owner (field `acquire` of `AcqState`, main loop only): the engine (`fpgamap::acquire::Acquire`, reached
/// as the field `engine`: RUN/STOP, screenshot hold, trigger readings, phase choice) and its fw port.
pub struct Acquire {
    pub engine: fpgamap::acquire::Acquire,
    pub(crate) fw: Fw,
}

impl Acquire {
    pub fn new(clock: Clock, readout: &'static ReadOut) -> Self {
        Acquire {
            engine: fpgamap::acquire::Acquire::new(),
            fw: Fw {
                host: ClockScanHost(clock),
                readout,
                gen_trim: 0,
                gen_live: None,
                arb: files::arb::Link::new(),
                correction: selfcal::ZERO,
                stored: None,
                modrun: gen::ModRun::default(),
            },
        }
    }

    /// The one read-out arbiter: every reader of the record or the glass claims here. The reference
    /// outlives the borrow of `self`, because a CSV save, a screenshot, a screen wait and the
    /// shadow loop keep their claim over many passes.
    pub(crate) fn readout(&self) -> &'static ReadOut {
        self.fw.readout
    }

    /// Write `setup` and start the acquisition if the image of this fw's register map is loaded
    /// (fpgamap::acquire::Acquire::start with the fw port).
    pub(crate) fn start(&mut self, fpga: &mut impl fpgamap::Bus, setup: &Setup) -> Outcome {
        self.engine.start(fpga, &self.fw, setup)
    }

    /// The stored phase (settings) and the configuration key it was scanned on; None = none stored.
    pub fn set_stored_phase(&mut self, stored: Option<CapPhase>) {
        self.fw.stored = stored.map(|p| CapPhase { phase: p.phase % phase::PERIOD, ..p });
    }

    /// A clean scan's (key, phase) not yet stored; pass/acq.rs stores it in the settings (once: cleared here).
    pub fn take_scanned(&mut self) -> Option<CapPhase> {
        self.engine.take_scan().map(|(k, phase)| CapPhase { key: k, phase })
    }

    /// (loaded key, stored-phase use) of the last phase choice (console PHASE?); None before the first.
    pub fn phase_key(&self) -> Option<(PhaseKey, KeyUse)> {
        self.engine.loaded_key().map(|k| (k, self.engine.phase().key_use()))
    }
}
