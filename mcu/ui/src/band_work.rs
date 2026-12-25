//! The costly steps of a band draw, taken through a value the caller of the draw passes: the
//! product takes `Direct`, a host test passes its own and sees which bands take a step.

/// Runs the steps. A band whose rows show nothing of a step must not take it: every screen is drawn
/// `BANDS` times.
pub trait BandWork: Copy {
    /// `make` formats a text the band shows.
    #[inline(always)]
    fn format<T>(self, make: impl FnOnce() -> T) -> T {
        make()
    }

    /// `take` reads one sample of the GEN preview curve (`gen::Sampler::at`, a file table column).
    #[inline(always)]
    fn sample<T>(self, take: impl FnOnce() -> T) -> T {
        take()
    }

    /// `make` formats one body line of the FFT label (counts as a `format` too).
    #[inline(always)]
    fn body_line<T>(self, make: impl FnOnce() -> T) -> T {
        self.format(make)
    }
}

/// Every step runs as it is.
#[derive(Clone, Copy)]
pub struct Direct;

impl BandWork for Direct {}
