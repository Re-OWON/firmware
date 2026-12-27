//! `memmove` of the app (`fw` only; the bootloader and the RAM loader link `memloops`): the strong
//! symbols here win at the link over the weak ones of `compiler_builtins`, whose unrolled copies
//! in both directions are 1.4 KB. Ranges that do not overlap go to `memcpy`; an overlap (a buffer
//! moved up, an element taken out) runs a short loop.
#![cfg_attr(not(test), no_std)]

/// Called for whole pixel rows by the screen passes: `mcu/fw/memory.x` places it in the fast
/// flash (the pattern names the module `hot`).
pub mod hot {
    use core::ptr::copy_nonoverlapping;

    const WORD: usize = size_of::<u32>();

    /// Both addresses are on a word boundary.
    #[inline(always)]
    fn on_words(dest: *mut u8, src: *const u8) -> bool {
        (dest.addr() | src.addr()).is_multiple_of(WORD)
    }

    /// Copies `len` bytes as if through a buffer in between. The loops are volatile: the
    /// compiler makes a call of `memmove` of a plain copy loop.
    ///
    /// # Safety
    /// `src` is valid for reads and `dest` for writes of `len` bytes; the two may overlap.
    #[inline(never)]
    pub unsafe fn copy(mut dest: *mut u8, mut src: *const u8, len: usize) {
        if dest.addr().abs_diff(src.addr()) >= len {
            // SAFETY: the caller's ranges, and the distance is at least the length: no overlap.
            return unsafe { copy_nonoverlapping(src, dest, len) };
        }
        let mut left = len;
        if dest.addr() < src.addr() {
            while left != 0 {
                if on_words(dest, src) {
                    while left >= WORD {
                        // SAFETY: `left` >= 4 bytes of the caller's ranges lie ahead, both aligned;
                        // `dest` < `src`: only bytes already read are overwritten.
                        unsafe {
                            dest.cast::<u32>().write_volatile(src.cast::<u32>().read_volatile());
                            (dest, src) = (dest.add(WORD), src.add(WORD));
                        }
                        left -= WORD;
                    }
                    if left == 0 {
                        return;
                    }
                }
                // SAFETY: `left` >= 1 byte of the caller's ranges lies ahead; order as above.
                unsafe {
                    dest.write_volatile(src.read_volatile());
                    (dest, src) = (dest.add(1), src.add(1));
                }
                left -= 1;
            }
            return;
        }
        // SAFETY: one past the end of the caller's ranges.
        (dest, src) = unsafe { (dest.add(len), src.add(len)) };
        while left != 0 {
            if on_words(dest, src) {
                while left >= WORD {
                    // SAFETY: `left` >= 4 bytes of the caller's ranges lie behind, both aligned;
                    // `dest` > `src`: only bytes already read are overwritten.
                    unsafe {
                        (dest, src) = (dest.sub(WORD), src.sub(WORD));
                        dest.cast::<u32>().write_volatile(src.cast::<u32>().read_volatile());
                    }
                    left -= WORD;
                }
                if left == 0 {
                    return;
                }
            }
            // SAFETY: `left` >= 1 byte of the caller's ranges lies behind; order as above.
            unsafe {
                (dest, src) = (dest.sub(1), src.sub(1));
                dest.write_volatile(src.read_volatile());
            }
            left -= 1;
        }
    }
}

/// The names the compiler calls: C's `memmove` and the three of the ARM run-time ABI (any, 4-byte
/// and 8-byte alignment). Each calls `hot::copy`, never another of these names: the compiler
/// takes a call of `memmove` for its own operation and makes it a call of `__aeabi_memmove`,
/// which would then call itself.
#[cfg(target_os = "none")]
mod symbols {
    use core::ffi::c_void;

    /// # Safety
    /// As C's `memmove`: `src` is valid for reads and `dest` for writes of `len` bytes.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn memmove(dest: *mut c_void, src: *const c_void, len: usize) -> *mut c_void {
        // SAFETY: the caller's contract is that of `hot::copy`.
        unsafe { crate::hot::copy(dest.cast(), src.cast(), len) };
        dest
    }

    macro_rules! aeabi_memmove {
        ($($name:ident)*) => { $(
            /// # Safety
            /// As `memmove`.
            #[unsafe(no_mangle)]
            unsafe extern "C" fn $name(dest: *mut c_void, src: *const c_void, len: usize) {
                // SAFETY: the caller's contract is that of `hot::copy`.
                unsafe { crate::hot::copy(dest.cast(), src.cast(), len) };
            }
        )* };
    }
    aeabi_memmove!(__aeabi_memmove __aeabi_memmove4 __aeabi_memmove8);
}

#[cfg(test)]
mod tests {
    use crate::hot::copy;

    /// Bytes around every range: a write outside it shows.
    const EDGE: usize = 16;

    #[repr(align(8))]
    struct Aligned([u8; 256]);

    fn pattern() -> Aligned {
        Aligned(core::array::from_fn(|i| i as u8))
    }

    /// Moves `len` bytes from offset `from` to offset `to` and compares the whole array with
    /// `copy_within`.
    fn check(from: usize, to: usize, len: usize) {
        let (mut moved, mut expected) = (pattern(), pattern());
        let base = moved.0.as_mut_ptr();
        assert!(from.max(to) + len + EDGE <= moved.0.len());
        // SAFETY: both ranges lie in `moved` (asserted), which nothing else borrows.
        unsafe { copy(base.add(to), base.add(from), len) };
        expected.0.copy_within(from..from + len, to);
        assert_eq!(moved.0, expected.0, "{len} bytes from {from} to {to}");
    }

    #[test]
    fn copy_equals_copy_within_at_every_alignment_overlap_and_direction() {
        for len in 0..=70 {
            for align in 0..4 {
                let low = EDGE + align;
                // every distance: apart 0 (the same place) to past the end (no overlap); it holds
                // each overlap of 0 to `len` bytes and each alignment of the other range
                for apart in 0..=len + 4 {
                    check(low, low + apart, len);
                    check(low + apart, low, len);
                }
            }
        }
    }
}
