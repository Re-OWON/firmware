//! The name of one of the two input channels.

/// An input channel. As a number (register row, settings byte, array index) CH1 = 0 and CH2 = 1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum ChannelId {
    #[default]
    Ch1 = 0,
    Ch2 = 1,
}

impl ChannelId {
    pub const BOTH: [ChannelId; 2] = [ChannelId::Ch1, ChannelId::Ch2];

    /// `f` of both channels as a `[CH1, CH2]` array, called for CH1 first.
    #[inline(always)] // two calls: smaller than a walk over `BOTH`
    pub fn each<T>(mut f: impl FnMut(ChannelId) -> T) -> [T; 2] {
        [f(ChannelId::Ch1), f(ChannelId::Ch2)]
    }

    /// CH2 (true) or CH1 (false).
    pub const fn of(ch2: bool) -> ChannelId {
        if ch2 { ChannelId::Ch2 } else { ChannelId::Ch1 }
    }

    /// The channel of the number `n`; None from 2 up.
    pub const fn from_index(n: usize) -> Option<ChannelId> {
        match n {
            0 => Some(ChannelId::Ch1),
            1 => Some(ChannelId::Ch2),
            _ => None,
        }
    }

    /// The place in a `[CH1, CH2]` array.
    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn other(self) -> ChannelId {
        ChannelId::of(matches!(self, ChannelId::Ch1))
    }
}

#[cfg(test)]
mod tests {
    use super::ChannelId;

    #[test]
    fn a_channel_and_its_number_convert_both_ways() {
        for (n, c) in ChannelId::BOTH.into_iter().enumerate() {
            assert_eq!((c.index(), ChannelId::from_index(n)), (n, Some(c)));
            assert_eq!((c.other().index(), ChannelId::of(n == 1)), (1 - n, c));
        }
        assert_eq!(ChannelId::from_index(2), None);
    }
}
