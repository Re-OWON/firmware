//! The layout of `STAGING` (`pass::state`): the take-run memory, the phase scan's log and the
//! reserve that make up the RAM loader's staging view.
use core::mem::{MaybeUninit, size_of};

/// The take-run memory and the RAM loader's staging view in one `#[repr(C)]` static, side by side
/// with no padding before the first field, so a byte view can span all of it: the RAM loader image
/// may be `settings::loader_image::MAX_LEN` bytes (`staging_view`). Only two writers touch it, both
/// in the main loop: the TakeRunner's run buffers (span frames, compare extents, measure states,
/// FFT view trace) and the O3/O4 arena (take::ARENA_BYTES = 16 KB: FFT points, kept read-0 codes, a
/// RAW record or the REF words, as `arena_owner` says). The RAM loader stops both before it stages.
#[repr(C)]
pub(super) struct Staging {
    /// The TakeRunner's run buffers (uninit = .bss, written in place by `take_run::new`).
    pub(super) bufs: MaybeUninit<fpgamap::take_run::TakeRunBufs>,
    /// The O3/O4 arena.
    pub(super) arena: [[i16; 2]; scope_core::take::ARENA_POINTS],
    /// The phase scan's log (`acquire::ScanLog`): dead while an image is staged.
    #[cfg(feature = "debug-cmds")]
    pub(super) scan_log: crate::acquire::ScanLog,
    /// Reserve so the staging view spans a whole image even when the two buffers above pack shorter
    /// than `MAX_LEN` (today they do, by `STAGING_RESERVE` bytes). `.bss`: no flash cost, only RAM
    /// the stack would hold; 0 bytes once the two buffers reach `MAX_LEN` on their own.
    pub(super) reserve: MaybeUninit<[u8; STAGING_RESERVE]>,
}

/// Bytes the staging view would miss `MAX_LEN` by without `Staging::reserve`.
const STAGING_RESERVE: usize = settings::loader_image::MAX_LEN.saturating_sub(
    size_of::<MaybeUninit<fpgamap::take_run::TakeRunBufs>>()
        + size_of::<[[i16; 2]; scope_core::take::ARENA_POINTS]>()
        + SCAN_LOG_BYTES,
);
#[cfg(feature = "debug-cmds")]
const SCAN_LOG_BYTES: usize = size_of::<crate::acquire::ScanLog>();
#[cfg(not(feature = "debug-cmds"))]
const SCAN_LOG_BYTES: usize = 0;

/// The staging view spans at least a whole image: a longer one could not be staged here.
const _: () = assert!(size_of::<Staging>() >= settings::loader_image::MAX_LEN);
