//! The suspended screen read-out of an SCPI `CHn?` query: `ScreenWait` takes the shown record and
//! polls it once per main-loop pass; the codes land in the Screen claim's buffer.
use crate::Bus;
use crate::start::{screen_part, screen_readout, screen_take};
use scope_core::record_view::RecordView;
use scope_core::start::Partial;
use scope_core::start::{Setup, same_record};
use scope_core::window::{Fmt, Place};

/// The screen read-out of a suspended CHn? query, one step per main-loop pass (as csv's Wait). The
/// caller owns the
/// read-out arbiter (`start` claims its Screen buffer; fw: the static of readout.rs).
pub struct ScreenWait<'r> {
    /// The record of the query in flight.
    taken: Option<Taken>,
    /// Where the window of the take is placed (`take::placed_part`).
    at: Place,
    /// The Screen claim of the read-out arbiter (the window-code buffer), from the take to the
    /// abort or, after a Ready
    /// poll, to `reply_done` (the reply read its codes from the buffer).
    claim: Option<scope_core::readout::Claim<'r>>,
}

/// The record a CHn? query took.
struct Taken {
    /// The shown acquisition the record was taken from.
    setup: Setup,
    /// `RecordView::gen` of the record.
    gen: u32,
    /// CMD_TAKE written at this ms.
    since_ms: u32,
    /// The channel (0/1) the query asked for.
    ch: usize,
}

impl<'r> ScreenWait<'r> {
    pub const fn new() -> Self {
        ScreenWait { taken: None, at: Place { zero: 0, fmt: Fmt::Dual }, claim: None }
    }

    /// Takes the record of the shown acquisition through its display window's take window (unit
    /// INTERP =
    /// the PASS source the MCU interpolates; h-pos and roll as displayed) for the query of channel
    /// `ch`. None running, or
    /// a hold with no record (FPGA stopped and no DONE record): nothing taken (the display window
    /// back),
    /// the next `poll` ends with NoRecord at once, no READY deadline.
    pub fn start<B: Bus>(
        &mut self,
        bus: &mut B,
        setup: Option<&Setup>,
        rec: RecordView,
        ms: u32,
        ch: usize,
        readout: &'r scope_core::readout::ReadOut,
    ) {
        self.abort(bus);
        if let (Some(s), Some(mut claim)) =
            (setup, readout.claim(scope_core::readout::Holder::Screen))
        {
            if screen_take(bus, s, &rec, &mut claim) {
                self.at = s.place(&rec);
                self.taken = Some(Taken { setup: *s, gen: rec.gen, since_ms: ms, ch });
                self.claim = Some(claim);
            }
        }
    }

    /// One poll: Some(Some(codes)) once READY came (the record popped into the read-out window-code
    /// buffer as the screen points of its display window, released, the display window back; a
    /// running roll record gives its written points only); Some(None) = NoRecord: the deadline
    /// passed or the acquisition changed / restarted / stopped meanwhile (released, as in csv's
    /// Wait). None = still waiting.
    /// The codes borrow the Screen claim's buffer (`self.claim`) until the reply is written
    /// (`reply_done`).
    pub fn poll<B: Bus>(
        &mut self,
        bus: &mut B,
        setup: Option<&Setup>,
        rec: RecordView,
        ms: u32,
    ) -> Option<Option<&[i8]>> {
        let Some(Taken { setup: s, gen, since_ms: since, ch }) = self.taken else {
            return Some(None);
        };
        let same = same_record(&s, gen, setup, rec.gen);
        // a taken record comes with its claim (`start`)
        let ready = same && self.claim.as_ref().is_some_and(|c| crate::window::ready(bus, c));
        if !ready {
            if same && ms.wrapping_sub(since) < s.acq().ready_deadline_ms() {
                return None;
            }
            self.abort(bus);
            return Some(None);
        }
        let claim = self.claim.as_mut()?;
        let part = screen_part(bus, &s, &rec, &mut self.at, claim)?;
        self.taken = None;
        let count = pop_codes(bus, &s, &rec, part, ch, claim);
        Some(Some(claim.view(count)))
    }

    /// Releases a taken record (the message was dropped by a device clear, the deadline passed,
    /// the acquisition
    /// changed).
    pub fn abort<B: Bus>(&mut self, bus: &mut B) {
        if let (Some(_), Some(mut claim)) = (self.taken.take(), self.claim.take()) {
            crate::window::release(bus, &mut claim);
        }
    }

    /// The reply of a Ready poll is written (or dropped with its message): the Screen claim and
    /// its buffer are free.
    pub fn reply_done(&mut self) {
        self.claim = None;
    }
}

impl<'r> Default for ScreenWait<'r> {
    fn default() -> Self {
        Self::new()
    }
}

/// The READY record of channel `ch` of the shown acquisition `setup` as its screen codes into the
/// claim's window-code
/// buffer, released (`screen_readout`); returns their count.
fn pop_codes<B: Bus>(
    bus: &mut B,
    setup: &Setup,
    rec: &RecordView,
    part: Partial,
    ch: usize,
    claim: &mut scope_core::readout::Claim<'_>,
) -> usize {
    let codes = claim.codes();
    let mut count = 0;
    screen_readout(
        bus,
        setup,
        rec,
        part,
        ch,
        |_| {},
        |code| {
            codes[count] = code;
            count += 1;
        },
    );
    crate::window::release(bus, claim);
    count
}
