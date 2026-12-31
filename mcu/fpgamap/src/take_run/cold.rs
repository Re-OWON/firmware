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

    /// `FrameUpload::tips`.
    pub fn shown_tips(&self) -> &[Span] {
        self.bufs.frame.tips()
    }
    /// `FrameUpload::shown_trace` of the lane of `ch`.
    pub fn shown_trace(&self, ch: ChannelId) -> &[Span] {
        self.bufs.frame.shown_trace(ch)
    }

    /// The time base of the picture of `shown_setup`'s frame.
    pub fn shown_tb(&self) -> Option<scope_core::timebase::Tb> {
        self.res.latest_meas.as_ref().map(|l| l.picture_tb)
    }

    /// The source and the view of the spectrum in the lane of `ch` of the shown trace; None = a
    /// time trace. One spectrum stands in the CH2 lane whatever its source is.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub fn shown_spectrum(
        &self,
        ch: ChannelId,
    ) -> Option<(fft::Source, scope_core::refwave::SpectrumView)> {
        // the view is off with the set one: at once, not with the next finished run
        let (view, setup) = self.drawn_view(self.shown_setup()?);
        let spectrum = view.on && (ch == ChannelId::Ch2 || view.source.is_both());
        (spectrum && self.has_spectrum()).then(|| {
            let of = scope_core::refwave::SpectrumView::of(&view, setup, self.res.math.probe);
            (view.source, of)
        })
    }
}
