# Flash layouts of the original device

The scope has three flash memories. This page says how the original device uses them. What our firmware puts there:
[MCU flash and bootloader](../developer/17-dualboot-mcu.md), [FPGA configuration flash](../developer/18-fpga-multiboot.md).
"Sure" is used as in [Board and chips](board.md).

## MCU flash, 512 KB

Found by reading the flash of an HDS307S and the original firmware. Sure: yes, for the one bootloader version we know.

| range | content |
|---|---|
| 0x08000000 to 0x08008003 | original bootloader |
| up to 0x0800C7FF | erased |
| 0x0800C800 to 0x0807CFFF | room for the original application |
| 0x0807D000 to 0x0807D7FF | status page: words 0 to 3 are check values and the update flag (word 2) |
| 0x0807D800 to 0x0807FFFF | identity and calibration record of this scope |

The last range differs from scope to scope. It starts with six text fields of 20 bytes, each ended by a zero:

| address | field |
|---|---|
| 0x0807D800 | family and board revision |
| 0x0807D814 | version |
| 0x0807D828 | serial number, 8 digits |
| 0x0807D83C | model tag |
| 0x0807D850 | model |
| 0x0807D864 | maker |

The calibration follows: [front end](frontend.md#calibration-record), [generator](generator.md#calibration). No check sum of the
serial number is known.

### The original bootloader

| fact | found by | sure |
|---|---|---|
| it never writes its own pages | original bootloader | yes, for one version |
| it brings up no USB device: when the application fails before its USB runs, only SWD reaches the MCU | original bootloader | yes, for one version |

Our [RAM loader](../developer/17-dualboot-mcu.md#ram-loader) replaces only the version we know: the length and check value of its
code are in `installer/ramloader/src/formats.rs`, the start address of its application is in `installer/ramloader/src/app_start.rs`.
Our bootloader leaves the status page and the last range where they are.

## FPGA configuration flash, 2 MB

The FPGA loads itself from it at power-on. MCU and FPGA share its four lines (PB12 to PB15 of the MCU).

| fact | found by | sure |
|---|---|---|
| the original device holds one FPGA image, from address 0, 742,437 bytes long | read from the flash of an HDS307S | yes, for one version |
| the MCU can read and write the flash while the FPGA leaves the lines free | original firmware; in use | yes |
| the MCU has no line to the FPGA pins PROGRAMN, INIT and DONE | original firmware | yes |

### The original FPGA image

| fact | found by | sure |
|---|---|---|
| it cannot load itself or another image again while it runs: it has no multiboot block (tiles x0y69 and x0y70 are empty), and no register the MCU reaches starts one. Only a power-on, a changed address 0 or the FPGA's JTAG loads another image | configuration data | yes |
| it gives up the four flash lines as configuration pins: `persist_bit` is 0 (cfg1 = 0x69010500). They are plain inputs without a load, so signals of the MCU on PB12 to PB15 do nothing | configuration data | yes |
| no bus access reaches its configuration block: bit 0 (`mult_boot_en`) and bit 2 (`usr_gsrn_en`) of cfg2 = 0xD4B04BB0 are 0 | configuration data | yes |
| its configuration tile (x0y68) sets only `DONE_PERSISTN` and `INIT_PERSISTN` | configuration data | yes |

### Update by the original bootloader

| fact | found by | sure |
|---|---|---|
| it does not make the FPGA load the new image: the original application runs on the old one until the next power-on | original bootloader | yes |
| an update file with an FPGA part erases the whole configuration flash, also what lies behind the first image | original bootloader | yes |
| routines: write to the configuration flash 0x0800548C; jump to the application, without a reset, 0x08000D78; wait for FPGA register 0x49, 0x080075A8 | original bootloader | yes |

What this means for our images: [FPGA configuration flash](../developer/18-fpga-multiboot.md).

## User drive, 8 MB

The disk a PC sees over USB. Pins PA4 to PA7 of the MCU.

| fact | found by | sure |
|---|---|---|
| chip GD25Q64 | id read on an HDS307S | yes, for one unit |
| chip MX25L64 in other units | the original firmware accepts its id | likely |
| FAT; partition at sector 63, 1985 sectors of 4096 bytes, 512 root entries, 1979 clusters | read from an HDS307S | yes |
| `TABLE.BIN`: settings and calibration | original firmware and the file | yes |
| `Scope.upp`: update file of the original firmware | original firmware | yes |

The code is `mcu/drivers/src/drive_flash.rs`, `mcu/drivers/src/config_flash.rs` and `mcu/fat/src/lib.rs`.
