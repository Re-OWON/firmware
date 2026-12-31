//! The state of the acquisition engine (fpgamap::acquire) that the pure readers of a record need.

use crate::acq::{AcqMode, Depth, Hyst};
use crate::fe::Channel;
use crate::meas_stream::Rail;
use crate::setup::{SegLp, Setup};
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
    /// Hold modes take none of them.
    pub shot_hold: bool,
    /// record generation (`Acquire::record`)
    pub gen: u32,
    /// The gain row (signed 12 bit, 1024 = identity) of each ADC group in force for this record
    /// (`Acquire::ets_gain`: the last start's `Fe::gain`; a later setting changes it only by a new
    /// start): the ETS bins' `trig_align::code64`.
    pub gain: [i16; 2],
    /// Where an overdriven channel of this record ends (of the same `Fe`).
    pub rail: Rail,
    /// The hysteresis of the trigger source in force (`Acquire::follow_trig`): with `rail` it gives
    /// the thresholds that the record's trigger crossed (`trig_align::Edge::of`).
    pub hyst: Hyst,
    /// The pre/post split (`Acq::split`) the record was written with: that of h_pos at the last
    /// start or resume. A held record keeps it while h_pos pans (`Setup::record_acq`).
    pub split: i16,
    /// The time base a held record is looked at with (`Window::view_fits`), None = its own. It
    /// places the display window (`setup::display_window`) and the scale of the picture, nothing
    /// else: rate, depth and trigger sample stay those of the record (`Setup::record_acq`).
    pub view: Option<Tb>,
    /// Generations that `gen` counted for another picture of one held record (`Acquire::view`).
    pub view_steps: u32,
    /// The newest finished record in the FPGA, as far as the events were polled, is one of another
    /// `RecordSetup` than the acquisition started last: a stop before the first record of that one
    /// finds only this older record, which is no record of it (`fpgamap::window::no_record`).
    pub other_setup: bool,
}

/// The part of a setup that decides what the samples of its records mean: the front end, the time
/// base and the layout. The trigger and the place of the picture are not in it: a record made
/// before a change of only these stays right.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RecordSetup {
    ch: [Channel; 2],
    bw_limit: [bool; 2],
    tb: Tb,
    depth: Depth,
    mode: AcqMode,
    seg_lp: SegLp,
    roll: bool,
    /// `RecordView::split`
    pub split: i16,
}

impl RecordSetup {
    pub fn of(setup: &Setup, split: i16) -> Self {
        let &Setup { ch, bw_limit, tb, depth, mode, seg_lp, .. } = setup;
        RecordSetup { ch, bw_limit, tb, depth, mode, seg_lp, roll: setup.roll(), split }
    }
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
        hyst: Hyst::full(0, true),
        split: 0,
        view: None,
        view_steps: 0,
        other_setup: false,
    };
    /// A RUN/STOP-stopped acquisition, generation 0 (as `RUNNING`).
    pub const STOPPED: RecordView = RecordView { stopped: true, ..RecordView::RUNNING };

    /// The time base of the picture of a record taken at `own`.
    pub fn picture_tb(&self, own: Tb) -> Tb {
        self.view.unwrap_or(own)
    }
}
