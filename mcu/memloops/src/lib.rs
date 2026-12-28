//! The memory functions of the images short of space (the own bootloader and the RAM loader):
//! `memcpy`, `memmove`, `memset`, `memcmp` and the ARM run-time ABI names, short loops in place of
//! those of `compiler_builtins` (1.7 to 2.4 KB). The app has its own `memmove` (crate `memmove`).
//!
//! The loops are volatile: the compiler makes a call of `memcpy` or `memset` of a plain copy or
//! fill loop, and that call would be the loop itself. A loop over whole words runs where the
//! addresses allow it.
#![no_std]

#[cfg(test)]
mod tests;

const WORD: usize = size_of::<u32>();

/// Copies `len` bytes from `src` to `dest`, upwards: the ranges do not overlap, or `dest` is the
/// lower one (then only bytes already read are overwritten).
///
/// # Safety
/// `src` is valid for reads and `dest` for writes of `len` bytes.
#[inline(never)]
pub unsafe fn copy(mut dest: *mut u8, mut src: *const u8, mut len: usize) {
    while len != 0 {
        let words = (dest.addr() | src.addr()).is_multiple_of(WORD) && len >= WORD;
        let step = if words { WORD } else { 1 };
        // SAFETY: `step` <= `len` bytes of the caller's ranges lie ahead; `words`: both aligned.
        unsafe {
            if words {
                dest.cast::<u32>().write_volatile(src.cast::<u32>().read_volatile());
            } else {
                dest.write_volatile(src.read_volatile());
            }
            (dest, src) = (dest.add(step), src.add(step));
        }
        len -= step;
    }
}

/// Copies `len` bytes from `src` to `dest` as if through a buffer in between.
///
/// # Safety
/// `src` is valid for reads and `dest` for writes of `len` bytes; the two may overlap.
#[inline(never)]
pub unsafe fn copy_overlapping(dest: *mut u8, src: *const u8, mut len: usize) {
    // `dest` below `src` wraps to a distance above every length
    if dest.addr().wrapping_sub(src.addr()) >= len {
        // SAFETY: the caller's ranges; `dest` is the lower one or they do not overlap.
        return unsafe { copy(dest, src, len) };
    }
    while len != 0 {
        let words = (dest.addr() | src.addr() | len).is_multiple_of(WORD);
        len -= if words { WORD } else { 1 };
        // SAFETY: the word or byte at the end of what is left of the caller's ranges; `words`: both
        // aligned. `dest` is the higher one: only bytes already read are overwritten.
        unsafe {
            let (to, from) = (dest.add(len), src.add(len));
            if words {
                to.cast::<u32>().write_volatile(from.cast::<u32>().read_volatile());
            } else {
                to.write_volatile(from.read_volatile());
            }
        }
    }
}

/// Sets `len` bytes at `dest` to `byte`.
///
/// # Safety
/// `dest` is valid for writes of `len` bytes.
#[inline(never)]
pub unsafe fn fill(mut dest: *mut u8, byte: u8, mut len: usize) {
    let word = u32::from(byte) * 0x0101_0101;
    while len != 0 {
        let words = dest.addr().is_multiple_of(WORD) && len >= WORD;
        let step = if words { WORD } else { 1 };
        // SAFETY: `step` <= `len` bytes of the caller's range lie ahead; `words`: aligned.
        unsafe {
            if words {
                dest.cast::<u32>().write_volatile(word);
            } else {
                dest.write_volatile(byte);
            }
            dest = dest.add(step);
        }
        len -= step;
    }
}

/// The difference of the first two bytes that differ (`a` minus `b`), 0 for equal ranges.
///
/// # Safety
/// `a` and `b` are valid for reads of `len` bytes.
#[inline(never)]
pub unsafe fn compare(mut a: *const u8, mut b: *const u8, mut len: usize) -> i32 {
    while len != 0 {
        // SAFETY: one of `len` >= 1 bytes of the caller's ranges lies ahead.
        let (x, y) = unsafe { (a.read_volatile(), b.read_volatile()) };
        if x != y {
            return i32::from(x) - i32::from(y);
        }
        // SAFETY: at most one past the end.
        (a, b) = unsafe { (a.add(1), b.add(1)) };
        len -= 1;
    }
    0
}

/// The C names and those of the ARM run-time ABI (any, 4-byte and 8-byte alignment). Each calls
/// one of the loops above, never another of these names. The host test builds them without the
/// symbol name (the C library has those).
#[cfg(any(target_os = "none", test))]
pub mod symbols {
    use core::ffi::{c_int, c_void};

    /// # Safety
    /// As C's `memcpy`.
    #[cfg_attr(target_os = "none", unsafe(no_mangle))]
    pub unsafe extern "C" fn memcpy(
        dest: *mut c_void,
        src: *const c_void,
        len: usize,
    ) -> *mut c_void {
        // SAFETY: the caller's contract is that of `copy`.
        unsafe { super::copy(dest.cast(), src.cast(), len) };
        dest
    }

    /// # Safety
    /// As C's `memmove`.
    #[cfg_attr(target_os = "none", unsafe(no_mangle))]
    pub unsafe extern "C" fn memmove(
        dest: *mut c_void,
        src: *const c_void,
        len: usize,
    ) -> *mut c_void {
        // SAFETY: the caller's contract is that of `copy_overlapping`.
        unsafe { super::copy_overlapping(dest.cast(), src.cast(), len) };
        dest
    }

    /// # Safety
    /// As C's `memset`.
    #[cfg_attr(target_os = "none", unsafe(no_mangle))]
    pub unsafe extern "C" fn memset(dest: *mut c_void, byte: c_int, len: usize) -> *mut c_void {
        // SAFETY: the caller's contract is that of `fill`; C takes the low byte of `byte`.
        unsafe { super::fill(dest.cast(), byte as u8, len) };
        dest
    }

    /// # Safety
    /// As C's `memcmp`.
    #[cfg_attr(target_os = "none", unsafe(no_mangle))]
    pub unsafe extern "C" fn memcmp(a: *const c_void, b: *const c_void, len: usize) -> c_int {
        // SAFETY: the caller's contract is that of `compare`.
        unsafe { super::compare(a.cast(), b.cast(), len) }
    }

    /// # Safety
    /// As `memcmp` (only the sign of zero or not is used).
    #[cfg_attr(target_os = "none", unsafe(no_mangle))]
    pub unsafe extern "C" fn bcmp(a: *const c_void, b: *const c_void, len: usize) -> c_int {
        // SAFETY: the caller's contract is that of `compare`.
        unsafe { super::compare(a.cast(), b.cast(), len) }
    }

    macro_rules! aeabi {
        ($copy:ident $move:ident $set:ident $clr:ident) => {
            /// # Safety
            /// As `memcpy`; no return value.
            #[cfg_attr(target_os = "none", unsafe(no_mangle))]
            pub unsafe extern "C" fn $copy(dest: *mut c_void, src: *const c_void, len: usize) {
                // SAFETY: the caller's contract is that of `copy`.
                unsafe { super::copy(dest.cast(), src.cast(), len) };
            }

            /// # Safety
            /// As `memmove`; no return value.
            #[cfg_attr(target_os = "none", unsafe(no_mangle))]
            pub unsafe extern "C" fn $move(dest: *mut c_void, src: *const c_void, len: usize) {
                // SAFETY: the caller's contract is that of `copy_overlapping`.
                unsafe { super::copy_overlapping(dest.cast(), src.cast(), len) };
            }

            /// # Safety
            /// As `memset`, but the arguments are `dest`, `len`, `byte`; no return value.
            #[cfg_attr(target_os = "none", unsafe(no_mangle))]
            pub unsafe extern "C" fn $set(dest: *mut c_void, len: usize, byte: c_int) {
                // SAFETY: the caller's contract is that of `fill`.
                unsafe { super::fill(dest.cast(), byte as u8, len) };
            }

            /// # Safety
            /// `dest` is valid for writes of `len` bytes.
            #[cfg_attr(target_os = "none", unsafe(no_mangle))]
            pub unsafe extern "C" fn $clr(dest: *mut c_void, len: usize) {
                // SAFETY: the caller's contract is that of `fill`.
                unsafe { super::fill(dest.cast(), 0, len) };
            }
        };
    }
    aeabi!(__aeabi_memcpy __aeabi_memmove __aeabi_memset __aeabi_memclr);
    aeabi!(__aeabi_memcpy4 __aeabi_memmove4 __aeabi_memset4 __aeabi_memclr4);
    aeabi!(__aeabi_memcpy8 __aeabi_memmove8 __aeabi_memset8 __aeabi_memclr8);
}
