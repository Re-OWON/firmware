//! Acquisition owner of the interface v3 FPGA image, fw side: the engine is
//! `fpgamap::acquire::Acquire` (image gate, start sequence with the phase choice, RUN/STOP `RunState` with the screenshot
//! hold, record generation `RecordView`, trigger readings; host-tested there). This file adds its port
//! (`Fw`: the internal-flash calibration record with the GENZ trim and the self-cal correction, the stored phase of the
//! settings, the read-out arbiter static, the watchdog kick, the DWT scan time base) and the settings-typed phase key.
//! `Acquire.engine` is that engine (a public field; no `Deref`). Submodules: `scan_host.rs` (the scan's DWT time base + log ring), `generator.rs`
//! (calibration record, generator writes). One `Acquire` lives in `AcqState.acquire` (pass/state.rs); the application layer
//! (crate `app`, `App::apply`) reaches it through `AppPorts` (pass/state.rs: the `Ports` and `FftView` impls), console_gen calls the generator write directly (its reply needs the register values).
//! Gate (`fpgamap::image::Loaded::is_match`, BUNDLE): no settings write unless 0x49 = 1 (an image answers), 0xBE reads the interface v3
//! image ID and 0x04 its map revision, so the same app runs harmlessly on a foreign image (stock map, another map
//! revision) or a dead FPGA.
use fpgamap::acquire::StartPort;
use crate::clock::Clock;
use fpgamap::fe::Cal;
use fpgamap::phase::{self, ScanHost, Stored};
use fpgamap::selfcal::{self, Correction};
use fpgamap::start::Setup;
use fpgamap::gen;
use settings::{CapPhase, PhaseKey};

mod generator;
pub use generator::{gen_cal, master_settings_crc};
mod scan_host;

use scan_host::ClockScanHost;
#[cfg(feature = "debug-deep")]
pub use scan_host::PHASE_LOG_LEN; // PHASE LOG? pages (debug-deep)

pub use fpgamap::phase::{How, KeyUse};

/// The BUNDLE gate (`fpgamap::image::Loaded::is_match`); Err = the read image id.
fn scope_check(bus: &mut impl fpgamap::Bus) -> Result<(), u16> {
    let image = fpgamap::image::Loaded::read(bus);
    if image.is_match() { Ok(()) } else { Err(image.id) }
}

/// The loaded image is the one of this fw's register map (scope_check), for writes outside the acquisition.
#[inline(always)] // FS2-D1: tiny per-pass helper, kept inside its hot caller at opt-level z (hot_calls.py)
pub fn scope_image(fpga: &mut impl fpgamap::Bus) -> bool {
    scope_check(&mut *fpga).is_ok()
}

pub use fpgamap::acquire::Outcome;

/// The RUN/STOP state and record generation of the readers of the record (fpgamap::acquire).
pub use fpgamap::acquire::RecordView;

/// The fw side of the acquisition owner and the port of its starts (fpgamap::acquire::StartPort).
pub(crate) struct Fw {
    /// The clock: the phase scan's time base and its watchdog kick.
    clock: Clock,
    /// The phase scan's host (`ScanHost`): the clock time base and the log ring.
    host: ClockScanHost,
    /// Generator zero trim in band-ref counts, on the gen-off value and the gen-on offset line
    /// (console GENZ; stored in NSETUP.BIN, set at boot by `load_gen_trim` before the first gen write).
    pub(crate) gen_trim: i32,
    /// The running generator setting (None = off), so a trim change reaches the live output.
    pub(crate) gen_live: Option<gen::Gen>,
    /// The file slot a Gen write asked for and the load mirror (files::arb `Link`; the main-loop pass loads it).
    pub(crate) arb: files::arb::Link,
    /// The self-cal correction every start applies on top of the master (stored in the settings file; ZERO = none).
    correction: Correction,
    /// The phase stored for a configuration key (settings::PhaseKey: image id 0xBE + build 0x06 + caps 0x05),
    /// applied after a check instead of a scan (phase::Choice::establish). None = none (boot loads it).
    stored: Option<CapPhase>,
    /// The modulation run (sweep / AM / FM time origin, caps, armed / dirty / trigger-toggle bits; 8 B).
    pub(crate) modrun: gen::ModRun,
}

impl StartPort for Fw {
    fn cal(&self, bw_limit: [bool; 2]) -> Option<Cal> {
        self.master().map(|m| selfcal::corrected(&m, &self.correction, bw_limit))
    }
    fn stored(&self, key: PhaseKey) -> Stored {
        settings::stored_phase_for(self.stored, key)
    }
    fn readout(&self) -> &fpgamap::readout::ReadOut {
        crate::readout::get()
    }
    fn kick(&self) {
        self.clock.kick();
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
    pub fn new(clock: Clock) -> Self {
        Acquire { engine: fpgamap::acquire::Acquire::new(),
                  fw: Fw { clock, host: ClockScanHost(clock), gen_trim: 0, gen_live: None, arb: files::arb::Link::new(), correction: selfcal::ZERO, stored: None,
                            modrun: gen::ModRun::default() } }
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
