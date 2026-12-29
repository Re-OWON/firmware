//! The AUTO key: range, position, trigger and timebase from looks at the block extremes and the
//! frequency counter of the FPGA stats block (docs/37-stats.md); no record is judged. The app
//! applies a Setup, waits for the counter and calls `Autoset::step` with what each channel that is
//! on shows, until `Step::Done`.

use crate::fe::Channel;
use crate::setup::Setup;
use crate::timebase::Tb;

/// At least this many periods across the 12 screen divisions.
pub const MIN_PERIODS: u64 = 2;

/// What a look shows of one channel: the extremes of a level block (signed codes, 0 = the screen
/// centre, 1 code = 1 px, so GND is at the channel's position) and the counter reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    pub max: i8,
    pub min: i8,
    pub milli_hz: Option<u64>,
}

/// What AUTO ends with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    /// A signal with a frequency: fitted, timebase of its period.
    Signal,
    /// A height or a voltage without a frequency: fitted, roll timebase.
    NoFrequency,
    /// Nothing on any channel: the user's Setup.
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Apply this Setup, wait for the counter, call `step` again.
    Again(Setup),
    /// Final Setup (apply it; AUTO ends).
    Done(Setup, Found),
}

#[derive(Clone, Copy, Debug)]
pub struct Autoset {
    /// The channels AUTO started from: a channel with nothing on it gets its own back.
    user_ch: [Channel; 2],
}

impl Autoset {
    /// A new AUTO from the user's Setup and the Setup of its first look. `long`: the second press.
    /// The looks change the channels only, so the trigger and the timebase stay the user's until
    /// the end.
    pub fn begin(user: &Setup, _long: bool) -> (Autoset, Setup) {
        (Autoset { user_ch: user.ch }, *user)
    }

    /// One look: `s` = the Setup that `seen` was taken with (None = channel off or no reading),
    /// `elapsed_ms` = the time since the key.
    pub fn step(&mut self, s: &Setup, _seen: [Option<Seen>; 2], _elapsed_ms: u32) -> Step {
        Step::Done(Setup { ch: self.user_ch, ..*s }, Found::Nothing)
    }
}

/// Fastest timebase whose 12 divisions hold at least MIN_PERIODS periods of `period_ps`.
pub fn fit_tb(period_ps: u64) -> Tb {
    Tb::ALL
        .into_iter()
        .find(|tb| u64::from(crate::window::DIVS) * tb.ns() * 1000 >= MIN_PERIODS * period_ps)
        .unwrap_or(Tb::SLOWEST)
}
