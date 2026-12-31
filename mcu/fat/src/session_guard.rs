//! The stale-mount rule of the scope's USB drive.

/// Two flags. `session`: a host has the drive open. `stale`: in a session the firmware wrote
/// metadata (below the data start), so the host's cache of the FAT and the root directory is stale,
/// or it saved over a file in that file's own clusters, which the host may have given to another
/// file in its cache. No host read shows that the cache is gone (a probe reads the same blocks as
/// a mount): every host WRITE is then refused, else the next one puts the stale FAT back and a
/// file is gone. The rows of a running log are neither: the host may write on.
/// Only `clear` ends both; a read, a bus reset alone and a Suspend that the host resumes without a
/// reset (it slept, its mount lives on) clear nothing.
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

    /// The firmware wrote a block below the data start (FAT, root directory, journal) or a block of
    /// a file it saves over.
    pub fn fw_write(&mut self) {
        if self.session {
            self.stale = true;
        }
    }

    /// Power-up, PREVENT ALLOW with prevent = 0 (the unmount) or a replugged cable (a Suspend that
    /// a bus reset ends): the host's next access starts from a new mount.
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

    /// The host reads of a mount and a probe (7 commands): `host_io` takes no block number,
    /// a read changes nothing.
    fn host_reads(g: &mut SessionGuard) {
        for _command in 0..7 {
            g.host_io();
        }
    }

    #[test]
    fn a_read_fw_write_then_host_write_is_refused() {
        let mut g = SessionGuard::new();
        g.host_io();
        g.fw_write();
        assert!(!g.write_allowed());
    }

    #[test]
    fn further_host_reads_never_clear() {
        let mut g = SessionGuard::new();
        g.host_io();
        g.fw_write();
        host_reads(&mut g);
        assert!(!g.write_allowed());
        assert!(g.session() && g.stale());
    }

    #[test]
    fn clear_then_host_write_passes() {
        let mut g = SessionGuard::new();
        g.host_io();
        g.fw_write();
        g.clear();
        assert!(g.write_allowed());
        assert!(!g.session() && !g.stale());
        // the next mount reads, the firmware saves again behind it: stale again
        host_reads(&mut g);
        g.fw_write();
        assert!(!g.write_allowed());
    }

    #[test]
    fn fw_write_without_a_session_then_host_read_and_write_pass() {
        let mut g = SessionGuard::new();
        g.fw_write(); // saved while unplugged / before the host touched the drive
        g.fw_write();
        assert!(!g.session() && !g.stale());
        host_reads(&mut g);
        assert!(g.write_allowed());
        assert!(!g.stale());
    }

    #[test]
    fn a_second_read_and_fw_write_change_nothing() {
        let mut g = SessionGuard::new();
        g.host_io();
        g.fw_write();
        let before = g;
        g.host_io();
        g.fw_write();
        assert_eq!(g, before);
    }
}
