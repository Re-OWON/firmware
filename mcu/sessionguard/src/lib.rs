//! The stale-mount rule of the scope's USB drive: the host's cache of the FAT and the root directory
//! is stale once the firmware wrote metadata behind it, and no host read can say that the cache was
//! dropped (a probe of the whole disk reads the same blocks as a mount). `session`: a host has the
//! drive open. `stale`: the firmware wrote metadata (below the data start) in a session; every host
//! WRITE is then refused. Only `clear` ends both: power-up, PREVENT ALLOW with prevent = 0, a
//! replugged cable (a Suspend that a bus reset ends).
//! A read, a bus reset alone and a Suspend that the host resumes (it slept, its mount lives on)
//! clear nothing.
#![no_std]
#![forbid(unsafe_code)]

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionGuard {
    session: bool,
    stale: bool,
}

impl SessionGuard {
    pub const fn new() -> Self {
        SessionGuard { session: false, stale: false }
    }

    /// A host READ or WRITE command begins.
    pub fn host_io(&mut self) {
        self.session = true;
    }

    /// The firmware wrote a block below the data start (FAT, root directory, journal; not file data).
    pub fn fw_meta_write(&mut self) {
        if self.session {
            self.stale = true;
        }
    }

    /// ALLOW (prevent = 0) or a replug: the host's next access starts from a new mount.
    pub fn clear(&mut self) {
        *self = SessionGuard::new();
    }

    /// A host WRITE may go on (false = refuse it, whatever block it is).
    pub fn write_allowed(&self) -> bool {
        !self.stale
    }

    pub fn session(&self) -> bool {
        self.session
    }

    pub fn stale(&self) -> bool {
        self.stale
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Blocks the host reads at mount and in a probe (0 MBR, 63 boot sector, 64 FAT, 65-68 root): a read changes nothing.
    fn host_reads(g: &mut SessionGuard) {
        for _block in [0u32, 63, 64, 65, 66, 67, 68] {
            g.host_io();
        }
    }

    #[test]
    fn a_read_fw_meta_write_then_host_write_is_refused() {
        let mut g = SessionGuard::new();
        g.host_io();
        g.fw_meta_write();
        assert!(!g.write_allowed());
    }

    #[test]
    fn further_reads_of_every_metadata_block_never_clear() {
        let mut g = SessionGuard::new();
        g.host_io();
        g.fw_meta_write();
        host_reads(&mut g);
        assert!(!g.write_allowed());
        assert!(g.session() && g.stale());
    }

    #[test]
    fn clear_then_host_write_passes() {
        let mut g = SessionGuard::new();
        g.host_io();
        g.fw_meta_write();
        g.clear();
        assert!(g.write_allowed());
        assert!(!g.session() && !g.stale());
        // the next mount reads, the firmware saves again behind it: stale again
        host_reads(&mut g);
        g.fw_meta_write();
        assert!(!g.write_allowed());
    }

    #[test]
    fn fw_write_without_a_session_then_host_read_and_write_pass() {
        let mut g = SessionGuard::new();
        g.fw_meta_write(); // saved while unplugged / before the host touched the drive
        host_reads(&mut g);
        assert!(g.write_allowed());
        assert!(!g.stale());
    }

    #[test]
    fn nothing_but_clear_changes_the_flags() {
        // The type has no bus-reset input: the flags after any number of reads and metadata writes are what the rule says, and a
        // second fw write or read does not undo the first (the bus reset itself is `drivers::msc::Disk::abort`, tested in fw/src/msc_tests.rs).
        let mut g = SessionGuard::new();
        g.host_io();
        g.fw_meta_write();
        let before = g;
        g.host_io();
        g.fw_meta_write();
        assert_eq!(g, before);
    }
}
