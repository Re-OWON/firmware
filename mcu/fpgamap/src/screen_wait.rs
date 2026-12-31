//! The suspended screen read-out of an SCPI `CHn?` query: `ScreenWait` takes the shown record and
//! polls it once per main-loop pass; the codes land in the Screen claim's buffer.
use crate::Bus;
use crate::start::{screen_part, screen_readout, screen_take};
use scope_core::channel::ChannelId;
use scope_core::record_view::RecordView;
use scope_core::setup::{Setup, same_record};
use scope_core::trig_align::HeldTrace;
use scope_core::window::{Fmt, Place};

mod cold;
use cold::lacks_picture;

/// The screen read-out of a suspended CHn? query, one step per main-loop pass (as csv's Wait). The
/// caller owns the read-out arbiter (`start` claims its Screen buffer; fw: the static of
/// readout.rs).
///
/// A held record in an INTERP window is read with the trace where its picture has it, so that the
/// host gets the curve on the screen. The first picture of the record finds that place
/// (`TakeRunner::held_trace`): before it the read-out waits, without a claim, for the take run that
/// draws it, at most the READY deadline; then it reads from the nominal place. The read-out of a
/// running record finds the place itself, by the rule of the display (`start::screen_readout`).
pub struct ScreenWait<'r> {
    wait: Wait,
    /// Where the window of the take is placed (`take::placed_part`).
    at: Place,
    /// The Screen claim of the read-out arbiter (the window-code buffer), from the take to the
    /// abort or, after a Ready poll, to `reply_done` (the reply read its codes from the buffer).
    claim: Option<scope_core::readout::Claim<'r>>,
}

/// What the query in flight waits for.
enum Wait {
    /// No query.
    Idle,
    /// The first picture of the held record; nothing is taken and nothing claimed.
    Picture(Query),
    /// READY of the take.
    Ready { query: Query, place: PlaceFrom },
}

/// Where a take gets the place of the trace of a held record from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PlaceFrom {
    /// Its picture, which the read-out waits for.
    Picture,
    /// What is known at READY: the wait for the picture is over.
    Known,
}

/// The record of a CHn? query.
#[derive(Clone, Copy)]
struct Query {
    /// The shown acquisition of the record.
    setup: Setup,
    /// `RecordView::gen` of the record.
    gen: u32,
    /// The wait began at this ms (`Wait::Ready`: CMD_TAKE written).
    since_ms: u32,
    /// The channel the query asked for.
    ch: ChannelId,
}

impl<'r> ScreenWait<'r> {
    pub const fn new() -> Self {
        ScreenWait { wait: Wait::Idle, at: Place { zero: 0, fmt: Fmt::Dual }, claim: None }
    }

    /// Takes the record of the shown acquisition through its display window's take window (unit
    /// INTERP = the PASS source the MCU interpolates; h-pos and roll as displayed) for the query of
    /// channel `ch`. None running, or a hold with no record (FPGA stopped and no DONE record):
    /// nothing taken (the display window back), the next `poll` ends with NoRecord at once, no
    /// READY deadline. Ends a wait for the picture (`take_due`): this take waits for none.
    pub fn start<B: Bus>(
        &mut self,
        bus: &mut B,
        setup: Option<&Setup>,
        rec: RecordView,
        ms: u32,
        ch: ChannelId,
        readout: &'r scope_core::readout::ReadOut,
    ) {
        let waited = matches!(self.wait, Wait::Picture(_));
        let place = if waited { PlaceFrom::Known } else { PlaceFrom::Picture };
        self.abort(bus);
        if let (Some(s), Some(mut claim)) =
            (setup, readout.claim(scope_core::readout::Holder::Screen))
        {
            if screen_take(bus, s, &rec, &mut claim) {
                self.at = s.place(&rec);
                let query = Query { setup: *s, gen: rec.gen, since_ms: ms, ch };
                self.wait = Wait::Ready { query, place };
                self.claim = Some(claim);
            }
        }
    }

    /// One poll: Some(Some(codes)) once READY came (the record popped into the read-out window-code
    /// buffer as the screen points of its display window, released, the display window back; a roll
    /// record gives its written points only); Some(None) = NoRecord: the deadline passed or the
    /// acquisition changed / restarted / stopped meanwhile (released, as in csv's Wait). None =
    /// still waiting. The codes borrow the Screen claim's buffer (`self.claim`) until the reply is
    /// written (`reply_done`). `trace` = the place of the trace of a held record
    /// (`TakeRunner::held_trace`), None while the acquisition runs: a record that is held at its
    /// READY and has no picture yet is released, and the query waits for the picture.
    pub fn poll<B: Bus>(
        &mut self,
        bus: &mut B,
        setup: Option<&Setup>,
        rec: RecordView,
        ms: u32,
        trace: Option<HeldTrace>,
    ) -> Option<Option<&[i8]>> {
        let (query, place) = match self.wait {
            Wait::Idle => return Some(None),
            Wait::Picture(query) if query.is_of(setup, &rec) => return None,
            Wait::Picture(_) => {
                self.abort(bus);
                return Some(None);
            }
            Wait::Ready { query, place } => (query, place),
        };
        let Query { setup: s, since_ms: since, ch, .. } = query;
        let same = query.is_of(setup, &rec);
        // a taken record comes with its claim (`start`)
        let ready = same && self.claim.as_ref().is_some_and(|c| crate::window::ready(bus, c));
        if !ready {
            if same && ms.wrapping_sub(since) < s.acq().ready_deadline_ms() {
                return None;
            }
            self.abort(bus);
            return Some(None);
        }
        if place == PlaceFrom::Picture && lacks_picture(&s, &rec, trace) {
            self.abort(bus);
            self.wait = Wait::Picture(Query { since_ms: ms, ..query });
            return None;
        }
        let claim = self.claim.as_mut()?;
        let part = screen_part(bus, &s, &rec, &mut self.at, claim)?;
        self.wait = Wait::Idle;
        let codes = claim.codes();
        let mut count = 0;
        let points = screen_readout(bus, &s, &rec, part, ch, trace, |code| {
            codes[count] = code;
            count += 1;
        });
        crate::window::release(bus, claim);
        Some(Some(claim.view(points)))
    }

    /// The reply of a Ready poll is written (or dropped with its message): the Screen claim and its
    /// buffer are free.
    pub fn reply_done(&mut self) {
        self.claim = None;
    }
}

impl<'r> Default for ScreenWait<'r> {
    fn default() -> Self {
        Self::new()
    }
}

impl Query {
    /// The record of the query is still the shown one.
    fn is_of(&self, setup: Option<&Setup>, rec: &RecordView) -> bool {
        same_record(&self.setup, self.gen, setup, rec.gen)
    }
}
