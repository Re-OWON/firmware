# Multimeter chip

The multimeter is a chip of its own, with the marking removed. The MCU reads it over a serial line and selects the input
with switches. Unless a line says otherwise, a fact here was read from the original firmware. The code is `mcu/dmm/src/lib.rs`
and `mcu/fw/src/dmm_link.rs`.

## Serial line

- MCU pins PA2 (to the chip) and PA3 (from the chip), 9600 baud, 8 data bits, no parity, 1 stop bit.
- The MCU sends single bytes. Keys: 0 select, 1 hold, 2 relative, 3 range, 6 automatic range. HYPOTHESIS: the name of key 1.
- The original firmware sends 0xEE when the multimeter is switched on; ours does so too. HYPOTHESIS: "measure normally".
- The chip answers 0xCC, and only that byte, with 0xBB (good) or 0xEE (failed). HYPOTHESIS: a self-test or calibration. Our firmware
  does not send it.
- A reading starts with the characters `f` and space and ends with carriage return and line feed.

## A reading

Bytes are counted from 1, after the `f` and the space.

| byte | meaning |
|---|---|
| 1 | high four bits: function, low four bits: range |
| 2, 3 | count, unsigned, high byte first |
| 4 | bit 0: negative; bit 3, 4, 5: divide the count by 10000, 1000, 100, none of them: by 10; bit 1: mV instead of V |
| 5 | bit 0: DC, bit 1: AC |
| 6 | bit 5: automatic range; capacitance: bit 6 = µF, bit 7 = nF; diode: bit 6 = µV |
| 7 | function 11: bit 1 = diode, else bit 3 = continuity, else resistance; bit 0 = kΩ, bit 2 = MΩ, both only with bit 3 or 4; bit 6: relative mode; capacitance: bit 7 = mF |

| function | measures |
|---|---|
| 1, 3 | voltage |
| 5, 7, 9 | current in A, mA, µA |
| 11 | resistance, continuity, diode |
| 14 | capacitance |

If more than one unit bit of a capacitance is set, µF goes before nF, and nF before mF. In diode mode bit 1 of byte 4 means mV.

Sure: yes for resistance, which was measured on an HDS307S; the other rows are likely: they are what the original firmware and our code
(`decode`, `res_func_unit`, `cap_unit`) read.

Measured on an HDS307S: byte 7 is 0 in resistance mode, so the unit follows from the range; open leads give the count 0xFFFF in all seven resistance ranges.

## Input switches

Six MCU pins (PB5, PB6, PB7, PB8, PD3, PD6) and one FPGA output select the input; a second FPGA output switches the power of the
multimeter. Eight settings are known, two of them unused; `Pattern` and `lines` in `mcu/dmm/src/lib.rs` hold them.
