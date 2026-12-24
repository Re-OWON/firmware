# usbmsc

USB Mass Storage class for `usb-device`: SCSI over Bulk-Only Transport. The drive of `hds307s-fw`, of the bootloader's rescue
(`mcu/boot`) and of the `mcu/usbd` tests. Derived from usbd-storage 4.0.0 (MIT, Andrii Pohrebniak, https://github.com/apohrebniak/usbd-storage;
the licence text is in `LICENSE`), kept as our own crate: no crate takes crates.io `usbd-storage`.

Changes to usbd-storage 4.0.0 (diff `src/subclass/scsi.rs`, `src/transport/bbb.rs`):
- `ScsiCommand::PreventAllowRemoval { prevent: bool }` (opcode 0x1E, `prevent` = CDB byte 4 bit 0). Upstream passes the opcode
  as `Unknown { cmd }` and drops the CDB, so the firmware cannot tell PREVENT (host opened the disk) from ALLOW (host closed it).
- A WRITE that fails before its last data packet: the status goes out in the same poll that reads that packet
  (`handle_data_transfer_from_host_ending`). Upstream sends it on the next poll, but usb-device polls a class only on a bus event
  and the host is silent until it has the status: it hangs until its command timeout (WRITE-REFUSE-HANG; tests:
  `mcu/fw/src/msc_refused_tests.rs`; the rescue's class: `mcu/boot/src/tests_rescue_usb.rs`).
- `host_data_complete`: the PC has sent all data it announced. A WRITE that announces less data than its blocks need ends with
  an error instead of waiting for the rest (`mcu/drivers/src/msc.rs` `write_phase`).
- Deleted, because no build compiled it: the UFI subclass, the `ufi` and `extended_addressing` features (READ_16 / WRITE_16), the
  `defmt` feature and the logging macros (`fmt.rs`; they expanded to nothing). The parse arms, the layers and the API are unchanged.

The 20 protocol tests of `transport/bbb.rs`, the tests of `subclass/scsi.rs` and of `buffer.rs` are upstream's and run with
`cargo test -p usbmsc --target x86_64-unknown-linux-gnu --features scsi,bbb` (and in `cargo test --workspace`).

Library name `usbmsc`; the crates depend on it as `usbmsc = { path = "../usbmsc", features = ["scsi", "bbb"] }`.
