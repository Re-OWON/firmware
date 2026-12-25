//! The state of the acquisition engine (fpgamap::acquire) that the pure readers of a record need.

/// The record generation and RUN/STOP state as the readers of the record need them (shadow loop,
/// CSV save, screen read-back, SCPI, the `start::*` window functions; `Acquire::record`). A copy,
/// so a reader holds no borrow of the owner.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RecordView {
    /// RUN/STOP stopped the started acquisition (`Acquire::is_stopped`: `RunState::Stopped`)
    pub stopped: bool,
    /// record generation (`Acquire::record`)
    pub gen: u32,
    /// The gain row (signed 12 bit, 1024 = identity) of each ADC group in force for this record
    /// (`Acquire::ets_gain`: the last start's `Fe::gain`; a later setting changes it only by a new
    /// start): the ETS bins' `trig_align::code64`.
    pub gain: [i16; 2],
}

impl RecordView {
    /// A running acquisition, generation 0: for the `start::*` functions that read only the
    /// RUN/STOP state.
    pub const RUNNING: RecordView = RecordView { stopped: false, gen: 0, gain: [1024; 2] };
    /// A RUN/STOP-stopped acquisition, generation 0 (as `RUNNING`).
    pub const STOPPED: RecordView = RecordView { stopped: true, gen: 0, gain: [1024; 2] };
}
