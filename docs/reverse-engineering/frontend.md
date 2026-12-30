# Oscilloscope front end

From the BNC sockets to the samples. No schematic is public. "Found by" and "sure" are used as in
[Board and chips](board.md): **yes**, **likely**, or **open** (used by our code, not proven). Paths of the code are below `mcu/`. The
pins are in [FPGA pins and clocks](09-fpga-pinout.md).

## Ranges

Each channel has one attenuator relay and an amplifier with a 3-bit gain code. The FPGA drives both.

Relay / gain code of each board, as the original firmware V8.8.2 (the same app as V4.7.1 and V2.5.1) holds them:

| range per division | HDS307S and other `_1` tags | HDS2102 `_LS` | HDS2202 `_LS`, record text `V2` |
|---|---|---|---|
| 10 mV | 0 / 3 | 0 / 3 | 0 / 0 |
| 20 mV | 0 / 0 | 0 / 0 | 0 / 1 |
| 50 mV | 0 / 2 | 0 / 2 | 0 / 7 |
| 100 mV | 0 / 6 | 0 / 6 | 0 / 6 |
| 200 mV | 0 / 4 | 0 / 4 | 0 / 4 |
| 500 mV | 1 / 3 | 1 / 3 | 1 / 0 |
| 1 V | 1 / 0 | 1 / 0 | 1 / 1 |
| 2 V | 1 / 1 | 1 / 1 | 1 / 2 |
| 5 V | 1 / 6 | 1 / 6 | 1 / 6 |
| 10 V | 1 / 4 | 1 / 4 | 1 / 4 |
| grade | SEEN | SEEN, also in V2.0.4 and V3.0.1 | SEEN, in this app only |

- The first two columns are equal in all 15 ranges, so our firmware uses one table for both (`scope-core/src/fe.rs`, `VDIV_UV`,
  `RANGE_BITS`). An HDS2202 `_LS` without the text `V2` in its record gets the second column.
- Our range numbers are those of the original: it takes the table row and the V/div value with one index.
- Each table has a third value per range: how far the position can be moved, in divisions (SEEN). HDS307S: 6. Both `_LS`
  columns: 200 at 10 mV down to 10 at 200 mV, and again 200 at 500 mV down to 10 at 10 V. That is 2 V, and 100 V with the relay on.
- On `_LS` boards the gain field of the calibration record is no factor: it is a code from 0 to 127 that picks six words
  for the converter (SEEN). On the other boards it is the factor of the FPGA, 0x400 = 1.0.

## Signal path

| fact | found by | sure | code |
|---|---|---|---|
| coupling: one pin per channel, 1 = DC, 0 = AC. There is no pin for GND: the FPGA replaces the samples | original firmware and FPGA image; AC / DC of CH1 seen on an HDS307S | yes for CH1, likely for CH2 | `scope-core/src/fe.rs`, `Coupling` |
| which attenuator, bandwidth and gain pin belongs to which channel | original FPGA image | open: only the coupling of CH1 was checked on the board | [FPGA pins](09-fpga-pinout.md) |
| bandwidth limit: one pin per channel | original FPGA image | likely | `scope-core/src/fe.rs`, `FrontEnd` |
| offset: one PWM output per channel, period 30000 clocks of 125 MHz (4.17 kHz), used as a slow DAC | original FPGA image | yes | `scope-core/src/fe.rs`, `OFFSET_DAC_MAX` |
| the offset covers 3 divisions up and down; end points per range and channel stand in the calibration record | original firmware | yes | `scope-core/src/fe.rs`, `POS_SPAN`, `front_end` |
| with one channel on, both halves of the ADC sample it in turn: 250 MSa/s; with two, 125 MSa/s each | original firmware and FPGA image | yes | `scope-core/src/acq.rs` |
| record depths of 4000 and 8000 samples; the sample rate of each time base | original firmware | yes | `scope-core/src/acq.rs`, `Depth`, `ROW_ONE_CH`, `ROW_TWO_CH` |
| trigger hysteresis of 12 ADC codes | original firmware | yes | `scope-core/src/acq/trig.rs`, `edge_hyst` |
| the same, 24 codes at 10 mV per division without the bandwidth limit | measured with our firmware | yes | same |
| phases of the ADC clock at which the data can be read safely | measured with our firmware | yes, on one unit | `fpgamap/src/phase.rs` |

## Calibration record

Each scope carries its own record in the MCU flash; [Flash layouts](flash.md) says where. The file `TABLE.BIN` on the user drive has
the same layout and starts 0x1F0 bytes earlier. Numbers are little-endian.

| field | content |
|---|---|
| offset, low and high end | PWM count per channel and range, 0 to 30000 |
| ADC gain | per channel and range, 0x400 = 1.0; on `_LS` boards a code for the converter, see [Ranges](#ranges) |
| ADC offset, low and high end | per channel |
| generator | see [Generator output](generator.md) |

Found by reading the original firmware and the flash of an HDS307S. Sure: yes; our firmware works with the record of the unit. The
places of the fields are the constants `OFS_*` in `scope-core/src/fe.rs`.
