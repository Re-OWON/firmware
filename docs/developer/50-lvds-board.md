# 50 - LVDS board: design before any code

Some other handheld scopes of OWON carry the same FPGA and MCU but an ADC that sends its samples over LVDS lanes
(update tags ending in `_LS`). This page is the plan for an FPGA image of our own for the first of these boards,
the one of the HDS2102 models (package name `hds2102_ls`). **Nothing of it is built, and no such scope has been on the
desk.** The page fixes the decisions that the code has to follow, and says for each fact how well it is known.
Which models these are, their update files, bootloaders and what the original app sends on them:
[Other OWON devices](../reverse-engineering/devices/index.md) and
[Firmware of the devices](../reverse-engineering/devices/firmware.md).

- **Grades:** SEEN = read from the decoded original FPGA image for this board (pad directions, pad settings, clock
  routes). SIMULATED = seen in a simulation of that image. GUESS = concluded, not proven. OPEN = not known; the line says what
  settles it.
- **Not in this page:** the meaning of the set-up words of the ADC and of the clock chip (the page says where they
  go, not their values), the relay and gain lines of the front end (a pin table of the board package, their roles
  are OPEN), the boards with 9 lane pairs (models `HDS2102_1`).
- **Kept from the HDS307S:** MCU bus, 10 MHz clock input T7, display, generator DAC data, the whole core (`top.py`)
  and every row of the [register map](46-register-map.md) that this page does not name.

## 1. What differs on the board

| Subject | HDS307S | LVDS board | Grade |
|---|---|---|---|
| ADC data | 16 single-ended inputs, one sample per channel and clock | 16 LVDS pairs (130 ohm termination in the pad), each lane one bit of the sample: lanes B3 B2 C1 C3 D3 E2 F2 G3 = bits 0 to 7 of group A, H2 J3 K2 L3 M2 N3 P2 R2 = bits 0 to 7 of group B | SEEN |
| Samples per lane | - | 4 per word clock, bit 0 first in time | [lanes of the LS groups](../reverse-engineering/devices/boards.md#lanes-of-the-two-ls-groups) |
| ADC clock | the FPGA sends it (F1, H3) | the FPGA sends a clock on the LVDS outputs J6 and K5 and receives the capture clock from the ADC side on the pair K3 / J4 | SEEN; 500 MHz out and 250 MHz back: GUESS |
| Pair H4 / H3 | - | an LVDS input that nothing has to read | SEEN |
| Set-up of the ADC side | none | two serial buses, section 4 | SEEN (pins), SIMULATED (frames) |
| Generator DAC clock | E7 | C8; E7 is a line of a set-up bus | SEEN |
| Which lane group is CH1 | - | the original image reads group B at 0x4B and group A at 0x4C (SIMULATED); 0x4B is CH1 on the HDS307S | GUESS that group B is CH1; which input socket drives which lanes is OPEN: a unit with a signal on one channel (row `lane_snap`, section 5) |
| Lane R2 (bit 7 of group B) | - | no fast clock found at its pad | OPEN, see the same section |

Ten balls that the HDS307S image drives are inputs of the ADC link here: B3 C3 D3 G3 K3 L3 and F1 H3 J4 N1. An image
for the wrong board therefore drives against the ADC from power-on. The board package must refuse at emit any output
on a ball that this table has as an input (check in section 8).

The second LVDS board (HDS2202 models) differs in three points: no clock output on J6 / K5 (a clock chip on the board
makes the sample clock and needs set-up words first), the capture clock is twice as fast with reference and feedback
dividers of 2 in the PLL, and a 125 MHz clock carries 8 samples per channel. It gets a package of its own after the first one runs.

## 2. Clock plan

The capture clock exists only after the ADC side runs, and on the second board only after the MCU has sent set-up
words. So nothing that the MCU needs before that may hang on it.

**Decision 1: the core runs on the 10 MHz input, not on the capture clock.** PLL3 (reference T7) gives the 125 MHz
`core` clock from its output C3, the display clocks as today, and on output C1 the clock for J6 / K5. PLL0 belongs to
the link alone: reference K3, outputs `lane_fast` (bit clock of the pad registers) and `lane_word` (125 MHz, 4 bits
per lane). Display, multimeter, generator, the MCU bus and every register row work with K3 dead, and a link that
fails is a message on the screen and not a dark scope.

| Domain | Source | What runs on it |
|---|---|---|
| `ref` | T7, 10 MHz | reset generator (as today) |
| `core` | PLL3 C3, 125 MHz | core, facade, set-up buses, DAC pads and the DAC clock pad C8 |
| `lcd` | PLL3 C4 / C2 | display (as today) |
| ADC clock out | PLL3 C1 | the LVDS output pads J6, K5; held low by `sleep` bit 0 (0xB9) as the ADC clock pads today |
| `lane_fast`, `lane_word` | PLL0 from K3 | the 16 lane pads and the write side of the crossing (section 3), nothing else |

**Rows that answer while K3 has no clock:**

| Row | Why it answers |
|---|---|
| 0xBE `image_id`, 0x49 `fpga_ready`, 0x4A `pll_lock_lost` | strobe path of `pads.py`, no clock at all |
| 0x04 `map_rev`, 0x05 `image_kind`, 0x06 `build`, 0x07 `board` | facade, `core` |
| 0xE0 to 0xEC, link and set-up rows (section 5) | board package, `core` |
| every other row of the [register map](46-register-map.md) | `core` |

**Decision 2: `fpga_ready` (0x49) does not wait for the link.** On this board bit 0 = the core has left its reset
and PLL3 is locked. The lock of PLL0 is in `link_status` (0xE1) and stays visible in 0x4A bit 2; 0x4A bit 0 (lock
lost) counts PLL3 only. Else a board without a capture clock would look like a dead image to the boot check.

**Order at start** (firmware):

1. FPGA loaded: PLL3 locks, the core is released, 0x49 reads 1. `link_reset` is 1 from power-up: PLL0 and the 16 lane
   registers are held in reset, the capture part hands the core a constant.
2. The MCU checks 0xBE, 0x04, 0x05, 0x07 and sends the set-up words (section 4).
3. The MCU writes `link_reset` = 0 and reads `link_status` until bit 0 (lock) is 1, with a time limit. On the limit
   the scope part stays off with a message; the rest of the instrument works.
4. After the lock the crossing starts and samples reach the core.
5. `link_status` bit 1 (lock lost) or bit 2 (slip) set later: the MCU writes `link_reset` = 1 and repeats 2 to 4.

Both clocks of the crossing come from the 10 MHz input on this board (PLL3 sends the ADC clock, the ADC returns the
capture clock), so they have the same rate and an unknown but fixed phase. GUESS until a unit shows `slip` = 0
over minutes. On the second board the clock chip (8V97051) needs a reference between 14.3 and 28.6 MHz with the
original set-up words (its data sheet), so it does not run on the 10 MHz: this plan does not hold there, and the core has
to move to the capture clock. Which frequency the reference has is OPEN (board photo).

No capture phase search: PLL0 has no phase stepper here, rows 0xB0 / 0xB1 of our register map (0xD0 / 0xD1 in OWON's
images) are absent (read 0, writes ignored). The
phases of `lane_fast` and `lane_word` against K3 are constants of the board package.

## 3. Capture part

**Decision 3: the first image hands the core one sample per clock and channel through `AdcIn`**
(`fpga/scope/iface.py`: `a` and `b`, 8 bits each), exactly as the pad layer of the HDS307S does. The core is not
touched, and its emitted text for the HDS307S stays byte-equal.

```
16 lane pads (1:4, lane_fast / lane_word)
  -> 64-bit word, registered on lane_word
  -> crossing: 8-entry store, written on lane_word, read on core
  -> pick: sample lane_pick[1:0] of each group, groups swapped by lane_pick[2]
  -> AdcIn: a, b
```

- The crossing carries the whole 64-bit word, so the second step (section 6) needs no new crossing. Read and write
  pointer start half a store apart after the lock; the store running full or empty sets `slip` and starts it again.
- The pick is a row and not a constant because two facts are OPEN (which 4 bits in a row share one lane word on the
  chip, which input socket is on which group); the order inside a word is known (bit 0 first, SIMULATED). For one
  sample in four any of the 4 serves, and the swap bit spares a new image.
- `lane_snap` (0xE8 to 0xEC) reads one whole 64-bit word. With a known signal on one channel it settles both OPEN
  facts, and lane R2, on a unit before the wide record exists.
- Rates: 125 MSa/s per channel and every slower rate of the core. The single-channel 250 MSa/s mode of the core
  (`interleave`, 0x22) is not offered: it would need samples 0 and 2 of one group on `a` and `b`, which waits for the
  sample order.
- Limit of this step: the ADC still samples at 500 MSa/s and three of four samples are dropped without a filter, so a
  signal above 62.5 MHz aliases. The wide record removes it.

## 4. Set-up buses

Two serial buses leave the FPGA for chips of the ADC side. Names used from here on, by word length: the ADC
on S24 (GUESS), on the second board the clock chip 8V97051 on S32.

| Bus | Data | Clock | Frame lines | Other | Word |
|---|---|---|---|---|---|
| S24 | T4 | P5 | T5, P6 | - | 24 bits |
| S32 | E8 | D8 | E7 | D6 | 32 bits |

The frame and what is known of the lines: [set-up buses](../reverse-engineering/devices/boards.md#6-set-up-buses-of-the-lvds-boards).
T5 frames a word for one half of the ADC, P6 for the other (SAID); what D6 does is OPEN. So the
frame lines of S24 are two bits of the word row and the level of that ball is a row bit (power-up 1, the level seen).
Both senders run on `core` and send one word per write of the high row; a write while a frame runs is ignored
(`link_status` bits 3 and 4 show a running frame). The original image sets all eight balls to a class that reads as
2.5 V or 3.3 V at 4 mA; which one it is, is a fact of the board.

The words are sent as the MCU wrote them: the pad layer undoes the swap of bus bits 13 / 14 for every row. A word list
taken from a recording of the original FPGA image must be given as it is on the wire, not as it was written there.

## 5. Rows added to interface v3

New window 0xE0 to 0xEF, owner = the capture part of the board package (no window owns it today), and one row in
the facade window. An image for the HDS307S has none of them: they read 0 and ignore writes.

| addr | name | kind | note |
|---|---|---|---|
| 0x07 | board | R | which board the image is built for: 0 = HDS307S (also every image before this row), 1 = `hds2102_ls`. The firmware of a board refuses an image with another value |
| 0xE0 | link_ctl | W | [0] `link_reset`, power-up 1: PLL0 and the lane registers in reset. [1] level of ball D6, power-up 1 |
| 0xE1 | link_status | R | [0] PLL0 locked now. [1] lock lost since the last release of `link_reset` (stays). [2] slip: the crossing ran full or empty since then (stays). [3] a frame runs on S24. [4] a frame runs on S32 |
| 0xE2 | lane_pick | W | [1:0] which of the 4 samples of a word goes to the core. [2] 1 = group B on `a` and group A on `b` |
| 0xE4 | setup24_lo | W | bits 15:0 of the S24 word |
| 0xE5 | setup24_hi | W | [7:0] bits 23:16 of the word; [8] T5 low during the frame; [9] P6 low during the frame. The write sends the word |
| 0xE6 | setup32_lo | W | bits 15:0 of the S32 word |
| 0xE7 | setup32_hi | W | bits 31:16 of the word. The write sends it |
| 0xE8 | cmd_lane_snap | S | keeps the next 64-bit word of the crossing |
| 0xE9, 0xEA, 0xEB, 0xEC | lane_snap_0 to lane_snap_3 | R | the kept word: lane n (order of section 1, group A first) in bits 4n+3:4n |

Changed on this board without a new address: 0x49 and 0x4A (decision 2), 0xB9 bit 0 (the clock on J6 / K5),
0xB0 / 0xB1 absent. `map_rev` stays the one of the core; the board is told by 0x07.

## 6. Second step: the wide record

500 MSa/s needs all 4 samples of a clock in the record: 8 bytes per clock for two channels, against 2 today.

| Memory | Chip has | Used today | Step one | Wide record |
|---|---|---|---|---|
| 32K RAM | 16 | 16, the sample store of 65,536 bytes | + 0 | + 0 |
| 9K RAM | 64 | 57 | + 0 | + 0 |
| Small RAM in logic cells | (slices are free) | - | crossing, 8 x 64 bits | the same |

Memory is the limit, so the wide record uses the same 65,536 bytes: 32,768 samples per channel = 65.5 us at
500 MSa/s with two channels, 131 us with one. What changes in the core, in this order:

1. A second input beside `AdcIn`: the 64-bit word (4 samples per group, in time order). `AdcIn` stays for 125 MSa/s
   and below, where the front end decimates as today.
2. Store layout: 8 bytes written per clock means 8 RAMs written at once, so the column of a byte becomes address
   bits 2:0 (8 columns, 2 rows) in place of bits 1:0 (4 columns, 4 rows). One mapping function for the writer and all
   readers; the byte address the MCU sees keeps its meaning.
3. Trigger: the edge may lie between any two of the 4 samples of a clock, so the compare runs on 4 positions and
   the trigger position gains 2 bits.
4. Recorder and front end at the full rate: no decimation, no peak or low-pass.

The second board (8 samples per clock) writes all 16 RAMs each clock: the same record length in samples, half the
time. Each of the four points is a change of the core and gets its own page section before code.

## 7. Tool flow: seven things it cannot do today

The own flow (yosys, nextpnr, bitstream writer) has built one board. Grades: TABLE = the setting is decoded
already, the builder needs an entry; FLOW = code in the flow; UNIT = cannot be shown without a scope; LATER = not
needed for `hds2102_ls`. Proof for TABLE and FLOW: a small design built in the own flow decodes to the same pad and
PLL settings as the original FPGA image on the 18 LVDS pairs and the PLL0 reference.

| # | Item | Grade | What it needs | Risk if wrong |
|---|---|---|---|---|
| 1 | LVDS input pair with 130 ohm termination (16 lanes, K3, H4) | TABLE | pad setting for both legs of a pair in the pin table and the bitstream writer | lanes read noise; seen in `lane_snap` |
| 2 | 1:4 input register with two clocks | FLOW + UNIT | cell for synthesis and packing, placement of both clocks at the pad, a simulation model. The order of the 4 bits in time is bit 0 first (SIMULATED on the original FPGA image); the word boundary on the chip is OPEN | step one works with any boundary; the wide record needs it from a unit |
| 3 | LVDS output (J6, K5) with output DDR register | FLOW | pad setting and the pairing of the two legs | no ADC clock, no lock: `link_status` |
| 4 | PLL0 reference from the pad K3 | FLOW + UNIT | the router refuses a pad clock into this reference today; allow the one route of the original FPGA image, arc for arc. That the PLL locks on it can only be read on a unit | no lock: `link_status`; the highest risk of the seven |
| 5 | PLL reference and feedback divider other than 1 | LATER | the encoding, read from the image of the second board; only that board uses 2 | - |
| 6 | 2.5 V outputs of 4 mA (set-up buses, some control lines) | TABLE | one pad class; its bits equal those of a 3.3 V class, so the bank voltage is a fact of the board (photo), not of the image | wrong level on a set-up bus: no set-up, no lock |
| 7 | Timing of the new pads and clocks | FLOW + UNIT | delay data for LVDS pads and the 1:4 register (today only 1.8 V single-rate pads have any), clocks from K3 in the timing analysis. The margin of a 500 Mbit/s lane is inside the pad and set by the PLL0 phases; only a unit shows it | bit errors on the lanes; seen in `lane_snap` with a steady input |

Order: 1, 3, 6 (tables), then 2 and 4, then 7. Item 4 decides whether the board can work at all.

## 8. Checks without a scope

| What | Check |
|---|---|
| Tool flow | the compare of section 7: 0 differing rows, or each one named with its cause |
| No contention | the emit fails when a ball of section 1 that is an input on this board is made an output (shown once by hand) |
| Capture | simulation with a ramp on the lanes in the lane format of the original FPGA image: the MCU bus reads every fourth sample |
| Clock plan | simulation with K3 stopped: 0xBE, 0x04, 0x05, 0x49 answer, a word leaves on T4, `link_status` bit 0 reads 0 |
| HDS307S untouched | the emitted design of the HDS307S is byte-equal |

Only a unit shows: the lock of PLL0 on K3, the lane margin, `slip` = 0, which input socket is on which lane group, lane R2, the word boundary of a lane, the K3 frequency. The order of the samples inside a lane word is SIMULATED: bit 0 first.
