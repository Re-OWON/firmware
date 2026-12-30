//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// The guard of SYSTEM/TABLE.BIN against the PC's writes (usb_disk::Disk). SYSTEM/TABLE.BIN and the
/// data start are looked up before the next command after a bus that was not Configured
/// (`configured` false: the drive attaches anew), after the PC closed the disk (ALLOW) and once at
/// boot, before the pull-up (`Disk::new` starts due). No file = no guard; the unsafe drive has none
/// either, and the flash is not read for it (`Disk::serve_unprotected`). The latch of a refusal is
/// not cleared here: a bus reset is not the end of the PC's session (usb_disk::Disk::stopped). The
/// app's own saves go through `Drive::write_sector`, never through the guard.
#[inline(never)] // cold; the guard's buffers must not lie on the caller's frame
pub fn table_guard_session(
    configured: bool,
    flash: Option<&SpiFlash>,
    port: &PortA,
    kick: &mut dyn FnMut(),
    disk: &mut usb_disk::Disk<'_>,
) {
    if !configured {
        disk.unplugged();
    } else if disk.is_unprotected() {
        disk.arm_table_guard(None);
    } else if disk.replug_due() {
        disk.arm_table_guard(fat::TableGuard::find(&mut Drive::boot(flash, port, kick)));
        // the data start of the volume the host now sees (BPB): below it a firmware write is
        // metadata (stale-mount rule)
        disk.set_data_start(
            fat::Volume::mount(&mut Drive::boot(flash, port, kick)).map_or(u32::MAX, |v| v.data),
        );
    }
}

/// Writes SYSTEM/TABLE.BIN if it is missing or differs (`settings::table::keep`) and reports the
/// changed drive to the PC. Returns what the drive then holds; an error = the drive was not free,
/// nothing done. The guard is looked up and armed again before the next command of the PC. A
/// refusal latch stays set (it ends with the PC's session: ALLOW or a replug), the new guard takes
/// effect after it.
#[inline(never)] // cold; the drive walk must not lie on the caller's frame
pub fn restore_table(
    flash: Option<&SpiFlash>,
    port: &PortA,
    kick: &mut dyn FnMut(),
    disk: &mut usb_disk::Disk<'_>,
    calibration: &[u8; settings::calib::LEN],
) -> Result<settings::table::State, NotLent> {
    let state = Drive::new(flash, port, kick, disk).lend(|d, buf| {
        d.table_open = true; // the drive ends with this statement
        settings::table::keep(d, buf, calibration, fpgamap::adc_side::GAIN_CELL, true)
    });
    // `lend` did not run (no drive, or a transfer holds it): nothing was written, so the PC's disk
    // stays as it was (else its next command fails)
    if state.is_ok() {
        disk.medium_changed();
        disk.unplugged();
    }
    state
}

#[cfg(test)]
mod restore_refused_tests;
