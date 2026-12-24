# usbd-storage-prevent

Copy of crates.io `usbd-storage` 4.0.0 (MIT, apohrebniak) for `hds307s-fw` only (MSC-STALE-FAT, review 2026-12-24 E4).
The bootloader (`mcu/boot`) stays on crates.io `usbd-storage` 4.0.0, so its image does not change.

Difference to upstream (diff `src/subclass/scsi.rs` only):
- `ScsiCommand::PreventAllowRemoval { prevent: bool }` (opcode 0x1E, `prevent` = CDB byte 4 bit 0). Upstream passes the opcode
  as `Unknown { cmd }` and drops the CDB, so the firmware cannot tell PREVENT (host opened the disk) from ALLOW (host closed it).
- Dropped from the copy: defmt feature, the crate's own tests.

Library name stays `usbd_storage`; the firmware depends on it as `usbd-storage = { package = "usbd-storage-prevent", .. }`.
