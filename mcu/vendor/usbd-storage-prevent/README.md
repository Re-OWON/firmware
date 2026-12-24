# usbd-storage-prevent

Copy of crates.io `usbd-storage` 4.0.0 (MIT, apohrebniak) for `hds307s-fw` only (MSC-STALE-FAT, review 2026-12-24 E4).
The bootloader (`mcu/boot`) stays on crates.io `usbd-storage` 4.0.0, so its image does not change.

Differences to upstream (diff `src/subclass/scsi.rs`, `src/transport/bbb.rs`):
- `ScsiCommand::PreventAllowRemoval { prevent: bool }` (opcode 0x1E, `prevent` = CDB byte 4 bit 0). Upstream passes the opcode
  as `Unknown { cmd }` and drops the CDB, so the firmware cannot tell PREVENT (host opened the disk) from ALLOW (host closed it).
- A WRITE that fails before its last data packet: the status goes out in the same poll that reads that packet
  (`handle_data_transfer_from_host_ending`). Upstream sends it on the next poll, but usb-device polls a class only on a bus event
  and the host is silent until it has the status: it hangs until its command timeout (WRITE-REFUSE-HANG; tests:
  `mcu/fw/src/msc_refused_tests.rs`).
- Dropped from the copy: defmt feature, the crate's own tests.

Library name stays `usbd_storage`; the firmware depends on it as `usbd-storage = { package = "usbd-storage-prevent", .. }`.
