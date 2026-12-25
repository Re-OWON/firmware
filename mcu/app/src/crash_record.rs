//! The crash record: what the fw fault handlers (fw fault.rs) store in RAM across a reset and the
//! console `CRASH?` decodes. Pure logic (host tests inline in `fault_record_tests`).

use core::ops::Range;

/// The crash record (fw `FAULT_RECORD`). It lies in RAM across a reset and the SWD scripts read it
/// as nine words (a script of the authors' toolchain), so the order of the words is fixed.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaultRecord {
    /// `KIND_HARDFAULT`, `KIND_UNHANDLED_IRQ` or `KIND_PANIC`; anything else = nothing recorded.
    pub kind: u32,
    /// Of the stacked frame, 0 = not known. A panic: the words from here to `status.hfsr` are its
    /// calls (`panic_record`).
    pub pc: u32,
    pub lr: u32,
    /// An unhandled interrupt: its number.
    pub xpsr: u32,
    pub status: FaultStatus,
    /// Address of the exception frame (SP at entry minus the frame); without a frame the SP at the
    /// crash.
    pub frame_sp: u32,
}
/// CFSR MMFSR bit MSTKERR: the exception entry could not stack the frame (MPU, e.g. into the
/// stack guard).
pub const CFSR_MSTKERR: u32 = 1 << 4;
/// CFSR BFSR bit STKERR: the exception entry could not stack the frame (bus fault).
pub const CFSR_STKERR: u32 = 1 << 12;

/// System control registers read at crash time (words of `FaultRecord`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaultStatus {
    pub cfsr: u32,
    pub hfsr: u32,
    /// ICSR (active vector).
    pub icsr: u32,
    /// MMFAR: the faulting data address; valid only with CFSR MMARVALID (bit 7).
    pub mmfar: u32,
}

/// True when the exception entry failed to stack the frame: the frame words at the frame address
/// are then not the
/// faulting context but whatever the RAM held before.
pub fn frame_unstacked(cfsr: u32) -> bool {
    cfsr & (CFSR_MSTKERR | CFSR_STKERR) != 0
}

/// Record of a fault with a stacked exception frame (HardFault). When stacking failed
/// (`frame_unstacked`) pc, lr and xpsr are written 0 (unreliable, not the faulting context); the
/// frame SP and MMFAR still locate the fault.
pub fn frame_record(
    kind: u32,
    frame_pc_lr_xpsr: [u32; 3],
    frame_sp: u32,
    status: FaultStatus,
) -> FaultRecord {
    let [pc, lr, xpsr] = if frame_unstacked(status.cfsr) { [0; 3] } else { frame_pc_lr_xpsr };
    FaultRecord { kind, pc, lr, xpsr, status, frame_sp }
}

/// Record of an unhandled interrupt (no frame): the interrupt number in the xpsr word, pc and lr 0;
/// `sp` = the stack
/// pointer at the crash.
pub fn plain_record(kind: u32, detail: u32, sp: u32, status: FaultStatus) -> FaultRecord {
    FaultRecord { kind, pc: 0, lr: 0, xpsr: detail, status, frame_sp: sp }
}

/// Calls a panic record keeps. Up to 2 innermost ones lie in the panic functions of `core`
/// (`Option::unwrap` goes through `unwrap_failed` and `panic`), the rest name the panicking
/// function and its callers.
pub const PANIC_CALLS: usize = 5;

/// The calls that led to a panic, innermost first; 0 after the end of the chain.
///
/// Walks the frame pointers: a function that makes calls stores its caller's frame pointer and, one
/// word above, its return address. `frame` = the frame pointer of the panic handler, whose own
/// return address (always in `core::panicking::panic_fmt`) is left out. `stack` = the RAM from the
/// stack pointer to the stack top; `read` gives the word at an address and is asked only for
/// aligned words inside `stack`.
///
/// A call is kept as its return address - 3 (the Thumb bit off, back into the call instruction):
/// the return address itself may already belong to the next line or function.
pub fn panic_calls(frame: u32, stack: Range<u32>, read: impl Fn(u32) -> u32) -> [u32; PANIC_CALLS] {
    let mut chain = [0; PANIC_CALLS + 1];
    let (mut frame, mut low) = (frame, stack.start);
    for call in &mut chain {
        // The frames lie one above the other, so the walk ends in any case.
        if frame % 4 != 0 || frame < low || stack.end.saturating_sub(frame) < 8 {
            break;
        }
        *call = read(frame + 4).wrapping_sub(3);
        low = frame + 8;
        frame = read(frame);
    }
    let [_, calls @ ..] = chain;
    calls
}

/// Record of a panic: `calls` (`panic_calls`) in the words pc, lr, xpsr, CFSR and HFSR; `sp` as
/// `plain_record`.
pub fn panic_record(calls: [u32; PANIC_CALLS], sp: u32, status: FaultStatus) -> FaultRecord {
    let [pc, lr, xpsr, cfsr, hfsr] = calls;
    let status = FaultStatus { cfsr, hfsr, ..status };
    FaultRecord { kind: KIND_PANIC, pc, lr, xpsr, status, frame_sp: sp }
}

/// Record kinds (word 0): ASCII tags readable in a memory dump.
pub const KIND_HARDFAULT: u32 = u32::from_le_bytes(*b"HFLT");
pub const KIND_UNHANDLED_IRQ: u32 = u32::from_le_bytes(*b"IRQ?");
pub const KIND_PANIC: u32 = u32::from_le_bytes(*b"PANC");

/// The last crash as the console `CRASH?` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Crash {
    /// Word 0 is no kind tag: nothing was recorded since the power-on.
    None,
    /// The calls that led to the panic (`panic_calls`).
    Panic { calls: [u32; PANIC_CALLS] },
    /// `kind` = `HFLT` or `IRQ?`; `irq` = the interrupt number of an `IRQ?` record.
    Fault { kind: &'static str, pc: u32, lr: u32, cfsr: u32, irq: Option<i32> },
}

/// Reads the crash record.
pub fn crash_of(record: &FaultRecord) -> Crash {
    let FaultRecord { kind, pc, lr, xpsr, status: FaultStatus { cfsr, hfsr, .. }, .. } = *record;
    match kind {
        KIND_HARDFAULT => Crash::Fault { kind: "HFLT", pc, lr, cfsr, irq: None },
        KIND_UNHANDLED_IRQ => Crash::Fault { kind: "IRQ?", pc, lr, cfsr, irq: Some(xpsr as i32) },
        KIND_PANIC => Crash::Panic { calls: [pc, lr, xpsr, cfsr, hfsr] },
        _ => Crash::None,
    }
}

#[cfg(test)]
mod fault_record_tests {
    use super::*;

    const ST: FaultStatus =
        FaultStatus { cfsr: 0x82, hfsr: 0x4000_0000, icsr: 3, mmfar: 0x2000_0100 };

    /// The nine words of a record in memory order (`the_words_keep_their_place`).
    fn words(r: FaultRecord) -> [u32; 9] {
        let st = r.status;
        [r.kind, r.pc, r.lr, r.xpsr, st.cfsr, st.hfsr, st.icsr, st.mmfar, r.frame_sp]
    }

    fn record([kind, pc, lr, xpsr, cfsr, hfsr, icsr, mmfar, frame_sp]: [u32; 9]) -> FaultRecord {
        let status = FaultStatus { cfsr, hfsr, icsr, mmfar };
        FaultRecord { kind, pc, lr, xpsr, status, frame_sp }
    }

    #[test]
    fn the_words_keep_their_place() {
        use core::mem::{offset_of, size_of};
        let places = [
            offset_of!(FaultRecord, kind),
            offset_of!(FaultRecord, pc),
            offset_of!(FaultRecord, lr),
            offset_of!(FaultRecord, xpsr),
            offset_of!(FaultRecord, status.cfsr),
            offset_of!(FaultRecord, status.hfsr),
            offset_of!(FaultRecord, status.icsr),
            offset_of!(FaultRecord, status.mmfar),
            offset_of!(FaultRecord, frame_sp),
        ];
        assert_eq!(places, [0, 4, 8, 12, 16, 20, 24, 28, 32]);
        assert_eq!(size_of::<FaultRecord>(), 36);
    }

    #[test]
    fn frame_record_keeps_the_frame_when_stacked() {
        // CFSR 0x82 = DACCVIOL + MMARVALID: the frame was stacked, pc/lr/xpsr are the faulting
        // context.
        let r = words(frame_record(1, [0x0800_1234, 0x0800_2001, 0x6100_0000], 0x2000_05a0, ST));
        assert_eq!(
            r,
            [
                1,
                0x0800_1234,
                0x0800_2001,
                0x6100_0000,
                0x82,
                0x4000_0000,
                3,
                0x2000_0100,
                0x2000_05a0
            ]
        );
    }

    #[test]
    fn frame_record_zeroes_the_frame_on_mstkerr_and_stkerr() {
        // CFSR 0x92 = MMARVALID + MSTKERR + DACCVIOL.
        for cfsr in [0x92, 0x1000, 0x1092] {
            let st = FaultStatus { cfsr, ..ST };
            let r =
                words(frame_record(1, [0xdead_beef, 0xdead_beef, 0xdead_beef], 0x2000_05a8, st));
            assert_eq!(r[1..4], [0, 0, 0], "cfsr {cfsr:#x}");
            assert_eq!((r[4], r[7], r[8]), (cfsr, 0x2000_0100, 0x2000_05a8));
        }
    }

    #[test]
    fn frame_unstacked_bits() {
        assert!(!frame_unstacked(0x82));
        assert!(frame_unstacked(CFSR_MSTKERR));
        assert!(frame_unstacked(CFSR_STKERR));
    }

    #[test]
    fn plain_record_keeps_the_detail_even_with_a_stacking_error() {
        let st = FaultStatus { cfsr: 0x92, ..ST };
        let r = words(plain_record(2, 0xffff_ffff, 0x2000_1000, st));
        assert_eq!(r, [2, 0, 0, 0xffff_ffff, 0x92, 0x4000_0000, 3, 0x2000_0100, 0x2000_1000]);
    }

    /// Words from address 0x2000_1000 up; `read` panics outside them.
    fn calls(words: &[u32], frame: u32) -> [u32; PANIC_CALLS] {
        const LOW: u32 = 0x2000_1000;
        panic_calls(frame, LOW..LOW + 4 * words.len() as u32, |addr| {
            assert_eq!(addr % 4, 0);
            words[(addr.checked_sub(LOW).expect("below the stack") / 4) as usize]
        })
    }

    #[test]
    fn panic_calls_follow_the_frame_pointers() {
        // Handler frame at +4, then +0x10 and +0x18; the last saved pointer lies outside the stack.
        let stack =
            [9, 0x2000_1010, 0x0801_0001, 9, 0x2000_1018, 0x0802_0005, 0x4000_0000, 0x0803_0009];
        assert_eq!(calls(&stack, 0x2000_1004), [0x0802_0002, 0x0803_0006, 0, 0, 0]);
    }

    #[test]
    fn panic_calls_keep_the_innermost_ones_of_a_long_chain() {
        let stack: [u32; 40] = core::array::from_fn(|i| {
            if i % 2 == 0 {
                0x2000_1008 + 4 * i as u32
            } else {
                0x0800_0003 + 0x80 * (i as u32 - 1)
            }
        });
        assert_eq!(
            calls(&stack, 0x2000_1000),
            [0x0800_0100, 0x0800_0200, 0x0800_0300, 0x0800_0400, 0x0800_0500]
        );
    }

    #[test]
    fn panic_calls_read_only_the_stack() {
        // No frame at all: below, above, across the top, not aligned.
        for frame in [
            0,
            0x2000_0FFC,
            0x2000_1010,
            0x2000_100C,
            0x2000_1001,
            0x2000_1006,
            u32::MAX,
            0xFFFF_FFFC,
        ] {
            assert_eq!(calls(&[7; 4], frame), [0; PANIC_CALLS], "frame {frame:#x}");
        }
        // The last full frame at the top is read.
        assert_eq!(
            calls(&[0x2000_1008, 7, 0, 0x0800_0003], 0x2000_1000),
            [0x0800_0000, 0, 0, 0, 0]
        );
        // A frame that points at itself or downwards ends the walk.
        for next in [0x2000_1008, 0x2000_1000, 0x2000_100C] {
            assert_eq!(
                calls(&[0x2000_1008, 7, next, 0x0800_0003, 0, 0], 0x2000_1000),
                [0x0800_0000, 0, 0, 0, 0]
            );
        }
        // Any stack content and any frame: `calls` fails on a read outside.
        let mut x = 0x1234_5678u32;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        };
        for _ in 0..10_000 {
            let stack: [u32; 16] = core::array::from_fn(|_| 0x2000_0FF8 + next() % 0x50);
            calls(&stack, 0x2000_0FF8 + next() % 0x50);
        }
        assert_eq!(panic_calls(0, 0..0, |_| unreachable!()), [0; PANIC_CALLS]);
    }

    const CALLS: [u32; PANIC_CALLS] = [0x0801_0000, 0x0802_0000, 0x0803_0000, 0x0804_0000, 0];

    #[test]
    fn panic_record_holds_the_calls() {
        let r = words(panic_record(CALLS, 0x2000_1000, ST));
        assert_eq!(
            r,
            [
                KIND_PANIC,
                0x0801_0000,
                0x0802_0000,
                0x0803_0000,
                0x0804_0000,
                0,
                3,
                0x2000_0100,
                0x2000_1000
            ]
        );
    }

    #[test]
    fn crash_of_each_kind() {
        assert_eq!(crash_of(&panic_record(CALLS, 0, ST)), Crash::Panic { calls: CALLS });
        let h =
            frame_record(KIND_HARDFAULT, [0x0800_1234, 0x0800_2001, 0x6100_0000], 0x2000_05a0, ST);
        assert_eq!(
            crash_of(&h),
            Crash::Fault { kind: "HFLT", pc: 0x0800_1234, lr: 0x0800_2001, cfsr: 0x82, irq: None }
        );
        let i = plain_record(KIND_UNHANDLED_IRQ, -1i32 as u32, 0x2000_1000, ST);
        assert_eq!(
            crash_of(&i),
            Crash::Fault { kind: "IRQ?", pc: 0, lr: 0, cfsr: 0x82, irq: Some(-1) }
        );
    }

    #[test]
    fn crash_of_random_ram_is_none() {
        let mut x = 0x1234_5678u32;
        for _ in 0..1000 {
            let mut w = [0u32; 9];
            for v in &mut w {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                *v = x;
            }
            assert_eq!(crash_of(&record(w)), Crash::None);
        }
        assert_eq!(crash_of(&record([0; 9])), Crash::None);
    }
}
