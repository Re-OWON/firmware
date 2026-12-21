//! Reset cause of the app start (recovery review, process/reviews/2026-12-12-bundle-recovery-fable.md): the GD32F303
//! RCU_RSTSCK flags, decoded to the suffix of the console `UP?` reply (`UP ms <n> reset <cause>`).

use core::fmt::{self, Write};

/// RCU_RSTSCK flag bits (GD32F30x user manual; the device PAC's RSTSCK register), in the order they are printed.
pub const FLAGS: [(u32, &str); 6] = [
    (1 << 27, "por"),   // PORRSTF: power-on / power-down (brown-out) reset
    (1 << 26, "pin"),   // EPRSTF: external NRST pin
    (1 << 28, "sw"),    // SWRSTF: software reset (SYSRESETREQ)
    (1 << 29, "fwdgt"), // FWDGTRSTF: free watchdog
    (1 << 30, "wwdgt"), // WWDGTRSTF: window watchdog
    (1 << 31, "lp"),    // LPRSTF: low-power (deep-sleep / standby entry) reset
];

/// `por+pin` style list of the set flags, `-` when none is set (e.g. the bootloader cleared them).
// Cold (console UP? only): own section, out of the fast-flash hot zone (fw memory.x).
#[inline(never)]
pub fn write_cause(out: &mut impl Write, rstsck: u32) -> fmt::Result {
    let mut first = true;
    for (bit, name) in FLAGS {
        if rstsck & bit != 0 {
            if !first {
                out.write_char('+')?;
            }
            out.write_str(name)?;
            first = false;
        }
    }
    if first {
        out.write_char('-')?;
    }
    Ok(())
}
