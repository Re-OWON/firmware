//! Each function against the slice operation at every alignment of both ranges and every length of
//! 0 to 70, with guard bytes around the ranges; then the C and ARM run-time ABI names (argument
//! order, return value).

extern crate std;

use crate::symbols::*;
use core::ffi::c_void;

/// Guard bytes before and after every range: a write outside it shows.
const EDGE: usize = 16;
const GUARD: u8 = 0xA5;
const ALIGNS: usize = 8;
const MAX_LEN: usize = 70;
const SIZE: usize = EDGE + ALIGNS + MAX_LEN + EDGE;

#[repr(align(8))]
#[derive(Clone, Copy)]
struct Buf([u8; SIZE]);

/// `i * 7 + 3` mod 256, never the guard byte at the start: a copy of the wrong bytes shows.
fn source() -> Buf {
    Buf(core::array::from_fn(|i| (i * 7 + 3) as u8))
}

fn guarded() -> Buf {
    Buf([GUARD; SIZE])
}

/// The buffer after `op` ran on a copy of `start`, as the slice operation `expected` made it.
fn check_each(
    what: &str,
    start: Buf,
    op: impl Fn(&mut Buf, usize, usize, usize),
    expected: impl Fn(&mut Buf, usize, usize, usize),
) {
    for len in 0..=MAX_LEN {
        for d in 0..ALIGNS {
            for s in 0..ALIGNS {
                let (mut got, mut want) = (start, start);
                op(&mut got, d, s, len);
                expected(&mut want, d, s, len);
                assert_eq!(got.0, want.0, "{what}: {len} bytes, dest offset {d}, src offset {s}");
            }
        }
    }
}

#[test]
fn copy_equals_copy_from_slice_at_every_alignment_and_length() {
    let src = source();
    check_each(
        "copy",
        guarded(),
        // SAFETY: the ranges lie in the buffers of the test (offset + length <= SIZE).
        |b, d, s, len| unsafe {
            crate::copy(b.0.as_mut_ptr().add(EDGE + d), src.0.as_ptr().add(s), len);
        },
        |b, d, s, len| b.0[EDGE + d..EDGE + d + len].copy_from_slice(&src.0[s..s + len]),
    );
}

#[test]
fn fill_equals_slice_fill_at_every_alignment_and_length() {
    for byte in [0u8, 1, 0x80, 0xFF, 0x5A] {
        check_each(
            "fill",
            source(),
            // SAFETY: the ranges lie in the buffers of the test (offset + length <= SIZE).
            |b, d, _, len| unsafe { crate::fill(b.0.as_mut_ptr().add(EDGE + d), byte, len) },
            |b, d, _, len| b.0[EDGE + d..EDGE + d + len].fill(byte),
        );
    }
}

#[test]
fn compare_equals_the_slice_order_at_every_alignment_and_length() {
    let a = source();
    for len in 0..=MAX_LEN {
        for sa in 0..ALIGNS {
            for sb in 0..ALIGNS {
                // equal ranges, then one differing byte at each place of the range, both ways
                let mut b = guarded();
                b.0[sb..sb + len].copy_from_slice(&a.0[sa..sa + len]);
                // SAFETY: the ranges lie in the buffers of the test (offset + length <= SIZE).
                let run = |b: &Buf| unsafe {
                    crate::compare(a.0.as_ptr().add(sa), b.0.as_ptr().add(sb), len)
                };
                assert_eq!(run(&b), 0, "equal, {len} bytes, offsets {sa} {sb}");
                for at in 0..len {
                    for other in
                        [b.0[sb + at].wrapping_add(1), b.0[sb + at].wrapping_sub(1), !b.0[sb + at]]
                    {
                        let mut c = b;
                        c.0[sb + at] = other;
                        let want = i32::from(a.0[sa + at]) - i32::from(other);
                        assert_eq!(
                            run(&c),
                            want,
                            "{len} bytes, offsets {sa} {sb}, differs at {at}"
                        );
                        let slices = a.0[sa..sa + len].cmp(&c.0[sb..sb + len]);
                        assert_eq!(run(&c).signum(), slices as i32, "order of the slices");
                    }
                }
            }
        }
    }
}

/// The bytes behind the first difference never count: the first one decides.
#[test]
fn compare_stops_at_the_first_difference() {
    let (a, b) = ([1u8, 9, 0, 0], [1u8, 2, 255, 255]);
    // SAFETY: the ranges lie in the buffers of the test (offset + length <= SIZE).
    assert_eq!(unsafe { crate::compare(a.as_ptr(), b.as_ptr(), 4) }, 7);
    // SAFETY: the ranges lie in the buffers of the test (offset + length <= SIZE).
    assert_eq!(unsafe { crate::compare(b.as_ptr(), a.as_ptr(), 4) }, -7);
    // SAFETY: the ranges lie in the buffers of the test (offset + length <= SIZE).
    assert_eq!(unsafe { crate::compare(a.as_ptr(), b.as_ptr(), 1) }, 0);
}

/// Runs `call` with the address `offset` bytes into the buffer (at 0 and 8 the aligned names get
/// what they ask for); returns the buffer and whether `call` gave that address back (a function
/// with no return value gives it as it is).
fn at_offset(offset: usize, call: impl Fn(*mut c_void) -> *mut c_void) -> (Buf, bool) {
    let mut b = source();
    // SAFETY: the ranges lie in the buffers of the test (offset + length <= SIZE).
    let dest = unsafe { b.0.as_mut_ptr().add(EDGE + offset) }.cast();
    let back = call(dest);
    (b, back == dest)
}

const LEN: usize = 37;

#[test]
fn memcpy_names_copy_and_memcpy_returns_dest() {
    let src = source();
    for offset in [0usize, 8] {
        let want = {
            let mut b = source();
            b.0[EDGE + offset..EDGE + offset + LEN].copy_from_slice(&src.0[..LEN]);
            b
        };
        let s = src.0.as_ptr().cast::<c_void>();
        // SAFETY: the ranges lie in the buffers of the test (offset + length <= SIZE).
        let (b, back) = at_offset(offset, |d| unsafe { memcpy(d, s, LEN) });
        assert_eq!(b.0, want.0, "memcpy");
        assert!(back, "memcpy returns dest");
        for (name, f) in [
            (
                "__aeabi_memcpy",
                __aeabi_memcpy as unsafe extern "C" fn(*mut c_void, *const c_void, usize),
            ),
            ("__aeabi_memcpy4", __aeabi_memcpy4),
            ("__aeabi_memcpy8", __aeabi_memcpy8),
        ] {
            let (b, _) = at_offset(offset, |d| {
                // SAFETY: the ranges lie in the buffers of the test (offset + length <= SIZE).
                unsafe { f(d, s, LEN) };
                d
            });
            assert_eq!(b.0, want.0, "{name}: dest, src, len");
        }
    }
}

#[test]
fn memset_names_fill_in_their_argument_order() {
    for offset in [0usize, 8, 3] {
        let want = |byte: u8| {
            let mut b = source();
            b.0[EDGE + offset..EDGE + offset + LEN].fill(byte);
            b
        };
        // C: dest, byte (an int: only the low byte counts), len; returns dest
        // SAFETY: the ranges lie in the buffers of the test (offset + length <= SIZE).
        let (b, back) = at_offset(offset, |d| unsafe { memset(d, 0x1_7E, LEN) });
        assert_eq!(b.0, want(0x7E).0, "memset");
        assert!(back, "memset returns dest");
        if offset == 3 {
            continue;
        }
        // ARM: dest, len, byte; no return value
        for (name, f) in [
            ("__aeabi_memset", __aeabi_memset as unsafe extern "C" fn(*mut c_void, usize, i32)),
            ("__aeabi_memset4", __aeabi_memset4),
            ("__aeabi_memset8", __aeabi_memset8),
        ] {
            let (b, _) = at_offset(offset, |d| {
                // SAFETY: the ranges lie in the buffers of the test (offset + length <= SIZE).
                unsafe { f(d, LEN, 0x1_7E) };
                d
            });
            assert_eq!(b.0, want(0x7E).0, "{name}: dest, len, byte");
        }
        for (name, f) in [
            ("__aeabi_memclr", __aeabi_memclr as unsafe extern "C" fn(*mut c_void, usize)),
            ("__aeabi_memclr4", __aeabi_memclr4),
            ("__aeabi_memclr8", __aeabi_memclr8),
        ] {
            let (b, _) = at_offset(offset, |d| {
                // SAFETY: the ranges lie in the buffers of the test (offset + length <= SIZE).
                unsafe { f(d, LEN) };
                d
            });
            assert_eq!(b.0, want(0).0, "{name}: dest, len");
        }
    }
}

#[test]
fn memcmp_and_bcmp_return_the_difference() {
    let (a, b) = ([5u8, 6, 7, 8], [5u8, 6, 9, 1]);
    let (pa, pb) = (a.as_ptr().cast::<c_void>(), b.as_ptr().cast::<c_void>());
    // SAFETY: the ranges lie in the buffers of the test (offset + length <= SIZE).
    unsafe {
        assert_eq!(memcmp(pa, pb, 4), -2);
        assert_eq!(memcmp(pb, pa, 4), 2);
        assert_eq!(memcmp(pa, pb, 2), 0);
        assert_eq!(memcmp(pa, pb, 0), 0);
        assert_eq!(bcmp(pa, pb, 4), -2);
        assert_eq!(bcmp(pa, pa, 4), 0);
    }
}

/// Moves `len` bytes from offset `from` to offset `to` of one buffer with `move_bytes` and compares
/// the whole buffer with `copy_within`.
fn check_move(
    move_bytes: unsafe extern "C" fn(*mut c_void, *const c_void, usize),
    (from, to, len): (usize, usize, usize),
) {
    #[repr(align(8))]
    struct Two([u8; 2 * SIZE]);
    let mut moved = Two(core::array::from_fn(|i| i as u8));
    let mut expected = moved.0;
    assert!(from.max(to) + len + EDGE <= moved.0.len());
    let base = moved.0.as_mut_ptr();
    // SAFETY: both ranges lie in `moved` (asserted), which nothing else borrows.
    unsafe { move_bytes(base.add(to).cast(), base.add(from).cast(), len) };
    expected.copy_within(from..from + len, to);
    assert_eq!(moved.0, expected, "{len} bytes from {from} to {to}");
}

#[test]
fn memmove_names_equal_copy_within_at_every_alignment_overlap_and_direction() {
    for name in [__aeabi_memmove, __aeabi_memmove4, __aeabi_memmove8] {
        for len in 0..=MAX_LEN {
            for low in EDGE..EDGE + 4 {
                // every distance from the same place to past the end
                for apart in 0..=len + 4 {
                    check_move(name, (low, low + apart, len));
                    check_move(name, (low + apart, low, len));
                }
            }
        }
    }
}

#[test]
fn memmove_returns_dest() {
    let mut bytes = [1u8, 2, 3, 4];
    let base = bytes.as_mut_ptr();
    // SAFETY: both ranges of 3 bytes lie in `bytes`.
    let returned = unsafe { memmove(base.add(1).cast(), base.cast(), 3) };
    assert_eq!(returned, base.wrapping_add(1).cast());
    assert_eq!(bytes, [1, 1, 2, 3]);
}
