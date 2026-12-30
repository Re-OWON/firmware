# Board and chips

No schematic of the HDS307S is public. The column "found by" says how a fact was found, "sure" how far to trust it:

- **yes**: seen or measured on an HDS307S, or two independent sources agree.
- **likely**: seen in a published teardown of the sister model HDS272S (board revision 2.1) by Kerry Wong. The HDS307S may
  differ, and so may a later batch.
- **open**: not proven.

How the other handheld scopes of OWON differ from this board, and what is known of them:
[Other OWON devices](devices/index.md).

| part | what it is | found by | sure |
|---|---|---|---|
| MCU | GigaDevice GD32F303, Cortex-M4F, up to 120 MHz, 512 KB flash, 64 KB RAM | teardown; density register read over SWD | yes |
| FPGA | Anlogic EG4X20BG256, 19,600 LUT, about 1088 Kbit block RAM, no SDRAM | teardown; chip id in the configuration data | yes |
| oscilloscope ADC | MXT2088, two channels of 8 bit, rated 100 MSa/s; run at 125 MSa/s per channel, 250 MSa/s interleaved | teardown; 16 data lines and two clocks in our FPGA design | bits and rate yes, type likely |
| generator DAC | TI DAC904E, 14 bit, 165 MSa/s | teardown; 14 data lines in our FPGA design | bits yes, type likely |
| operational amplifiers | 3PEAK TP2274 | teardown | likely; our code cannot tell |
| battery charger | SG Micro SGM41511, one cell, I²C | read off the board of an HDS307S | yes |
| step-down converter | TI TLV62150 | teardown | likely; our code cannot tell |
| multimeter chip | marking removed; the ranges fit a meter of about 20,000 counts | teardown | type unknown |
| isolation of the multimeter | four EL1018 photocouplers | teardown | likely; our code cannot tell |
| display | 3.5 inch TFT, 320 x 240, driven by the FPGA; the MCU has no display bus | teardown; original firmware | yes |
| USB | USB-C, full speed (12 Mbit/s) | original firmware; in use | yes |
| light of the Run/Stop key | MCU pin PB9: low = green, high = red | seen on an HDS307S | yes |
| red light of the power key | on while charging; most likely switched by the charger itself, not by a program | seen on an HDS307S; not traced | likely |
| MCU debug header | eight holes near the USB socket: 3V3 TRST TDI TMS CLK TDO NRST GND | teardown; SWD is in use on an HDS307S | SWD yes, order of the holes likely |
| FPGA debug header | six holes, not fitted, on the display side: 3V TDI TDO TCK TMS GND | teardown | open: not looked for on an HDS307S |

## How the parts connect

![The parts around the FPGA and the MCU, and the lines between them](img/board.svg)

Yellow is the signal of CH1, blue that of CH2, green that of the generator. Each channel has a front end of its own. With one channel
on, both halves of the ADC sample it in turn. The dashed line is likely, not traced. The FPGA also switches the power of the
multimeter.

## MCU pins and clocks

Paths of the code are below `mcu/`. Pins of the power supply: [Power, battery and charger](power.md); of the flash chips:
[Flash layouts](flash.md); of the multimeter: [Multimeter chip](multimeter.md).

| fact | found by | sure | code |
|---|---|---|---|
| crystal of 12 MHz, MCU at 120 MHz | original firmware; USB works only with the 48 MHz made from it | yes | `drivers/src/clock.rs` |
| memory bus to the FPGA: 16 data lines, 8 address lines, on ports D and E | original firmware and FPGA image; in use | yes | `fw/src/fpga_bus.rs` |
| data lines 13 and 14 are swapped between MCU and FPGA | seen on an HDS307S: the image id 0xDE01 is read as 0xBE01 | yes | [FPGA pins](09-fpga-pinout.md) |
| 18 keys in a matrix; the power key has a pin of its own | original firmware; in use | yes | `fw/src/keypad.rs`, `app/src/keyscan.rs` |
| PB1 switches the pull-up of the USB line D+ | original firmware; in use | yes | `fw/src/usb.rs` |
| buzzer, backlight and relays hang on the FPGA, not on the MCU | original firmware and FPGA image | yes | [FPGA pins](09-fpga-pinout.md) |
| more than one kind of display was built in; a field of the calibration data names it | original firmware; one kind seen on an HDS307S | likely | `scope-core/src/display_id.rs` |
