//! The stale-mount rule's state of the USB drive.

/// What the last `Disk::bus_state` saw of a USB Suspend.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum BusPhase {
    /// No Suspend, or one that is over.
    #[default]
    Running,
    Suspended,
    /// Configured in the call right after Suspended: the PC goes on with its mount, or the wake-up
    /// is the start of a bus reset that the next poll reports.
    Woken,
}

/// The stale-mount rule's state and the counters of `STAT?`.
#[derive(Default)]
pub struct Mount {
    pub(super) guard: fat::SessionGuard,
    /// PC WRITE commands refused because the mount is stale.
    pub refused: u32,
    pub(super) bus: BusPhase,
    /// Drive address where the mounted volume's data area starts (BPB), 0 = not read yet.
    pub(super) data_start: u32,
}

impl Mount {
    #[inline]
    pub fn session(&self) -> bool {
        self.guard.session()
    }
    #[inline]
    pub fn stale(&self) -> bool {
        self.guard.stale()
    }
}
