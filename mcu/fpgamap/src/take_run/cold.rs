//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use scope_core::channel::ChannelId;

impl TakeRunner<'_> {
    /// The place of the trace in the picture of `setup` of the held record `rec`, for a read-out
    /// that gives the points of that picture; None in a window that is not interpolated. Its
    /// crossing is None until the first aligned picture of the record is drawn.
    #[inline(never)]
    pub fn held_trace(
        &self,
        setup: &Setup,
        rec: &RecordView,
    ) -> Option<scope_core::trig_align::HeldTrace> {
        scope_core::setup::display_window(setup, rec).interp_source()?;
        let record = self.res.held_record.filter(|h| h.gen == rec.record_gen());
        let crossing = record.and_then(|h| h.crossing);
        let acq = setup.record_acq(rec.split);
        Some(steps::trace_at(crossing, &acq, setup.h_pos_ps, rec))
    }

    /// `FrameUpload::shown_trace` of the lane of `ch`.
    pub fn shown_trace(&self, ch: ChannelId) -> [&[Span]; 2] {
        self.bufs.frame.shown_trace(ch)
    }
}
