# Generator output

"Found by" and "sure" are used as in [Board and chips](board.md); **open** = used by our code, not proven. Paths of the code are
below `mcu/`.

| fact | found by | sure | code |
|---|---|---|---|
| DAC with 14 data lines and one clock, all from the FPGA; clocked at 125 MHz | original FPGA image; in use | yes | [FPGA pins](09-fpga-pinout.md#dac-data-14) |
| type of the DAC: DAC904E | teardown of a sister model | likely | |
| output relay on an FPGA pin, 1 = output disconnected | original firmware and FPGA image | yes | `gen_off` in the [register map](../developer/46-register-map.md) |
| two PWM outputs of 10 kHz set the analog stage: one the amplitude band, one the offset | original firmware and FPGA image | yes | `scope-core/src/gen.rs`, `Band`; `scope-core/src/gen/offset_line.rs` |
| with the generator off, the band output rests at 0x0A8C and the offset output at the code of 0 mV | original firmware | yes | `scope-core/src/fe.rs`, `GenOff` |
| what the analog stage behind the two PWM outputs looks like | not traced | open | |

## Calibration

The generator part of the [calibration record](frontend.md#calibration-record), found in the original firmware (sure: yes):

- up to five amplitude bands. Each has its band word and two points: amplitude in mVpp without a load, and the gain for it
- the offset line: two points, offset in mV without a load and the PWM code for it
- a correction of the amplitude at 1, 5, 10, 15, 20, 25 and 30 MHz

The code is `scope-core/src/gen.rs`: `OFS_*`, `FLAT_HZ`.

## Shapes

The set of the arbitrary shapes and their menu order are those of the original firmware. Our formulas were fitted to its waveform tables
(`scope-core/src/gen/arb.rs`, `Arb`).
