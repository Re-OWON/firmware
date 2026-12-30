# fpga/restore - the restore image

A second, small FPGA image. It shows RESTORE MODE and FPGA IMAGE BROKEN on the LCD without the MCU. Its place is slot B
of the FPGA flash (from 0x100000); the FPGA loads it when the scope image in slot A is broken.

| what | where |
|---|---|
| code | this directory; a row per file in `fpga/README.md`, "Modules" |
| contract | `docs/developer/43-top.md`, "Restore image" |
| Verilog | `(cd fpga && "$AMARANTH_PY" -m restore.emit build/restore)` |
| bench | `bash fpga/restore/verify/restore/verify.sh`; what it checks: `fpga/restore/verify/restore/README.md` |
| place and route | `HDS_IMAGE=restore HDS_BUILD=<hex> bash fpga/common/flow/pnr.sh` |
| built file | `toolchain/flash/hds307s-fpga-restore.bin` |
| pin (sha256 of the built file) | `toolchain/flash/hds307s-fpga-restore.pin`; the release takes no other file |
| slot B, the jump record, who writes them | `docs/developer/18-fpga-multiboot.md` |

This package imports `common`, never `scope`.
