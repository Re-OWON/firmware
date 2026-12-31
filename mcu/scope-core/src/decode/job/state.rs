//! The state of the decode job (`DecodeJob`): one enum, so no mix of flags without a meaning.

use crate::decode::level::CfgError;

/// Where the job stands with its key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    /// No key.
    Idle,
    /// The next run read of the key is awaited. `refused`: the live record before was refused.
    Waiting { refused: Option<CfgError> },
    /// A run read is fed into the Range only. `refused`: its decoder config was, so its end is
    /// `Done` with no list.
    Ranging { refused: Option<CfgError> },
    /// A run read is fed into the Range and the decoder. `refused`: the live record before was; I2C
    /// and SPI judge the record at its end, so the reason stays until then.
    Decoding { refused: Option<CfgError> },
    /// The last read of the key gave this.
    Done(Outcome),
}

/// What a finished read gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    /// The decoder's list.
    List,
    /// No list: a flat lane or an empty window.
    Flat,
    /// No list: the decoder refused its config, or the finished record.
    Refused(CfgError),
}

impl State {
    /// A run read of the key is being fed; samples of any other read are dropped.
    pub(super) fn reading(self) -> bool {
        matches!(self, State::Ranging { .. } | State::Decoding { .. })
    }

    /// The last judged read was refused.
    pub(super) fn refused(self) -> Option<CfgError> {
        match self {
            State::Waiting { refused }
            | State::Ranging { refused }
            | State::Decoding { refused } => refused,
            State::Done(Outcome::Refused(e)) => Some(e),
            _ => None,
        }
    }
}
