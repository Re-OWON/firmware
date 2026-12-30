# 51 - The second LVDS board (HDS2202 models)

What the board of the HDS2202 models (`hds2202_ls`) needs on top of the [first LVDS board](50-lvds-board.md).
**A plan: nothing of it is built, and no such scope has been on the desk.** The grades are those of page 50.

## 1. Decisions

1. **The core keeps running on the 10 MHz input**, as on the first board. The sample clock comes from a clock chip with
   a reference of its own, so the two rates differ a little. The capture part evens that out in steps of one sample
   (section 3). Page 50 expected that the core has to move to the capture clock; for step one it does not.
2. **Step one gives 125 MSa/s per channel**: one sample of eight, through `AdcIn`. No block behind the capture part changes.
3. **Step two gives 500 MSa/s** with the [wide record](50-lvds-board.md#6-second-step-the-wide-record) of the first
   board: every second sample, four per clock. 1 GSa/s is step three.
4. **The clock chip is set up once after the FPGA is loaded**, before the first restart of the ADC, with the eight
   recorded words, sent twice.
5. **A new row shows the rate of the capture clock.** The rate is a GUESS on both boards, and one read settles it.

## 2. Clocks

| Fact | Grade, source |
|---|---|
| PLL0: reference K3 / J4, reference and feedback divider 2, outputs with dividers 2, 4, 8 | SEEN, `boards.md:84` |
| They are the bit clock (= K3), the pad word clock (K3 / 2) and the 125 MHz clock (K3 / 4) | SEEN, `boards.md:90` |
| K3 = 500 MHz, 1 Gbit/s per lane, 1 GSa/s per channel | GUESS, `boards.md:90` |
| No clock output on J6 / K5; else the balls are those of the first board | SEEN, `boards.md:33` |
| The reference of the clock chip lies between 14.3 and 28.6 MHz | from its data sheet, `boards.md:90` |

- **Can the own flow build it?** The bitstream writer takes both dividers as numbers (SEEN in its code). For the
  reference divider the values 1 and 26 have run on a chip; the value 2 has not, for either divider. The route from K3
  into PLL0 is item 4 of page 50, section 7: both boards need it, and it is not shown yet.
- **Is 500 MHz inside the known limits?** Not known. The timing data holds delays, setup and hold, but no highest
  frequency and no shortest pulse for a clock net, the PLL input or the 1:4 register. The only support is that the
  original image uses the same path. At 500 MHz only the pad registers may run; at 250 MHz only the pads and the 64
  flip-flops of section 3.

## 3. Capture part

Lanes, bit order and pad registers are those of the first board: 16 lanes, 1:4 registers, bit 0 first in time.
Two pad words make the 8 samples of a 125 MHz clock, the earlier word first (SIMULATED, `boards.md:64`).

```
16 lane pads (1:4, bit clock 500 MHz, lane_pad 250 MHz)
  -> pairing: two 64-bit words -> 128 bits on lane_word (125 MHz, same PLL)
  -> crossing: 8-entry store, written on lane_word, read on core
  -> pick: one sample of 8 per group; the pick moves by one sample when the clocks drift
  -> AdcIn: a, b
```

| Part of `fpga/scope/lvds_capture.py` | On this board |
|---|---|
| `SAMPLES = 4`, `WORD = 64` | a parameter of the class: 4 or 8 samples, 64 or 128 bits |
| Domain `lane_word` | stays 125 MHz. New in front: the domain `lane_pad` and the pairing |
| Store, Gray count, `lead`, clear, `link_up`, lock lost, `lane_check` | stay; the lane check then compares all 8 samples |
| `lane_pick` (0xE2) | [1:0] and the swap bit [2] stay, new [3] = second half of the word |
| `lane_snap` (4 rows, 64 bits) | shows the half that [3] names |
| `slip` | only for a drift that the pick cannot follow |
| New: `link_rate` (0xEF, R) | words of `lane_word` in 32,768 core clocks, limited to 65,535. 32,768 = the same rate, 0 = no clock. One count = 31 ppm |

**Drift.** Today `lead` leaving its range restarts the crossing: a jump of 2 or 3 words, here 16 or 24 ns. At a
difference of 40 ppm (GUESS, two usual oscillators) that comes every few hundred microseconds, so `slip` would always be
set. Instead the read position gets the sample as its lowest digit: while `lead` is off its middle, the position moves
by one extra sample (or one less) at most once in 256 clocks. That follows up to 488 ppm (calculated). A jump is
then 1 ns and comes about every 25 us at 40 ppm.

**What step one costs the user:**

- 125 MSa/s on an instrument sold with 1 GSa/s and 200 MHz. A signal above 62.5 MHz shows a wrong, lower frequency;
  the firmware has to state that limit for this model.
- A 1 ns step now and then inside a record, seen only when zoomed in on a fast edge. The time base is as exact as the
  10 MHz input.

## 4. Behind the capture part

**No block takes 4 samples a clock today.** Front end, low-pass, trigger and statistics take one sample per channel and
clock (`AdcIn`, `fpga/scope/iface.py:372`); the record store takes 4 bytes a clock at most (`RecElement` in the same file).

- **Step two**, 500 MSa/s: samples 0, 2, 4, 6 of each clock, a record of 32,768 samples = 65.5 us. The work in the core
  is the four points of page 50, section 6, shared with the first board.
- **Step three**, 1 GSa/s: the same number of samples, 32.8 us; all 16 RAMs written each clock, trigger compare on 8 positions.

From step two on, the drift step needs a shifter for whole words, and at 1 GSa/s a sample left out or doubled shows in a
100 MHz sine (10 samples per period). Whether the core then moves to the capture clock, as in the original image, is
decided before step three with `link_rate` of a real unit. The price: without K3 the core stands still, so the set-up
buses and the link rows would have to move to the 10 MHz side.

## 5. Clock chip

The 8V97051 hangs on S32: data E8, clock D8, frame line E7. In the order they are sent, twice in a row
(SIMULATED); the meaning is read with its data sheet:

0x02D0F087, 0x030C0006, 0x00400005, 0x002031FC, 0x0080801B, 0x0006B342 (reference divider 26), 0x00007FF9,
0x01F40000 (multiplier 1000; this word starts the lock).

**Order at start** (in front of step 2 of page 50, section 2):

1. The FPGA is loaded, `link_reset` is 1 and the core runs.
2. The firmware writes the 16 words to 0xE6 / 0xE7. Before each it waits until `link_status` bit 4 is 0: about 104 us
   per word, 1.7 ms in all.
3. It waits 10 ms. That is our own value, a GUESS: the chip's lock cannot be read, no ball for it is known.
4. It goes on with the start order of page 50. A restart of the ADC, also in the delay search, sends no word to the clock
   chip (SIMULATED: the recorded ADC start has none). Only after five failed starts are the 16 words sent once more.

- **ADC words that differ from the first board:** register 0x2A = 0x3C26 on both halves, and in 0x29 bit 13 is 0 on the half
  of T5 (SIMULATED). What the two do is unknown; they are sent as plain numbers.
- **Without the set-up** the ADC gets no sample clock, K3 stands still and PLL0 does not lock (GUESS). In our image the
  user sees the message of page 50 and the rest of the instrument works.
- **The words are sent as listed.** With the bus on the MCU's balls (bit 13 on A14, bit 14 on B15) the original image sends
  a written 0x0006B342 as 0x0006B342 on E8, and the 24-bit words on T4 unchanged too (SIMULATED on 1A8279E0 and
  6B9C037A). An earlier note of an exchange of bits 13 and 14 came from a simulation with these two balls exchanged.

## 6. Build steps

| # | Piece | Files | Check |
|---|---|---|---|
| 1 | Bit order of the set-up words, **also for the first board** | - | **done:** as written, section 5 |
| 2 | Tool flow: K3 into PLL0 with dividers 2, 2 and 2, 4, 8 | `fpga/boards/lvds_pads` | the built design decodes to the PLL settings and the route of the original image |
| 3 | Board package, board code 2, no J6 / K5; the PLL phases read from the original image | `fpga/boards/hds2202_ls/`, `fpga/common/clock_table.py` | the emit runs, the ball check of page 50 holds, the HDS307S text stays byte-equal |
| 4 | Capture part for 8 samples: pairing, drift step, `link_rate` | `fpga/scope/lvds_capture.py`, `fpga/scope/verify/lvds_capture/` | ramp at 0, +40, -40 and 600 ppm: only 1-sample steps up to 40 ppm, `slip` at 600; damages: pairing turned, step in the wrong direction; the 4-sample case passes unchanged |
| 5 | Rows 0xE2 [3] and 0xEF, link part with `lane_pad` | register tables, link part, page 46 | block tests; the capture block meets 8 ns and the pairing 4 ns |
| 6 | Firmware: clock chip words, waits, ADC words, 125 MSa/s as the highest rate | board table and link start of the firmware | host test of the word order against the record |
| 7 | Clock chip in the ADC model: K3 runs only after the eight words | `mcu/lvds-adc/src/` | words missing: K3 stands still and the firmware shows its message |
| 8 | Whole image against the original one | `mcu/lvds-adc/tests` | section 7 |

Step 2 comes first; 3, 4 and 7 can run side by side; then 5, 6, 8. All but 1, 2 and 7 wait for the first board's code.

## 7. Checks without a scope

The ADC model (`mcu/lvds-adc`) already has words of 8 samples and a sample clock of its own with a rate that can be set.
It has no S32 bus yet (step 7). Results have the grade MODEL.

| Subject | Check |
|---|---|
| Samples | same ramp into both images, 0 ppm: our record is every eighth sample of the original one, after one constant shift |
| Drift | 40 ppm: the same but for steps of one sample; `link_rate` reads the rate that was set, `slip` stays 0 |
| Lane check | pattern on: both masks 0; one lane a sample late: only its bit |
| Start | words, order and frame lines as in the record of the original firmware, no recorded pause shorter |

The model cannot show the lock of PLL0 on K3, the margin at 1 Gbit/s, or what the clock chip does.

## 8. Open points

| Point | Measurement that closes it |
|---|---|
| Frequency of K3 and the drift | `link_rate` on a unit |
| Reference of the clock chip (26 MHz is a GUESS) | the marking of the metal can beside it, on a photo |
| Does PLL0 lock at 500 MHz, and do the lanes hold 1 Gbit/s? | `link_status`, then the delay search on a unit |
| How long the clock chip needs to lock | time from the last word to a steady `link_rate` on a unit |
| What the 1 kHz square wave of ball D6 feeds | trace on a board |
| Which input socket is on which lane group; lane R2 | `lane_snap` on a unit with a signal on one channel |
