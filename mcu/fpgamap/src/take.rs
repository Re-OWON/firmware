//! The bus sequences of `scope_core::take` (the model and the pure parts are there; re-exported here).
pub use scope_core::take::*;

use crate::WriteRegs;
pub use scope_core::start::{Partial, TakeReg};

/// The written part of the READY take of `acq` (`roll` = `Acq::roll` of its setup; `Partial::of`): a roll record
/// reads TAKE_LEN (0x5A), a non-roll deep record TAKE_LEN then TAKE_SHORT (0x5C), every other record nothing. Read
/// once per take, before the release (the shadow run at its display take's READY, the screen read-out, the CSV saves).
pub fn read_part<B: crate::Bus>(bus: &mut B, acq: &crate::acq::Acq, roll: bool) -> Partial {
    Partial::of(acq, roll, |reg| {
        bus.read_row(match reg {
            TakeReg::Len => crate::regs::TAKE_LEN,
            TakeReg::Short => crate::regs::TAKE_SHORT,
        })
    })
}
/// The bus writes of a plan step; the fw shadow runs exactly these (pops, waits and compute only read): Take = its
/// window (if any) + CMD_TAKE (first read) / CMD_REWINDOW (later reads), Release = CMD_RELEASE, Restore = the display
/// window when `restore` (same setup).
/// Never CMD_ARM: the recorder re-arms itself, ARM only in start::start / resume (roll review).
pub fn write_step<B: crate::Bus>(step: Step, bus: &mut B, restore: bool, claim: &mut crate::readout::Claim<'_>) {
    match step {
        Step::Take { window, rewindow, .. } => {
            if let Some(w) = window {
                w.write(bus);
            }
            if rewindow {
                crate::window::rewindow(bus);
            } else {
                crate::window::take(bus, claim);
            }
        }
        Step::Release => crate::window::release(bus),
        Step::Restore(w) if restore => crate::window::write_own(bus, &w),
        _ => {}
    }
}
