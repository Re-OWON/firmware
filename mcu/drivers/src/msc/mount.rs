//! The stale-mount rule's state of the USB drive (app only, `table-guard`).

/// The stale-mount rule's state and the counters of `STAT?` (app only, like the TABLE.BIN guard:
/// the bootloader's rescue drive has no firmware save that could go stale).
#[derive(Default)]
pub struct Mount {
    pub(super) guard: sessionguard::SessionGuard,
    /// PREVENT ALLOW MEDIUM REMOVAL commands with prevent = 1 / 0 seen, USB Suspend entries.
    pub prevent: u32,
    pub allow: u32,
    pub suspend: u32,
    /// PC WRITE commands refused because the mount is stale.
    pub refused: u32,
    /// SCSI opcode of the command that took the last one-shot UNIT ATTENTION (0 = none yet).
    pub ua_opcode: u8,
    /// The bus was in Suspend at the last `bus_state` (edge detection).
    pub(super) suspended: bool,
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
