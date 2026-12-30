# fpga/restore - the restore image

A second, small FPGA image. It shows RESTORE MODE and FPGA IMAGE BROKEN on the LCD without the MCU. Its place is slot B
of the FPGA flash (from 0x100000); the FPGA loads it when the scope image in slot A is broken.

| what | where |
|---|---|
| code | this directory; a row per file in `fpga/README.md`, "Modules" |
| contract | `docs/developer/43-top.md`, "Restore image" |
| Verilog | `(cd fpga && "$AMARANTH_PY" -m restore.emit build/restore)` |
| board | `HDS_BOARD=<board>` for the emit, the bench and place and route; default `hds307s` |
| bench | `bash fpga/restore/verify/restore/verify.sh`; what it checks: `fpga/restore/verify/restore/README.md` |
| place and route | `HDS_IMAGE=restore HDS_BUILD=<hex> bash fpga/common/flow/pnr.sh` |
| built files | `toolchain/flash/<board>-fpga-restore.bin`, for `hds307s`, `hds2102_ls` and `hds2202_ls` |
| pin of each | the `.pin` beside it: the sha256 of the built file, and `no scope run` behind it while the image has not run on a scope. The release takes no other file |
| pad record, `hds2102_ls` and `hds2202_ls` only | the `.pads` beside it; see "Pad records" |
| slot B, the jump record, who writes them | `docs/developer/18-fpga-multiboot.md` |

## Pad records

An image that drives a wrong pin can damage the board. On the boards `hds2102_ls` and `hds2202_ls` a release
therefore takes an image only with a record that its pads were compared with those of the original image. `fpga/scope/verify/chip_lvds/image_pads.sh` makes the
record (command: `docs/developer/50-lvds-board.md`, "Proof of a built image"). It needs the original image, which is not in this
repository, so a build elsewhere cannot make a record. A record holds for exactly the bytes whose sha256 it names.

| image | its record |
|---|---|
| restore image | `toolchain/flash/<board>-fpga-restore.pads`, for `hds2102_ls` and `hds2202_ls` |
| scope image | `toolchain/flash/fpga-images.pads`: one record per image, found by the sha256. To add one: `cat <fpga>.pads >> toolchain/flash/fpga-images.pads` |

A `.pads` file beside the scope image counts before the list. An image that is built with other bytes has no record and is refused.

This package imports `common`, never `scope`.
