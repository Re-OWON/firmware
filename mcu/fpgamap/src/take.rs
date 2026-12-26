//! The bus sequences of `scope_core::take` (the model and the pure parts are there; re-exported
//! here).
use scope_core::take::*;

use crate::{Bus, regs};
use scope_core::setup::Partial;
use scope_core::window::{Place, TakenRecord, Window};

/// The written part of the READY take of `acq` (`roll` = `Acq::roll` of its setup; `Partial::of`):
/// rows 0x5A, 0x5C and 0x5D, which hold their value from READY to the next take. A record that is
/// always whole reads nothing.
pub fn read_part<B: Bus>(bus: &mut B, acq: &scope_core::acq::Acq, roll: bool) -> Partial {
    Partial::of(acq, roll, || {
        let reference = bus.read_raw(regs::addr::TAKE_REF);
        TakenRecord {
            len: bus.read_row(regs::TAKE_LEN),
            start: bus.read_row(regs::TAKE_START),
            reference: reference & !regs::take_ref::TAKE_TRIGGERED,
            triggered: reference & regs::take_ref::TAKE_TRIGGERED != 0,
        }
    })
}

/// `read_part` of a take whose window `win` was placed `at`. A window counts from the trigger, but
/// a deep record that was stopped before its trigger has none: then the window is placed again,
/// from the end of the record, and None is returned: wait for READY once more. `at` keeps the place
/// for the later windows on the same record.
pub fn placed_part<B: Bus>(
    bus: &mut B,
    acq: &scope_core::acq::Acq,
    roll: bool,
    win: &Window,
    at: &mut Place,
    claim: &mut scope_core::readout::Claim<'_>,
) -> Option<Partial> {
    let part = read_part(bus, acq, roll);
    let place = Place::of(acq, roll || part.untriggered());
    if place == *at {
        return Some(part);
    }
    *at = place;
    crate::window::write(bus, win, place);
    crate::window::rewindow(bus, claim);
    None
}

/// The bus writes of a plan step; the fw take runs exactly these (pops, waits and compute only
/// read): Take = its window placed `at` + CMD_TAKE (first read) / CMD_REWINDOW (later reads),
/// Release = CMD_RELEASE. Never CMD_ARM: the recorder re-arms itself, ARM only in start::start /
/// resume (roll review).
pub fn write_step<B: Bus>(
    step: Step,
    bus: &mut B,
    at: Place,
    claim: &mut scope_core::readout::Claim<'_>,
) {
    match step {
        Step::Take { window, rewindow, .. } => {
            crate::window::write(bus, &window, at);
            if rewindow {
                crate::window::rewindow(bus, claim);
            } else {
                crate::window::take(bus, claim);
            }
        }
        Step::Release => crate::window::release(bus, claim),
        Step::WaitReady
        | Step::Pop { .. }
        | Step::Replay { .. }
        | Step::Compute { .. }
        | Step::Done => {}
    }
}
