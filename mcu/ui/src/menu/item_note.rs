//! The one item-box note of the menu.
use super::Act;
use crate::selfcal_note::SelfCalNote;

/// The note in the box of one item until the next key or the next note of any item.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ItemNote {
    /// The result of an action, in words.
    Text(Act, &'static str),
    /// A Self-cal runs: noted on its item, and its panel is up.
    SelfCalRunning,
}

impl ItemNote {
    pub(super) fn act(self) -> Act {
        match self {
            ItemNote::Text(act, _) => act,
            ItemNote::SelfCalRunning => Act::SelfCal,
        }
    }

    pub(super) fn text(self) -> &'static str {
        match self {
            ItemNote::Text(_, text) => text,
            ItemNote::SelfCalRunning => const { SelfCalNote::Running.tag() },
        }
    }
}
