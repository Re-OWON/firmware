# usbmsc

USB Mass Storage class for `usb-device`: SCSI commands over the Bulk-Only Transport. It is the drive of
`hds307s-fw` and of the `mcu/usbd` tests.

Derived from usbd-storage 4.0.0 (MIT, Andrii Pohrebniak, https://github.com/apohrebniak/usbd-storage; the licence text is
in `LICENSE`) and kept as our own crate: no crate takes crates.io `usbd-storage`. The library name is `usbmsc`; the
crates depend on it as `usbmsc = { path = "../usbmsc", features = ["scsi", "bbb"] }`.

## Modules (`src/lib.rs`)

| Module | Holds |
|---|---|
| `subclass` | the subclass layer: `Command`, the class-request test, and `subclass::scsi` (`Scsi`, `ScsiCommand`, the CDB parser) |
| `transport` | the `Transport` trait, `TransportError`, `CommandStatus`, and `transport::bbb` (`BulkOnly`: the Bulk-Only state machine) |
| `buffer` (crate-private) | the byte ring that holds the CBW and the data packets of the Bulk-Only transport |

`CLASS_MASS_STORAGE` (0x08) is the class code. The Cargo features `scsi` (the SCSI subclass) and `bbb` (the Bulk-Only
Transport) switch the two layers on; every user of the crate enables both.

## Changes to usbd-storage 4.0.0

Behaviour (diff of `src/subclass/scsi.rs`, `src/subclass.rs`, `src/transport/bbb.rs`, `src/buffer.rs`):
- `ScsiCommand::PreventAllowRemoval { prevent: bool }` (opcode 0x1E, `prevent` = CDB byte 4 bit 0). Upstream passes the opcode as
  `Unknown { cmd }` and drops the CDB, so the firmware cannot tell PREVENT (host opened the disk) from ALLOW (host closed it).
- READ CAPACITY(16): opcode 0x9E carries many commands; the parser takes it as `ReadCapacity16` only when the service action
  (byte 1, bits 0..4) is 0x10. Any other action is `Unknown`.
- A WRITE that fails before its last data packet: the status goes out in the same poll that reads that packet
  (`handle_data_transfer_from_host_ending`). Upstream sends it on the next poll, but usb-device polls a class only on a bus event
  and the host is silent until it has the status: it hangs until its command timeout. Tests: `mcu/fw/src/msc_refused_tests.rs`.
- `BulkOnly::takes_host_data` and `host_data_complete` (also on `Command`): the host has sent all data it announced. A WRITE
  that announces less data than its blocks need ends with an error instead of waiting for the rest (`mcu/usb-disk/src/cold.rs`,
  `write_phase`).
- A CBW is one transfer of exactly 31 bytes (spec 6.2.1). Upstream checks per packet, so 31 CBW bytes followed by more bytes in
  the same transfer, or a CBW split over two short transfers, were taken as valid. Both are invalid now.
- `Buffer::shift` moves the unread bytes in steps between separate ranges. No reason is left for it: the app, the one
  image with this crate, links `memmove` anyway, so upstream's `copy_within` would do.
- A failed control reply (GET MAX LUN) and an error of `Scsi::poll` are ignored (`let _ =`), not logged.

Build only (no change of behaviour):
- Deleted, because no build compiled it: the UFI subclass, the `ufi` and `extended_addressing` features (READ_16 / WRITE_16), the
  `defmt` feature, the logging macros and `fmt.rs`. The other parse arms, the layers and the API stay.
- `assert_matches!` is `debug_assert!(matches!(..))`; `allow(dead_code)` is `expect(dead_code, reason = ..)` under the features
  that do not use the item.

## Tests

Upstream's tests stay: 20 of `transport/bbb.rs` (22 now), 4 of `subclass/scsi.rs` (5 now: one for the READ CAPACITY(16)
service action) and 6 of `buffer.rs` (7 now). Ours: the two CBW-length tests in `bbb.rs`, the service-action test, one test for
`shift`, and extra assertions in the Bulk-Only data-phase tests (`host_data_complete`, the bytes read).
`cargo test -p usbmsc --target x86_64-unknown-linux-gnu --features scsi,bbb` runs them (and `cargo test --workspace`).
