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

## FPGA configuration flash, 2 MB

The FPGA loads itself from it at power-on. MCU and FPGA share its four lines (PB12 to PB15 of the MCU).

| fact | found by | sure |
|---|---|---|
| the original device holds one FPGA image, from address 0, 742,437 bytes long | read from the flash of an HDS307S | yes, for one version |
| the MCU can read and write the flash while the FPGA leaves the lines free | original firmware; in use | yes |
| the MCU has no line to the FPGA pins PROGRAMN, INIT and DONE | original firmware | yes |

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
