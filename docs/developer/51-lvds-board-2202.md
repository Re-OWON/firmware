# 51 - The second LVDS board (HDS2202 models)

What the board of the HDS2202 models (`hds2202_ls`) needs on top of the [first LVDS board](50-lvds-board.md).
**The board package, the capture part for 8 samples and the firmware part are built, with tests of their own. Not built
are the whole chip and the release (steps 8 and 9 of section 6): there is no image, and nothing has run on such a
scope.** What the first board built is used as it is: the route from K3 into PLL0, the link rows and the start of the
link. The grades are those of page 50.

## 1. Decisions

1. **The core keeps running on the 10 MHz input**, as on the first board. The sample clock comes from a clock chip with
   a reference of its own, so the two rates differ a little. The capture part evens that out in steps of one sample
   (section 3). Page 50 expected that the core has to move to the capture clock; for step one it does not.
2. **Step one gives 125 MSa/s per channel**, with one channel on as with two: one sample of eight, through `AdcIn`.
   No block behind the capture part changes.
3. **Step two gives 500 MSa/s** with the [wide record](50-lvds-board.md#6-second-step-the-wide-record) of the first
   board: every second sample, four per clock. 1 GSa/s is step three.
4. **The clock chip is set up after the FPGA is loaded**, before the first restart of the ADC, with the eight
   recorded words, sent twice, and again after every start that ends without a lock of PLL0 (section 5).
5. **The row `link_rate` (0xEF) shows the rate of the capture clock.** It exists on the first board. The rate is a
   GUESS on both boards, and one read settles it.
6. **The lane rule of the flow decides whether the chip is built.** With the lane windows of the
   designs routed so far it passes at 1 Gbit/s, by 0.059 ns (section 2).

## 2. Clocks

| Fact | Grade, source |
|---|---|
| PLL0: reference K3 / J4, reference and feedback divider 2, outputs with dividers 2, 4, 8 | SEEN, `boards.md:84` |
| They are the bit clock (= K3), the pad word clock (K3 / 2) and the 125 MHz clock (K3 / 4) | SEEN, `boards.md:90` |
| K3 = 500 MHz, 1 Gbit/s per lane, 1 GSa/s per channel | GUESS, `boards.md:90` |
| No clock output on J6 / K5; else the balls are those of the first board | SEEN, `boards.md:33` |
| The reference of the clock chip lies between 14.3 and 28.6 MHz | from its data sheet, `boards.md:90` |

- **Can the own flow build it?** The route from K3 into PLL0 is built and routed for the first board
  (`fpga/boards/hds2102_ls/pll_reference.py`); that PLL0 locks on it is shown only by a unit, for both boards. Left
  for this board: reference and feedback divider 2 and the three outputs with dividers 2, 4, 8, built in the pad test
  design and compared with the settings of the original image. The bitstream writer takes both dividers as numbers
  (SEEN in its code). For the reference divider the values 1 and 26 have run on a chip; the value 2 has not, for
  either divider.
- **Is 500 MHz inside the known limits?** Not known. The timing data holds delays, setup and hold, and a shortest
  period only for the RAMs, the FIFO and the multiplier: none for a clock net, the PLL input or the 1:4 register. No
  data sheet of the chip family is in the repository, so its figures for the global clock and the 1:4 input register
  are not read. The only support is that the original image uses the same path. At 500 MHz only the pad registers may
  run; at 250 MHz only the pads and the 196 flip-flops of section 3.

### Lane window at 1 Gbit/s

The flow's lane rule (`fpga/common/flow/lane_windows.py`) takes the worst setup and the worst hold over the 16 lanes
and both data edges from the pad report of a routed chip, less the band of the clock pieces that all lanes share. What
they leave of a lane bit must be at least two values of the delay search. The numbers below are those of the routed
chip of the first board, the same on all 8 seeds, because they depend on the balls and not on the placement. The pad
test design with the PLL0 settings of this board (`fpga/boards/lvds_pads_2202`) has the same numbers on its 3 seeds. No
whole chip of this board is routed yet, so that its lanes get the same ones is ASSUMED.

**The clock path from PLL0 to the lane pads**, read from the route of these 11 routed designs. They use different
global clock wires, but the pieces and their values are the same in all:

| Piece (name in the timing data) | ns, rising clock edge | ns, falling clock edge | Lanes |
|---|---|---|---|
| `pllclk_vpmx`: PLL0 to the middle of the chip | 0.575 to 0.662 | 0.580 to 0.668 | one wire for all 16 |
| `vpmx_vtk` | 0.270 to 0.274 | 0.270 to 0.274 | one wire for all 16 |
| `vtk_hpspx` | 0.637 to 0.718 | 0.635 to 0.719 | not one wire for all |
| `hspx_vpbx` | 0.164 to 0.271 | 0.160 to 0.266 | not one wire for all |
| `vpbx_gclk`, only at `lane_a0` and `lane_b7`, the balls at the two ends of the bank | 0.142 | 0.172 | these two |
| Sum, 14 lanes | 1.646 to 1.925 | 1.645 to 1.927 | |
| Sum, `lane_a0` and `lane_b7` | 1.788 to 2.067 | 1.817 to 2.099 | |

**The 0.691 ns that the rule counts** (setup -0.445 on `lane_a1` plus hold 1.227 on `lane_a0` less 0.091):

| Part | ns | Where the number comes from | How sure |
|---|---|---|---|
| Input register: setup -0.170 of a falling data edge plus hold 0.178 of a rising one | 0.008 | speed model of the chip maker's tool, input register of the pad | table value; it is the entry of the 1:2 register, ASSUMED for the 1:4 register, for which the maker's tool lists no check |
| Input buffer, ball to register: a falling data edge is later than a rising one (1.315 against 1.050, 1.370 against 1.094) | 0.265 to 0.276 | speed model, LVDS input buffer | table value; the same in every unit, no search removes it |
| Input buffer: lowest to highest value of one edge | 0.044 to 0.055 | the same entry | table value; all cell entries have this band of 4 %. Whether it is a difference between units or inside one chip is not stated |
| Bit clock, 14 lanes: lowest to highest value of the path (0.282) less the band of the two pieces that all lanes share (0.091) | 0.191 | speed model, pieces read from the route | table values. What the band stands for is not stated |
| Bit clock: the piece more of `lane_a0` and `lane_b7` | 0.172 | the same, falling clock edge | table value; bound to the two balls, so no placement changes it |
| Sum | 0.691 | | |

The two buffer rows together are the 0.320 ns of the pad report (1.050 to 1.370). So 0.172 ns are a difference
between lanes, about 0.28 ns lie inside every single lane, and 0.24 ns are bands whose meaning is not known.

The shared pieces are one wire for all 16 lanes: it cannot be early for one lane and late for another, so the search
removes its band whatever it stands for. The band is 0.091 ns for a rising and 0.092 ns for a falling clock edge; the
rule takes off the smaller one.

**What a bit of 1.000 ns leaves.** 0.309 ns, that is 2.5 values of the search if its 8 values are one bit; the limit
is 0.250 ns (2 values). **With K3 at 500 MHz the lane rule passes by 0.059 ns** (calculated with the rule's code on the
pad reports of all 11 designs; at 250 MHz, the rate of the first board, it leaves 1.309 ns of 2.000 ns). If every band
is a difference between units (GUESS), about 0.45 ns are used and 0.55 ns are left.

**The one change is done: the numbers that the rule reads, not its limit.** The pad report (`prjeagle.sta.analyze --io`)
has a line `IOREG EDGES` per lane with the window of each data edge and the band of the shared clock pieces. Before, the
rule counted 0.811 ns: 0.091 ns more for the shared pieces, and 0.029 ns because it paired the buffer delay of a rising
data edge with the hold of a falling one (0.207 instead of 0.178). A pad report without these lines fails the seed.

- **Not the phases:** a phase of PLL0 moves all lanes at once, which is what the search does. That the hold of 1.227 ns
  is longer than a bit asks for no other phase either, as long as the 8 values of the search cover one bit of this
  board (SAID for an HDS2202S, page 50).
- **Not the placement:** the lane lines are the same on 8 seeds, and the balls are given by the board.
- **In reserve:** the input delay element of the two end pads could take back their 0.172 ns. The flow has no timing
  data for an LVDS pad with that element; they would have to be learned from the maker's tool first.

Not in any of these numbers: the duty cycle of the bit clock (both edges take data), jitter of PLL0 and of the clock
chip, and the differences between the lanes in the ADC and on the board. The part that is left has to cover them, and
only a unit shows whether it does. The original image runs the same pads at this rate if K3 is 500 MHz (GUESS).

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
| `lane_pick` (0xE2) | [2], the swap of the two groups, stays. New [3]: the half of the word that `lane_snap` shows. [1:0] have no function here: the drift step owns the sample position |
| `lane_snap` (4 rows, 64 bits) | the store keeps 8 whole words of 128 bits; the rows show the half that [3] names |
| `slip` | only for a drift that the pick cannot follow |
| `link_rate` (0xEF, R) | as on the first board: words of `lane_word` in 32,768 core clocks. `lane_word` stays 125 MHz, so 32,768 = the same rate and the 16 bits fit. 0 = no clock, one count = 31 ppm |

**Pairing.** `lane_pad` (250 MHz) and `lane_word` (125 MHz) are two outputs of PLL0 on two global clock buffers. Every
second edge of `lane_pad` is one of `lane_word`, 0.5 ns apart: output C1 has fine phase 4 against C2. Which of the two
clocks that makes the late one is not proven, so nothing crosses at such a common edge, and no store lies between:

| Step | Clock | Room on each side |
|---|---|---|
| `word_turn` changes at every edge | `lane_word` | |
| `turn_seen` takes it, `turn_before` keeps the one before, `near_common` = the two differ | falling edge of `lane_pad` | 2 ns - 0.5 ns = 1.5 ns |
| `load_pair` takes `near_common` | `lane_pad` | half a clock, 2 ns, inside one clock |
| `pair` (128 bits) takes the last two pad words, only with `load_pair`: at the edge between two edges of `lane_word` | `lane_pad` | |
| the word register takes `pair` | `lane_word` | 4 ns - 0.5 ns = 3.5 ns |

The edge is found again in every word, so there is no state that could keep a wrong one after a clock that stopped. These
are 196 flip-flops at 250 MHz: 64 for the pad word before, 128 for `pair`, and the four single bits. That the
fabric can clock registers at 250 MHz has one support: the original image writes small memories on this clock (SEEN).

The board's `crossings.py` has a row for each direction (`EDGE_BETWEEN`, 128 paths; `FALLING_EDGE`, one path), and
`fpga/common/flow/cross_bound.py` judges every end point after place and route: setup time and the spread of the capture
clock included the data change at least the room above before the edge that takes them, and hold time and that spread
included at least that much after the edge before. It also fails a bit that does not come straight from a register with
a clock enable made on `lane_pad`, and a turn bit taken at the rising edge. The half clock from `near_common` to `load_pair`
is a path inside `lane_pad`: the setup result of the timing analysis (`sta.txt`) gives it 2 ns. Not in the rule: the jitter
of PLL0, its duty cycle, which moves the falling edge, and a difference between its two outputs beside the phase numbers.

Place and route does not hold the two crossings to a number: the router's timing analysis gives a period only to paths
inside one clock net. A seed whose routed paths miss a limit stops at the check above.

**Drift.** Today `lead` leaving its range restarts the crossing: a jump of 2 or 3 words, here 16 or 24 ns. At a
difference of 40 ppm (GUESS, two usual oscillators) that comes every few hundred microseconds, so `slip` would always be
set. Instead the read position gets the sample as its lowest digit: while `lead` is off its middle, the position moves
by one extra sample (or one less) at most once in 256 clocks. That follows up to 488 ppm (calculated). The core
sees the place of the ADC only in whole words (the write count), so nothing moves until a word of drift has passed:
then 8 single steps of 1 ns follow, 256 clocks (2 us) apart, at 40 ppm about every 25,000 clocks (200 us). In between
the time base runs at the rate of the core, so it is off by up to a word and a little: the bench shows a span of
9.7 ns with the ADC 40 ppm fast and 7.7 ns with it slow. The first board has the same cause with 4 samples a word and
no step: with two clocks of different rate its error grows to 2 or 3 words, 16 or 24 ns, before the restart. The
bench (section 6) runs: 28 steps in 100,000 clocks at 40 ppm, none of them more than one sample, and `slip` at
600 ppm. The step helps only if the reference of the clock chip is 26 MHz (GUESS): with 25 MHz the rates differ by
3.8 %, no step follows that, and `link_rate` shows it at the first read.

**One channel on.** On the first board `solo` gives two samples of one group in a clock, s and s + 2. Here the second
one would be s + 4, which lies in the next word for the upper half of the positions, and the drift step moves s all
the time. So on this board `solo` only chooses the group, `b` carries no second sample, and the firmware never sets
interleave: 125 MSa/s is the highest rate with one channel too. The bench shows it: CH2 alone holds the ramp of its
own group.

**Snapshot.** Two reads of one snapshot, with [3] = 0 and [3] = 1, give 64 samples in a row of every lane, 64 ns. The
test pattern turns over every fifth sample, so the three cases late, stuck and noisy lane stay apart as on the first
board. A drift step over a word border while the snapshot is taken leaves one word out or doubles it.

**What step one costs the user:**

- 125 MSa/s on an instrument sold with 1 GSa/s and 200 MHz. A signal above 62.5 MHz shows a wrong, lower frequency;
  the firmware has to state that limit for this model.
- A burst of 8 steps of 1 ns, 2 us apart, each time the two clocks have drifted by a word: at 40 ppm (GUESS) about
  every 200 us, so also inside a record. The first burst after a start is shorter, 3 or 4 steps. Seen only when zoomed in
  on a fast edge, which can stand up to 10 ns off its place. Over a longer time the time base is as exact as the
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

The 8V97051 hangs on S32: data E8, clock D8, frame line E7. A word of 32 bits leaves high bit first. The frame line is low
for the whole word; the data changes at the falling clock edge and a bit is taken at the rising one (SIMULATED, all
of it in [set-up buses](../reverse-engineering/devices/boards.md#6-set-up-buses-of-the-lvds-boards)).

The words in the order they are sent, twice in a row (SIMULATED); the meaning is read with its data sheet:

0x02D0F087, 0x030C0006, 0x00400005, 0x002031FC, 0x0080801B, 0x0006B342 (reference divider 26), 0x00007FF9,
0x01F40000 (multiplier 1000; this word starts the lock).

**Order at start** (in front of step 2 of page 50, section 2):

1. The FPGA is loaded, `link_reset` is 1 and the core runs.
2. The firmware writes the 16 words to 0xE6 / 0xE7. Before each it waits until `link_status` bit 4 is 0: about 104 us
   per word, 1.7 ms in all.
3. It goes on with the start order of page 50, which waits up to 500 ms for the lock of PLL0. The lock of the clock
   chip itself cannot be read (no ball for it is known); the lock of PLL0 on K3 stands for it, so no wait of its own
   is a design value.

**When the words are sent:** at every whole start of the link (`restart()` and `retry()` of the firmware's
link start) and after a start that ends without a lock of PLL0. No lock is what a clock chip without its set-up looks like. A start
that ends with a bad lane check sends none, and so does a restart of the ADC in the delay search (SIMULATED: the
recorded ADC start has none).

**Sleep.** This board has no clock output on J6 / K5, so `sleep` bit 0 (0xB9) has no function here: the clock chip
and the sample clock keep running. For a sleep the firmware writes `link_reset` = 1 and puts R7 and P7 to the levels
that the original app leaves with the ADC off (0xE0 [2] and [3] = 1). Whether that lowers the current of the ADC is
not known: the roles of the two lines are not known. After a wake it sends the clock chip words and does the whole
start.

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
| 1 | Done: lane windows per data edge and without the shared clock pieces (section 2) | the timing tool that writes the pad report, `fpga/common/flow/lane_windows.py` | the lane lines of the first board's chip leave at least 0.250 ns of 1.000 ns; its own result at 2.000 ns stays a pass |
| 2 | PLL0 with reference and feedback divider 2 and outputs 2, 4, 8 in the pad test design | `fpga/boards/lvds_pads/`, `fpga/common/flow/link_pll_test.py`, the bitstream writer | the built design decodes to the PLL0 settings of the original image: no differing row, or each one declared |
| 3 | Board package, board code 2: derived from `hds2102_ls`, without J6 / K5 and the domain `adc_out`, with the domain `lane_pad` | `fpga/boards/hds2202_ls/` | the emit runs, the ball check of page 50 holds, the emitted text of the HDS307S and of `hds2102_ls` stays byte-equal |
| 4 | Capture part for 8 samples: pairing, drift step, the `solo` rule | `fpga/scope/lvds_capture.py`, `fpga/scope/verify/lvds_capture/` | ramp at 0, +40, -40 and 600 ppm: only 1-sample steps up to 40 ppm, `slip` at 600; CH2 alone holds its group; planted faults found: pairing turned, step in the wrong direction; the text of `hds2102_ls` stays byte-equal |
| 5 | ADC model with the S32 bus and the clock chip: K3 runs only after the eight words | `mcu/lvds-adc/src/`, `mcu/lvds-adc/tests/` | words missing: K3 stands still |
| 6 | Firmware for board code 2: its line in the board table, one row module for both link boards, the clock chip words (section 5), the ADC words, 125 MSa/s as the highest rate, interleave never set | board table and link start in `mcu/fpgamap/src/`, `mcu/regs/src/` | host test of words and order against the record of the original firmware; the sizes of the HDS307S and HDS2102 firmware do not change |
| 7 | Rows and link block: 0xE2 [3], the snapshot of 128-bit words with the half chosen at the read side, no fixed word width in `link.py`, the rule for `lane_pad` to `lane_word` | `fpga/scope/link.py`, `fpga/scope/rows_link.py`, `fpga/scope/link_pads.py`, the board's `crossings.py`, page 46 | block tests; the crossing rule finds its planted fault |
| 8 | Whole chip, 8 seeds | the build host | at least one seed passes the flow with the lane rule of step 1; its pads equal those of the original image; section 7 on the built image |
| 9 | Release and installer for `hds2202_ls`: package for the tags HDS2202_LS, HDS2202S_LS, HDS2202SE_LS | `installer/`, the release tools | an image of another board is refused; `report.txt` has the section `ADC link` with 0xE1 and 0xEF; the full install is open for these tags with the image of step 8 and the warning text of the first board |

Steps 1, 2, 4, 5 and 6 need nothing from each other; 3 follows 2, 7 follows 4; 8 follows 1, 3, 5 and 7; 9 follows 6 and 8. No step waits for
code of the first board. The first report of an HDS2102 owner is read before this board's image is announced: the two
boards share the lock of PLL0 over the K3 route, the pad classes, the levels of the set-up buses and the delay of the
ADC, and a fault that the report shows is cured on both.

## 7. Checks without a scope

The ADC model (`mcu/lvds-adc`) has words of 8 samples, a sample clock with a rate that can be set, and the clock chip on
S32 (step 5 of section 6): K3 stands still until all eight registers of the chip were written. The model records the
words and does not judge their values. Results have the grade MODEL.

| Subject | Check |
|---|---|
| Samples | same ramp into both images, 0 ppm: our record is every eighth sample of the original one, after one constant shift |
| Drift | 40 ppm: the same but for steps of one sample; `link_rate` reads the rate that was set, `slip` stays 0 |
| Lane check | pattern on: both masks 0; one lane a sample late: only its bit |
| Start | words, order and frame lines as in the record of the original firmware, no recorded pause shorter |

The model cannot show the lock of PLL0 on K3, the margin at 1 Gbit/s (section 2), or what the clock chip does.

## 8. Open points

| Point | Measurement that closes it |
|---|---|
| Frequency of K3 and the drift | `link_rate` on a unit |
| Reference of the clock chip (26 MHz is a GUESS) | the marking of the metal can beside it, on a photo |
| Does PLL0 lock at 500 MHz, and do the lanes hold 1 Gbit/s? | `link_status`, then the delay search on a unit; the flow's part is the lane window of section 2 |
| The time of one value of the ADC's delay: 1/8 of a bit of this board, or a fixed time | the installer's sweep of all 8 values on a first board, good or not per value ([page 50](50-lvds-board.md#2-clock-plan)) |
| What R7 and P7 do, and what a sleep saves | current of a unit with the two levels |
| What the 1 kHz square wave of ball D6 feeds | trace on a board |
| Which input socket is on which lane group; lane R2 | `lane_snap` on a unit with a signal on one channel |
