//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl<'r> ScreenWait<'r> {
    /// Ends the wait and releases a taken record (the message was dropped by a device clear, the
    /// deadline passed, the acquisition changed).
    pub fn abort<B: Bus>(&mut self, bus: &mut B) {
        let wait = core::mem::replace(&mut self.wait, Wait::Idle);
        if let (Wait::Ready { .. }, Some(mut claim)) = (wait, self.claim.take()) {
            crate::window::release(bus, &mut claim);
        }
    }

    /// The query of channel `ch` waits for the first picture of the held record, if the record is
    /// there and its picture is not (`trace` as `poll`). False = no such wait: the caller aborts
    /// the take run in flight and calls `start`.
    pub fn wait_for_picture<B: Bus>(
        &mut self,
        bus: &mut B,
        setup: Option<&Setup>,
        rec: RecordView,
        ms: u32,
        ch: ChannelId,
        trace: Option<HeldTrace>,
    ) -> bool {
        self.abort(bus);
        let Some(&setup) = setup else { return false };
        if !lacks_picture(&setup, &rec, trace) || crate::window::no_record(bus, setup.roll(), &rec)
        {
            return false;
        }
        self.wait = Wait::Picture(Query { setup, gen: rec.gen, since_ms: ms, ch });
        true
    }

    /// The wait for the picture is over: the picture is there or the READY deadline passed. The
    /// caller aborts the take run in flight and calls `start` for the returned channel, then
    /// `poll`s.
    pub fn take_due(
        &self,
        setup: Option<&Setup>,
        rec: RecordView,
        ms: u32,
        trace: Option<HeldTrace>,
    ) -> Option<ChannelId> {
        let Wait::Picture(query) = &self.wait else { return None };
        let late = ms.wrapping_sub(query.since_ms) >= query.setup.acq().ready_deadline_ms();
        (query.is_of(setup, &rec) && (late || !lacks_picture(&query.setup, &rec, trace)))
            .then_some(query.ch)
    }
}

/// A held record whose first picture will find the place of its trace (`spans::aligned_ratio`) and
/// is not drawn yet.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(super) fn lacks_picture(setup: &Setup, rec: &RecordView, trace: Option<HeldTrace>) -> bool {
    let win = scope_core::setup::display_window(setup, rec);
    trace.is_some_and(|trace| trace.crossing.is_none())
        && crate::spans::aligned_ratio(&win, scope_core::window::take_pops(&win)).is_some()
}
