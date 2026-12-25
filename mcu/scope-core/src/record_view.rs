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
    /// The pre/post split (`Acq::split`) the record was written with: that of h_pos at the last
    /// start or resume. A held record keeps it while h_pos pans (`Setup::record_acq`).
    pub split: i16,
}

impl RecordView {
    /// A running acquisition of a centred record (split 0), generation 0: for the `start::*`
    /// functions that read only the RUN/STOP state and the split.
    pub const RUNNING: RecordView =
        RecordView { stopped: false, gen: 0, gain: [1024; 2], split: 0 };
    /// A RUN/STOP-stopped acquisition, generation 0 (as `RUNNING`).
    pub const STOPPED: RecordView = RecordView { stopped: true, gen: 0, gain: [1024; 2], split: 0 };
}
