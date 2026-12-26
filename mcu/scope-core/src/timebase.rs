//! The time base: one step of the time per division.

use crate::acq::one_two_five;

/// Number of time base steps.
pub const TIMEBASES: usize = 35;

macro_rules! timebases {
    ($($step:ident $label:literal,)*) => {
        /// A time base. As a number (settings byte, reference wave, console, table index) the
        /// steps count from 0 = 5 ns/div to 34 = 1000 s/div; the order is fastest first.
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        #[repr(u8)]
        pub enum Tb {
            $(#[doc = $label] $step,)*
        }

        impl Tb {
            /// Every time base, the fastest first.
            pub const ALL: [Tb; TIMEBASES] = [$(Tb::$step,)*];

            /// The s/div label as the screen and the SCPI header show it.
            pub const fn label(self) -> &'static str {
                const LABEL: [&str; TIMEBASES] = [$($label,)*];
                LABEL[self.index()]
            }
        }
    };
}

timebases! {
    Ns5 "5.0ns",
    Ns10 "10ns",
    Ns20 "20ns",
    Ns50 "50ns",
    Ns100 "100ns",
    Ns200 "200ns",
    Ns500 "500ns",
    Us1 "1.0us",
    Us2 "2.0us",
    Us5 "5.0us",
    Us10 "10us",
    Us20 "20us",
    Us50 "50us",
    Us100 "100us",
    Us200 "200us",
    Us500 "500us",
    Ms1 "1.0ms",
    Ms2 "2.0ms",
    Ms5 "5.0ms",
    Ms10 "10ms",
    Ms20 "20ms",
    Ms50 "50ms",
    Ms100 "100ms",
    Ms200 "200ms",
    Ms500 "500ms",
    S1 "1.0s",
    S2 "2.0s",
    S5 "5.0s",
    S10 "10s",
    S20 "20s",
    S50 "50s",
    S100 "100s",
    S200 "200s",
    S500 "500s",
    S1000 "1000s",
}

impl Tb {
    pub const FASTEST: Tb = Tb::Ns5;
    pub const SLOWEST: Tb = Tb::S1000;

    /// The time base of the number `n`; None from `TIMEBASES` up.
    pub const fn from_index(n: usize) -> Option<Tb> {
        if n < TIMEBASES { Some(Tb::ALL[n]) } else { None }
    }

    /// The number of the time base, the place in a table with one entry per step.
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Time per division in ns (1-2-5 sequence from 5 ns: 5, 10, 20, 50, ...).
    pub const fn ns(self) -> u64 {
        one_two_five(self.index() + 2, 1)
    }

    /// `steps` steps slower, at most `SLOWEST`.
    pub fn slower(self, steps: usize) -> Tb {
        Tb::from_index(self.index() + steps).unwrap_or(Tb::SLOWEST)
    }

    /// One step faster, at least `FASTEST`.
    pub fn faster(self) -> Tb {
        Tb::ALL[self.index().saturating_sub(1)]
    }
}

/// The number: dumps and test messages name a time base as the console does.
impl core::fmt::Debug for Tb {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        (*self as u8).fmt(f)
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    #[test]
    fn a_time_base_and_its_number_convert_both_ways() {
        for (n, tb) in Tb::ALL.into_iter().enumerate() {
            assert_eq!((tb.index(), Tb::from_index(n)), (n, Some(tb)));
            assert_eq!(std::format!("{tb:?}"), std::format!("{n}"));
        }
        for n in [TIMEBASES, 200, 255, usize::MAX] {
            assert_eq!(Tb::from_index(n), None);
        }
    }

    #[test]
    fn a_step_stops_at_the_fastest_and_the_slowest_time_base() {
        assert_eq!(
            (Tb::Ms1.slower(1), Tb::Ms1.slower(3), Tb::Ms1.faster()),
            (Tb::Ms2, Tb::Ms10, Tb::Us500)
        );
        assert_eq!((Tb::S500.slower(1), Tb::S500.slower(3)), (Tb::SLOWEST, Tb::SLOWEST));
        assert_eq!((Tb::SLOWEST.slower(1), Tb::FASTEST.faster()), (Tb::SLOWEST, Tb::FASTEST));
    }
}
