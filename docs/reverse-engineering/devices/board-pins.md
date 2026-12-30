# Balls by FPGA image

Ball by ball, what each of the twelve FPGA images of the handheld line does, against the image of the HDS307S (62732C27). The groups, clocks and conclusions are in [Boards and FPGA images](boards.md); the roles of the balls on the HDS307S are in [FPGA pins and clocks](../09-fpga-pinout.md).

All tables are SEEN (read from the decoded pad settings) unless a line says otherwise. No simulation is behind this page. A table shows how an image uses a ball, not what the board connects to it.

## How to read a cell

| Mark | Meaning |
|---|---|
| `O`, `B`, `I` | output, bidirectional, single-ended input |
| `I-p`, `I-n` | positive, negative leg of an LVDS input pair with 130 ohm termination |
| `O-p` | LVDS output |
| `a` | output class that reads as 1.8 V at 4 mA or as 3.3 V at 8 mA with slow edges |
| `f` | output class that reads as 3.3 V at 8 mA with fast edges or as 1.8 V at 4 mA with medium edges |
| `w` | output class that reads as 2.5 V at 4 mA or as 3.3 V at 4 mA with slow edges |
| `c` | clamp diode of the pad on |
| `x1`, `x2` | input register for both clock edges; the 1:4 input register |
| `odd` | output register for both clock edges |
| `-` | the image does not use the ball |

**The IO voltage cannot be read from an image.** Each output class is one bit pattern with two or three names, and the 1.8 V and 2.5 V inputs give the same bits. The bank voltages are facts of the board. INFERRED, not measured: `w` is the 3.3 V name on 6B9C037A, because a bank has one supply and 3.3 V is the only voltage that fits every class of the banks that hold `w`. Two sister images leave only 3.3 V as well: in 13B04F4A the DAC pads and C8 are class `a` beside class `w`, and in 1A8279E0 ball R5 is class `w` where 6B9C037A has `a`. The bits are those of the 2.5 V name; in our own image the 3.3 V name changes only the delay figure of the 16 slow outputs. Every output has its pull off; no pull is decoded on inputs and bidirectional pads.

## Balls

145 balls are used by at least one image. Balls with equal rows are joined. Columns: A606 = A60655C3 and E2D087CB; 65C8 = 65C83F62; "V5, V6" = AD27BB6C, 2B7C123F and ABEE3D3F; the last two columns are the nine-pair images.

| Balls | 62732C27 | A606 | 65C8 | V5, V6 | 6B9C037A | 13B04F4A | 1A8279E0 | 52D0CDF5 | 65393868 |
|---|---|---|---|---|---|---|---|---|---|
| J14 J16 K12 K15 K16 L12 L13 L14 L16 M13 M14 M15 M16 N14 N16 P16 R12 T13 T14 F16 G16 H14 H15 H16 J12 J13 K14 D5 E6 E4 L4 M4 N5 P4 | Oa | Oac | Oac | Oac | Oa | Oa | Oa | Oa | Oa |
| B15 B16 C15 C16 E16 F15 A11 A12 A13 A14 B12 B14 C10 C11 C13 E10 | Ba | Bac | Bac | Bac | Ba | Ba | Ba | Ba | Ba |
| D14 D16 E13 E15 F13 F14 G14 H13 D11 D12 E11 T3 T7 P10 R11 T10 | I | Ic | Ic | Ic | I | I | I | I | I |
| A10 B10 A4 A5 A6 A7 A8 A9 B5 B6 B8 C4 C7 C9 | Of | Oac | Oac | Oac | Of | Oa | Of | Oa | Oa |
| C6 D6 D8 E8 F7 P6 P7 R7 T6 | - | - | - | - | Ow | Ow | Ow | - | - |
| A2 B1 C2 J1 K1 L1 | I x1 | Ic x1 | Ic x2 | Ic x1 | I-n | I-n | I-n | I-n | I-n |
| B2 C1 J3 K2 M2 | I x1 | Ic x1 | Ic x2 | Ic x1 | I-p x2 | I-p x2 | I-p x2 | I-p x2 | I-p x2 |
| E2 N3 P2 R2 | - | - | - | - | I-p x2 | I-p x2 | I-p x2 | - | - |
| M5 P5 T4 T5 | - | - | - | - | Ow | Ow | Ow | Oa | Oa |
| G1 P1 R1 | - | - | - | - | I-n | I-n | I-n | - | - |
| D1 E1 H1 | I x1 | Ic x1 | Ic x2 | Ic x1 | I-n | I-n | I-n | - | - |
| E3 F3 F4 | Oa | Oac | Oac | Oac | - | - | - | Oa | Oa |
| R9 T9 | - | - | - | - | Oa | Oa | Oa | - | - |
| F10 N4 | - | - | - | - | Oa | Oa | Oa | Oa | Oa |
| C3 L3 | Oa | Oac | Oac | Oac | I-p x2 | I-p x2 | I-p x2 | I-p x2 | I-p x2 |
| B3 D3 | Oa | Oac | Oac | Oac | I-p x2 | I-p x2 | I-p x2 | Oa | Oa |
| C5 M3 | Oa | Oac | Oac | Oac | Ow | Ow | Ow | Oa | Oa |
| K6 | - | - | - | - | - | - | - | I-n | I-n |
| M1 | - | - | - | - | I-n | I-n | I-n | I-n | I-n |
| H4 | - | - | - | - | I-p | I-p | I-p | I-p x2 | I-p x2 |
| F2 | - | - | - | - | I-p x2 | I-p x2 | I-p x2 | O-p odd | O-p |
| J6 | - | - | - | - | O-p odd | O-p odd | - | - | - |
| K5 | - | - | - | - | O-p odd | O-p odd | - | I-p x2 | I-p x2 |
| R5 | - | - | - | - | Oa | Oa | Ow | Oa | Oa |
| C8 | - | - | - | - | Of odd | Oa odd | Of odd | - | - |
| A3 | I x1 | Ic x1 | Ic x2 | Ic x1 | I-n | I-n | I-n | Oa | Oa |
| H2 | I x1 | Ic x1 | Ic x2 | Ic x1 | I-p x2 | I-p x2 | I-p x2 | - | - |
| R14 | Oa | - | - | Oac | Oa | Oa | Oa | Oa | Oa |
| J4 | Oa | Oac | Oac | Oac | I-n | I-n | I-n | I-n | I-n |
| N1 | Oa | Oac | Oac | Oac | I-n | I-n | I-n | Oa | Oa |
| K3 | Oa | Oac | Oac | Oac | I-p | I-p | I-p | I-p | I-p |
| G3 | Oa | Oac | Oac | Oac | I-p x2 | I-p x2 | I-p x2 | - | - |
| E7 | Of odd | Oac odd | Oac odd | Oac odd | Ow | Ow | Ow | Oa odd | Oa odd |
| F1 | Of odd | Ofc odd | Ofc odd | Ofc odd | I-n | I-n | I-n | - | - |
| H3 | Of odd | Ofc odd | Ofc odd | Ofc odd | I-n | I-n | I-n | I-n | I-n |

Notes:

- In 65C83F62 the converter inputs are set to the 1:4 register, but one of its four outputs is read per pad and the fast clock comes from a logic cell. Used as a single-rate register: GUESS.
- The older parallel images have a plain flip-flop in 46 to 52 output pads; 62732C27 and the LVDS images have none. This is how the build packed the design, not a board difference.
- The negative legs of the LVDS inputs are decoded under the name of a differential 1.8 V input standard. They are not separate signals: each is the pad beside the positive leg of one pair, and no logic reads any of them. There are 18 in each image of LS-4 and LS-8, 10 in each nine-pair image and none in the parallel images. That the second pad is the other leg of the pair follows from the pad names.

## Balls that the HDS307S image drives and another image has as input

| Images | Balls in the same direction as 62732C27 | Driven by the HDS307S image, input there | Driven by the HDS307S image, unused there |
|---|---|---|---|
| A60655C3, E2D087CB, 65C83F62 | all but R14 | none | R14 (display DE) |
| AD27BB6C, 2B7C123F, ABEE3D3F | all | none | none |
| 6B9C037A, 13B04F4A | all but 44 | 10: positive legs B3 C3 D3 G3 K3 L3, negative legs F1 H3 J4 N1 | E3 F3 F4 |
| 1A8279E0 | all but 42 | the same 10 | E3 F3 F4 |
| 52D0CDF5, 65393868 | all but 24 | 5: positive legs C3 K3 L3, negative legs H3 J4 | F1 G3 |

On the HDS307S the ten balls are outputs for coupling, attenuator, bandwidth, gain, the converter's input selection and the converter clocks (F1, H3). The pad settings of 6B9C037A and 62732C27 are equal on 127 of the 193 balls that a decode lists.

The other way round, balls that an image drives and the HDS307S image does not:

| Images | Balls | Number |
|---|---|---|
| 6B9C037A, 13B04F4A | F10 C6 C8 D6 D8 E8 F7 J6 K5 M5 N4 P5 P6 P7 R5 R7 T4 T5 T6 R9 T9 | 21 |
| 1A8279E0 | the same without J6 and K5 | 19 |
| 52D0CDF5, 65393868 | F10 F2 M5 N4 P5 R5 T4 T5, and A3, which the HDS307S image reads as a converter data line | 9 |
| the six older parallel images | none | 0 |

With the HDS307S image these lines would stay undriven. Their roles: the set-up buses, ([boards](boards.md#6-set-up-buses-of-the-lvds-boards)), clock outputs and the control lines of the table below; front-end control for the rest is a GUESS.

## MCU bus

The same in every image; the order was confirmed on 62732C27, 6B9C037A and 1A8279E0 by the register addresses and widths it gives.

| Lines | Balls |
|---|---|
| Address bits 16 to 23 | E11 D11 D12 G14 F14 F13 E13 H13 |
| Chip select, write strobe, read strobe | D14, D16, E15 |
| Data bits 0 to 15 of the MCU | C15 C16 E16 F15 C11 A11 B12 A12 C13 A13 B14 C10 E10 A14 B15 B16 |

## Control outputs that follow one register bit

The functions are those on the HDS307S. PWM: the ball is high while a counter is below the 16-bit value of the register. The cells of 6B9C037A and the balls with a bit number are SEEN: followed in the decoded image from the ball back to the register bit, none inverted unless the cell says so. What a ball moves on an LVDS board is a GUESS; no such board was measured.

| Register | 62732C27 | 6B9C037A | 1A8279E0 |
|---|---|---|---|
| 0x29, coupling | balls B3, N1 | balls T6 (bit 0), C6 (bit 2) | balls T6 (bit 0), C6 (bit 2) |
| 0x2A, relays | balls C3, K3 | balls C5 (bit 0), M5 (bit 1) | balls C5 (bit 0), M5 (bit 1) |
| 0x2E, bandwidth | balls D3, M3 | balls M3 (bit 0), F7 (bit 1) | balls M3 (bit 0), F7 (bit 1) |
| 0x58, gain code | bits 0 to 5: balls L4 L3 M4 F4 F3 E3 | bits 0 to 5: balls E6 E4 D5 L4 N4 M4 | bits 0 to 5: balls E6 E4 D5 L4 N4 M4 |
| 0xB8, generator | ball E6 | ball F10 | ball F10 |
| 0xAA, meter | balls T13 (bit 0, held low by a counter at times), T14 (bit 1) | as 62732C27 | as 62732C27 |
| 0x27, channels on (converter input switch) | ball G3 | no ball: the two bits stay inside the FPGA (G3 is a lane) | no ball found |
| 0xF9, function not known; bit 0 resets the link in the LS images | none found | balls R7 (bit 1), P7 (bit 2), R5 (bit 0, inverted) | balls R7 (bit 1), P7 (bit 2), R5 (bit 0, inverted) |
| 0x54, generator band select, PWM | ball C5 | ball T9 | ball T9 |
| 0x56, generator band select, PWM | ball D5 | ball R9 | ball R9 |
| 0x50, 0x51, vertical offset, PWM | balls N5 (0x50), P4 (0x51) | as 62732C27 | as 62732C27 |

Thirteen of these outputs sit on other balls in 1A8279E0 than in 62732C27. In the original firmware for the `_LS` boards the two channels change places in the relay and gain registers and the bandwidth bit is inverted (SEEN in the firmware).

The other front end and generator registers are written there as for a `_1` tag, without an exchange, an inversion or another code:

| Register | What the original firmware does with an `_LS` tag | Grade |
|---|---|---|
| 0x29, coupling | no tag test in the one writer: bits 0 and 1 are CH1, bits 2 and 3 CH2; with one channel off both halves carry the code of the other | SEEN |
| 0x50, 0x51, vertical offset | 0x50 is CH1 and 0x51 CH2 by one table for every tag; the calibration has the sign and limits of a `_1` tag | SEEN |
| 0x58, gain code | the three range tables use the same 3-bit codes in the same bit order; only the range that a code belongs to differs, and the channel | SEEN |
| 0x2A, relay | the bit is 0 in the lower and 1 in the upper ranges in all three tables; only the channel is exchanged | SEEN |
| 0xB8, 0x90, generator on and off | no tag test on the value | SEEN |
| 0x54, generator band select | the writer has no tag test; at generator on and off only the two stored rest values are not set again | SEEN |
| 0x29, 0x50, 0x51, 0x54, 0x56, 0x90, 0xB8, 0xAA during the start | the same values as for `HDS272SE_1`, for `HDS2102S_LS` and `HDS2202S_LS` | SIMULATED |

Register 0x2E is 0 after power-up, so both balls are low (SEEN from the reset value); the start of the original app writes 0xFFFF for an `_LS` tag, both balls high, limit off (SIMULATED).

## Size of the designs

| Image | Logic cells | of them clocked | 9K RAM + FIFO | 32K RAM | Multipliers | Pads |
|---|---|---|---|---|---|---|
| 62732C27 | 9687 | 8534 | 57 + 6 | 14 | 22 | 113 |
| A60655C3 | 9414 | 8025 | 58 + 6 | 13 | 17 | 112 |
| 65C83F62 | 9423 | 7999 | 58 + 6 | 13 | 21 | 112 |
| E2D087CB | 9574 | 8220 | 58 + 6 | 13 | 21 | 112 |
| AD27BB6C | 9406 | 8057 | 58 + 6 | 13 | 17 | 113 |
| 2B7C123F | 9357 | 8010 | 58 + 6 | 13 | 17 | 113 |
| ABEE3D3F | 9390 | 8041 | 58 + 6 | 13 | 17 | 113 |
| 6B9C037A | 9388 | 8239 | 57 + 6 | 13 | 15 | 141 |
| 13B04F4A | 9374 | 8169 | 57 + 6 | 13 | 15 | 141 |
| 1A8279E0 | 9497 | 8398 | 57 + 6 | 13 | 15 | 139 |
| 52D0CDF5 | 9325 | 8132 | 57 + 6 | 13 | 23 | 119 |
| 65393868 | 9354 | 8132 | 57 + 6 | 13 | 23 | 119 |

## How far the decode can be trusted

Every configuration bit of the five LVDS images and of 62732C27 is reproduced by the decoded settings. In the six older parallel images 124 or 126 bits were not, 750 in all: two driver-strength bits on each of 375 pads. They come from one wrong name for a pad setting. Read as class `a` with the clamp on, every one of those bits is reproduced; the table above gives these pads that way (`Oac`, `Bac`). Logic, routing, memory and PLL settings had no such bit in any image.

One gap remains in the two LS images that were read further: the pad of lane R2 shows no fast clock in the decode. Whether the image clocks that pad is OPEN.
