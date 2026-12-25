//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// A clean phase scan (boot without a stored phase, Self-cal, PHASE SCAN, a Glitch check) is stored
/// for its configuration key (image id + build + image kind; debounced save; written only when
/// changed).
#[inline(never)]
pub(super) fn tasks_store_phase(
    acq: &mut AcqState,
    files: &mut FileState,
    scanned: settings::CapPhase,
    ms: u32,
) {
    let stored = Some(scanned);
    if files.saver.saved.phase != stored {
        files.saver.update(ms, |s| s.phase = stored);
    }
    acq.acquire.set_stored_phase(stored);
}

/// A due restart (console REBOOT, System > Unsafe drive): every file is ended before the reset
/// (`FileState::flush_now`).
#[inline(never)]
pub(super) fn tasks_reboot(
    hw: &Hw,
    disk: &mut msc::Disk<'static>,
    files: &mut FileState,
    rescue: bool,
) {
    let mut kick = hw.time().kick();
    // the reset follows: no end of a log to tell
    let _ = files.flush_now(&mut hw.store().drive(&mut kick, disk));
    crate::usb::reboot(&hw.gpiob, &mut kick, rescue);
}
