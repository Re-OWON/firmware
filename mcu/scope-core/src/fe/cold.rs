//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl Cal {
    /// Parse the internal-flash master record (MASTER_ADDR, MASTER_LEN bytes); None as `parse`:
    /// an erased or damaged record is refused (the start then does not run, `Outcome::NoCal`).
    #[cfg_attr(target_os = "none", optimize(size))] // flash-600: boot only
    pub fn parse_master(rec: &[u8], gain_cell: GainCell) -> Option<Cal> {
        Cal::parse_shifted(rec, MASTER_SHIFT, gain_cell)
    }
}
