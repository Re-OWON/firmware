//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// At start, after `fat::recover`: a log that a power cut (or a PC's change of the drive) left at
/// its full length is cut to its text (`rows_end`). Known by its name, a length of whole blocks and
/// the header. A file without a 0xFF, and one the drive cannot change, stays as it is.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // once at boot
pub fn recover<D: fat::Disk>(disk: &mut D, buf: &mut fat::Sector) {
    let Ok(volume) = fat::Volume::mount(disk) else { return };
    for name in &LOG_FILE_NAMES {
        let Ok(Some(entry)) = volume.lookup(disk, name) else { continue };
        if !entry.is_plain() || !entry.size.is_multiple_of(SECTOR) {
            continue;
        }
        if let Some(end) = rows_end(disk, buf, &volume, &entry) {
            // an error: the next start tries again
            let _ = volume.shrink_file(disk, buf, "", &entry, end);
        }
    }
}
