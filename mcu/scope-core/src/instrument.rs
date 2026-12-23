//! Instrument-level state types shared by the key path, the SCPI tree and the screens (R2 defined outside
//! app::scpi_tree and ui).

/// Instrument mode (stock `:MODe` OSC | DMM | AG).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Osc,
    Dmm,
    Gen,
}

/// Acquisition state as the status bar shows it (the stock SCPI reference: AUTO / READY / TRIG / SCAN / STOP).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Auto,
    Ready,
    Trig,
    Scan,
    Stop,
}

impl Status {
    /// The top-bar state (main_screen): stopped -> Stop; Single armed or Normal untriggered -> Ready;
    /// triggered -> Trig; else Auto. `roll` (fpgamap Acq::roll: AUTO roll timebase) running -> Scan, stopped -> Stop.
    pub fn of(stopped: bool, single: bool, auto_sweep: bool, triggered: bool, roll: bool) -> Status {
        if stopped {
            Status::Stop
        } else if roll {
            Status::Scan
        } else if single || !(auto_sweep || triggered) {
            Status::Ready
        } else if triggered {
            Status::Trig
        } else {
            Status::Auto
        }
    }
}
