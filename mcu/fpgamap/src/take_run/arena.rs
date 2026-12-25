//! The shared 16 KB RAM arena and the one cast that lends parts of it as other plain data.

use super::*;

/// The O3/O4 arena (scope_core::take::ARENA_BYTES = 16 KB) as the TakeRunner sees it; the storage
/// is a fw static.
pub type Arena = [[i16; 2]; ARENA_POINTS];

/// Data the arena's codes can be lent as.
///
/// # Safety
/// Any bits are a valid value, and the type has no padding.
pub(super) unsafe trait Plain: Sized {
    const FITS: () = assert!(align_of::<Self>() <= align_of::<i16>());
}

/// The first bytes of `codes` as a `T`; the borrow of `codes` goes on in it.
#[inline(always)]
pub(super) fn view_mut<T: Plain>(codes: &mut [i16]) -> &mut T {
    const { T::FITS };
    assert!(size_of::<T>() <= size_of_val(codes));
    // SAFETY: inside `codes`, aligned (both asserted above), any bits are a valid T and T has no
    // padding (`Plain`); the exclusive borrow of `codes` covers it.
    unsafe { &mut *codes.as_mut_ptr().cast::<T>() }
}

/// `view_mut` of a shared borrow.
#[cfg(feature = "debug-cmds")]
#[inline(always)]
pub(super) fn view<T: Plain>(codes: &[i16]) -> &T {
    const { T::FITS };
    assert!(size_of::<T>() <= size_of_val(codes));
    // SAFETY: as `view_mut`, the borrow is shared.
    unsafe { &*codes.as_ptr().cast::<T>() }
}
