//! The state of the decode job (`DecodeJob`): one enum, so no mix of flags without a meaning.

use crate::decode::level::CfgError;

/// Where the job stands with its key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    /// No key.
    Idle,
    /// The next run read of the key is awaited. `last`: why the live record before has no list.
    Waiting { last: Option<NoList> },
    /// A run read is fed into the Range only. `last` = `Refused`: its decoder config was, so its
    /// end is `Done` with no list; `Flat`: the live record before was.
    Ranging { last: Option<NoList> },
    /// A run read is fed into the Range and the decoder. `last`: why the live record before has no
    /// list; I2C and SPI judge the record at its end, so the reason stays until then.
    Decoding { last: Option<NoList> },
    /// The last read of the key gave this.
    Done(Outcome),
}

/// What a finished read gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    /// The decoder's list.
    List,
    NoList(NoList),
}

/// Why a finished read has no list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NoList {
    /// A flat lane.
    Flat,
    /// The window holds no sample of the record.
    NoSamples,
    /// The decoder refused its config, or the finished record.
    Refused(CfgError),
}

impl State {
    /// A run read of the key is being fed; samples of any other read are dropped.
    pub(super) fn reading(self) -> bool {
        matches!(self, State::Ranging { .. } | State::Decoding { .. })
    }

    /// Why the last judged read has no list.
    pub(super) fn no_list(self) -> Option<NoList> {
        match self {
            State::Waiting { last } | State::Ranging { last } | State::Decoding { last } => last,
            State::Done(Outcome::NoList(why)) => Some(why),
            State::Idle | State::Done(Outcome::List) => None,
        }
    }
}
