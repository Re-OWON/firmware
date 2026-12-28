//! Instrument-level state types shared by the key path, the SCPI tree and the screens (defined
//! outside `app::scpi_tree` and `ui`).

/// Instrument mode (SCPI `:MODe` OSC | DMM | AG).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Osc,
    Dmm,
    Gen,
}

/// Acquisition state as the status bar shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Auto,
    Ready,
    Trig,
    Scan,
    Stop,
}

/// What the status bar state is derived from (`Status::of`).
#[derive(Clone, Copy, Debug, Default)]
pub struct StatusFacts {
    /// RUN/STOP holds the record.
    pub stopped: bool,
    /// Sweep = Single.
    pub single: bool,
    /// Sweep = Auto.
    pub auto_sweep: bool,
    /// The engine reports a trigger.
    pub triggered: bool,
    /// fpgamap Acq::roll: the AUTO roll timebase.
    pub roll: bool,
}

impl Status {
    /// The top-bar state (main_screen): stopped -> Stop; Single armed or Normal untriggered ->
    /// Ready; triggered -> Trig; else Auto. `roll` (fpgamap Acq::roll: AUTO roll timebase) running
    /// -> Scan, stopped -> Stop.
    pub fn of(facts: StatusFacts) -> Status {
        let StatusFacts { stopped, single, auto_sweep, triggered, roll } = facts;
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
