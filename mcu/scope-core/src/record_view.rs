//! The state of the acquisition engine (fpgamap::acquire) that the pure readers of a record need.

use crate::meas_stream::Rail;
use crate::timebase::Tb;

/// The record generation and RUN/STOP state as the readers of the record need them (take loop, CSV
/// save, screen read-back, SCPI, the `setup::*` window functions; `Acquire::record`). A copy, so a
/// reader holds no borrow of the owner.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RecordView {
    /// RUN/STOP stopped the started acquisition (`Acquire::is_stopped`: `RunState::Stopped`)
    pub stopped: bool,
    /// A screenshot holds the recorder (`RunState::ShotHold`): for the user the scope runs, but
    /// every take answers the record that was finished last. The statistics, the Trend and the
    /// counts of Hold = Mask take none of them.
    pub shot_hold: bool,
    /// record generation (`Acquire::record`)
    pub gen: u32,
    /// The gain row (signed 12 bit, 1024 = identity) of each ADC group in force for this record
    /// (`Acquire::ets_gain`: the last start's `Fe::gain`; a later setting changes it only by a new
    /// start): the ETS bins' `trig_align::code64`.
    pub gain: [i16; 2],
    /// Where an overdriven channel of this record ends (of the same `Fe`).
    pub rail: Rail,
    /// The pre/post split (`Acq::split`) the record was written with: that of h_pos at the last
    /// start or resume. A held record keeps it while h_pos pans (`Setup::record_acq`).
    pub split: i16,
    /// The time base a held record is looked at with (`Window::view_fits`), None = its own. It
    /// places the display window (`setup::display_window`) and the scale of the picture, nothing
    /// else: rate, depth and trigger sample stay those of the record (`Setup::record_acq`).
    pub view: Option<Tb>,
    /// Generations that `gen` counted for another picture of one held record (`Acquire::view`).
    pub view_steps: u32,
}

impl RecordView {
    /// The generation at which the record itself was new: a look at it with another time base
    /// leaves it as it is.
    pub fn record_gen(&self) -> u32 {
        self.gen.wrapping_sub(self.view_steps)
    }

    /// A running acquisition of a centred record (split 0), generation 0: for the `setup::*`
    /// functions that read only the RUN/STOP state and the split.
    pub const RUNNING: RecordView = RecordView {
        stopped: false,
        shot_hold: false,
        gen: 0,
        gain: [1024; 2],
        rail: Rail::HIGHEST,
        split: 0,
        view: None,
        view_steps: 0,
    };
    /// A RUN/STOP-stopped acquisition, generation 0 (as `RUNNING`).
    pub const STOPPED: RecordView = RecordView { stopped: true, ..RecordView::RUNNING };

    /// The time base of the picture of a record taken at `own`.
    pub fn picture_tb(&self, own: Tb) -> Tb {
        self.view.unwrap_or(own)
    }
}
