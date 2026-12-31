//! The crash record: what the fw fault handlers (fw fault.rs) store in RAM across a reset and the
//! console `CRASH?` decodes. Pure logic (host tests inline in `fault_record_tests`).

use core::ops::Range;

/// The crash record (fw `FAULT_RECORD`). It lies in RAM across a reset and a debugger reads it over
/// SWD as nine words, so the order of the words is fixed.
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
/// CFSR MMFSR bit MSTKERR: the exception entry could not stack the frame (MPU, e.g. into the stack
/// guard).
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
/// are then not the faulting context but whatever the RAM held before.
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
/// `sp` = the stack pointer at the crash.
pub fn plain_record(kind: u32, detail: u32, sp: u32, status: FaultStatus) -> FaultRecord {
    FaultRecord { kind, pc: 0, lr: 0, xpsr: detail, status, frame_sp: sp }
}

/// What the exception entry stacked, and where.
#[derive(Clone, Copy, Debug)]
pub struct FaultFrame {
    /// Address of the first stacked word.
    pub address: u32,
    pub pc: u32,
    pub lr: u32,
    pub xpsr: u32,
    /// The entry left room for the float registers above the eight words.
    pub float_room: bool,
}

impl FaultFrame {
    /// Address of the first word above the frame: the stack of the function that faulted.
    fn end(&self) -> u32 {
        const XPSR_ALIGNED: u32 = 1 << 9; // the entry skipped one word to align the frame to 8 B
        let floats = if self.float_room { 18 * 4 } else { 0 };
        let skipped = if self.xpsr & XPSR_ALIGNED != 0 { 4 } else { 0 };
        self.address + 8 * 4 + floats + skipped
    }
}

/// The instruction a panic ends in: `udf #254`, the trap of the compiler.
const PANIC_TRAP: u16 = 0xDEFE;

/// Calls a panic record keeps.
pub const PANIC_CALLS: usize = 5;

/// Record of a HardFault: `panic_record` when the instruction at the stacked pc is `PANIC_TRAP`,
/// else `frame_record`. `stack_top` = end of the stack, `code` = the addresses of the image; `read`
/// gives a word and is asked only for aligned addresses inside `code` and from the frame to
/// `stack_top`.
pub fn fault_record(
    frame: FaultFrame,
    status: FaultStatus,
    stack_top: u32,
    code: Range<u32>,
    read: impl Fn(u32) -> u32,
) -> FaultRecord {
    let FaultFrame { address, pc, lr, xpsr, .. } = frame;
    let instruction = |addr: u32| (read(addr & !3) >> (8 * (addr & 2))) as u16;
    let panicked = !frame_unstacked(status.cfsr)
        && pc % 2 == 0
        && code.contains(&pc)
        && instruction(pc) == PANIC_TRAP;
    if !panicked {
        return frame_record(KIND_HARDFAULT, [pc, lr, xpsr], address, status);
    }
    let words = (frame.end()..stack_top).step_by(4).map(&read);
    let calls = panic_calls(pc, core::iter::once(lr).chain(words), code, instruction);
    panic_record(calls, address, status)
}

/// The trap at `pc`, then the calls that led to it as far as `words` (the link register, then the
/// stack upwards) name them; 0 = none left.
///
/// A word is taken for a return address when it is odd, lies in `code` and follows a call
/// instruction. So a return address that an earlier call left in the link register or in a part of
/// the stack nobody wrote since is kept too, in the place of a true one. It shows: the function
/// that its call enters is not the one that holds the entry before it.
///
/// A call is kept as its return address - 3 (the Thumb bit off, back into the call instruction):
/// the return address itself may already belong to the next line or function.
fn panic_calls(
    pc: u32,
    words: impl Iterator<Item = u32>,
    code: Range<u32>,
    instruction: impl Fn(u32) -> u16,
) -> [u32; PANIC_CALLS] {
    let follows_call = |word: &u32| {
        let next = word.wrapping_sub(1);
        if word % 2 == 0 || !code.contains(&next) || next - code.start < 4 {
            return false;
        }
        let (first, last) = (instruction(next - 4), instruction(next - 2));
        let direct = first & 0xF800 == 0xF000 && last & 0xD000 == 0xD000; // BL
        direct || last & 0xFF87 == 0x4780 // BLX register
    };
    let mut calls = [0; PANIC_CALLS];
    let found = words.filter(follows_call).map(|word| word - 3);
    for (call, place) in calls.iter_mut().zip(core::iter::once(pc).chain(found)) {
        *call = place;
    }
    calls
}

/// Record of a panic: `calls` (`panic_calls`) in the words pc, lr, xpsr, CFSR and HFSR; `sp` = the
/// address of the frame.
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
    /// Word 0 is no kind tag: nothing is recorded since the power-on.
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
        // CFSR 0x82 = DACCVIOL + MMARVALID: the frame is stacked, pc/lr/xpsr are the faulting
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

    #[test]
    fn a_panic_names_the_trap_and_the_calls_on_the_stack() {
        const CODE: u32 = 0x0800_6000;
        const FRAME: u32 = 0x2000_1000;
        // Halfwords of the image: a trap, BL at +4, BLX r3 at +10, no call before +16.
        let code = [0xDEFE, 0xBF00, 0xF000, 0xF801, 0xBF00, 0x4798, 0xBF00, 0xBF00];
        let (direct, indirect, no_call) = (CODE + 9, CODE + 13, CODE + 15);
        // Above the 8 words: the float room and the skipped word hold old return addresses.
        let mut stack = [direct; 8 + 18 + 1 + 8];
        let float = 0x3F80_0000;
        let live = [float, no_call, direct - 1, direct, CODE + 1, CODE + 17, indirect, FRAME + 1];
        stack[27..].copy_from_slice(&live);
        let record = |pc, cfsr| {
            let frame =
                FaultFrame { address: FRAME, pc, lr: 0, xpsr: 0x6100_0200, float_room: true };
            let top = FRAME + 4 * stack.len() as u32;
            let status = FaultStatus { cfsr, ..ST };
            fault_record(frame, status, top, CODE..CODE + 16, |addr| {
                assert_eq!(addr % 4, 0);
                if addr < FRAME {
                    let at = ((addr - CODE) / 2) as usize;
                    code[at] | code[at + 1] << 16
                } else {
                    stack[((addr - FRAME) / 4) as usize]
                }
            })
        };
        let calls = [CODE, direct - 3, indirect - 3, 0, 0];
        assert_eq!(crash_of(&record(CODE, 1 << 16)), Crash::Panic { calls });
        // Another instruction, a pc outside the image and an unstacked frame stay faults.
        for (pc, cfsr) in [(CODE + 2, 0x82), (0x2000_0000, 0x82), (CODE, CFSR_MSTKERR)] {
            let crash = crash_of(&record(pc, cfsr));
            assert!(matches!(crash, Crash::Fault { kind: "HFLT", .. }), "{crash:?}");
        }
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
