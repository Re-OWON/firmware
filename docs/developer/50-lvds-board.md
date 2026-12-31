# 50 - LVDS board: design

Some other handheld scopes of OWON carry the same FPGA and MCU but an ADC that sends its samples over LVDS lanes
(update tags ending in `_LS`). This page is the design of an FPGA image of our own for the first of these boards,
the one of the HDS2102 models (package name `hds2102_ls`). **The image is built and passes every check of the build, and a release
has a file for this board, `reowon-hds2102_ls-update-….upp`. Nothing has run on such a scope.** The page fixes the decisions that the code has to follow, and says for each fact how well it is known.
Which models these are, their update files, bootloaders and what the original app sends on them:
[Other OWON devices](../reverse-engineering/devices/index.md) and
[Firmware of the devices](../reverse-engineering/devices/firmware.md).

**Open until a scope shows it:** that PLL0 locks on the clock of K3, how much margin the
lanes have, and which delay setting of the ADC is the right one.

**If you own such a scope:** make a backup with the [installer](https://github.com/Re-OWON/installer/blob/HEAD/INSTALL.md) and
send us its `report.txt` as an [issue on GitHub](https://github.com/Re-OWON/firmware/issues). A backup writes nothing to the scope.

- **Grades:** SEEN = read from the decoded original FPGA image for this board (pad directions, pad settings, clock
  routes). SIMULATED = seen in a simulation of that image. MODEL = seen in a simulation with our own model of the ADC
  (section 8); it shows that a design reads the lane format, not what the chip does. SAID = one other project's word,
  not checked here. GUESS = concluded, not proven. OPEN = not known; the line says what settles it.
- **Set-up words:** the firmware may send the words of the ADC and of the clock chip as plain numbers. A word whose
  meaning is not known is called that here and gets no register name of our own; a suspected meaning has the grade GUESS.
- **Not in this page:** the list of the set-up words (the page says where they go, not their values; it speaks of one
  word only, the delay word of section 2),
  the relay and gain lines of the front end beyond their order and channel (section 4), the boards with 9 lane pairs (models `HDS2102_1`).
- **Kept from the HDS307S:** MCU bus, 10 MHz clock input T7, display, generator DAC data, the whole core (`top.py`)
  and every row of the [register map](46-register-map.md) that this page does not name.

## 1. What differs on the board

| Subject | HDS307S | LVDS board | Grade |
|---|---|---|---|
| ADC data | 16 single-ended inputs, one sample per channel and clock | 16 LVDS pairs (130 ohm termination in the pad), each lane one bit of the sample: lanes B3 B2 C1 C3 D3 E2 F2 G3 = bits 0 to 7 of group A, H2 J3 K2 L3 M2 N3 P2 R2 = bits 0 to 7 of group B | SEEN |
| Samples per lane | - | 4 per word clock, bit 0 first in time | [lanes of the LS groups](../reverse-engineering/devices/boards.md#lanes-of-the-two-ls-groups) |
| ADC clock | the FPGA sends it (F1, H3) | the FPGA sends a clock on the LVDS outputs J6 and K5 and receives the capture clock from the ADC side on the pair K3 / J4 | SEEN; 500 MHz out: SEEN (PLL3 output 1 has divider 1 on the 500 MHz oscillator; 10 MHz on ball T7 taken as given); 250 MHz back: GUESS |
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
dividers of 2 in the PLL, and a 125 MHz clock carries 8 samples per channel. It gets a package of its own: [plan of the second board](51-lvds-board-2202.md), which also replaces what section 2 says about the clock of its core, and says what a lane bit of 1 ns leaves for the search below.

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
| ADC clock out | PLL3 C1 | the LVDS output pads J6, K5 and nothing else; held low by `sleep` bit 0 (0xB9), see below |
| `lane_fast`, `lane_word` | PLL0 from K3 | the 16 lane pads and the write side of the crossing (section 3), nothing else |

**Sleep of the ADC clock.** The firmware never puts this ADC to sleep: it does not write row 0xB9. In the FPGA, `sleep`
bit 0 = 1 stops J6 and K5 by the reset of their two pad registers, from one register of the `core` clock, so the first and
the last pulse may be shorter than the others; the clock runs from power-up, and `link_reset` does not stop it. A firmware
with a sleep would write `link_reset` = 1 before it sets the bit, and do steps 2 to 5 of the start below after it clears it.

**Rows that answer while K3 has no clock:**

| Row | Why it answers |
|---|---|
| 0xBE `image_id`, 0x49 `fpga_ready`, 0x4A `pll_lock_lost` | strobe path of `pads.py`, no clock at all |
| 0x04 `map_rev`, 0x05 `image_kind` with the board code, 0x06 `build` | facade, `core` |
| 0xE0 to 0xEF, link and set-up rows (section 5) | board package, `core`; the lane rows 0xE9 to 0xEE and `link_rate` (0xEF) read 0 |
| every other row of the [register map](46-register-map.md) | `core` |

**Decision 2: `fpga_ready` (0x49) does not wait for the link.** On this board bit 0 = the core has left its reset
and PLL3 is locked. The lock of PLL0 is in `link_status` (0xE1) and stays visible in 0x4A bit 2; 0x4A bit 0 (lock
lost) counts PLL3 only. Else a board without a capture clock would look like a dead image to the boot check.

**Order at start** (firmware):

1. FPGA loaded: PLL3 locks, the core is released, 0x49 reads 1. `link_reset` is 1 from power-up: PLL0 and the 16 lane
   registers are held in reset, the capture part hands the core a constant.
2. The MCU checks 0xBE, 0x04, 0x05 and writes 0xE, 0x1, 0x2 to `link_ctl` (section 5), each value twice: ADC off, ADC on
   with ball R5 at 0 and the link in reset, both released (R5 at 1). Then it sends the set-up words (section 4) with the
   test pattern of the ADC on; `link_reset` is 0 while they go out. This is the order of the original app (section 4).
   No unit is here, so the seen order is the only evidence there is. The early release of PLL0 does no harm: the link
   counts as up only after the lock has stood for 2,048 core clocks (section 3), and step 4 clears what was counted
   before.
3. The MCU waits 152 ms after the last word and reads `link_status` until bit 0 (lock) is 1, with a time limit. On the
   limit the scope part stays off with a message; the rest of the instrument works. The original app's pauses are not
   known: every pause here is a GUESS.
4. After the lock the crossing starts. The MCU writes `cmd_lane_clear`, which also clears lock lost and slip of the time
   the words took, waits 1 ms and reads the lane check (below).
   Not good: a failed start (step 6), steps 2 to 4 again.
5. Good: the MCU switches the test pattern off and samples reach the core.
   Until then the scope part stays off: no acquisition starts and no trace is drawn, also after a key has cleared the
   message.
6. `link_status` bit 1 (lock lost) or bit 2 (slip) set later: the MCU repeats 2 to 5 from the first value 0xE on. A
   link that is lost before it was up for 10 s counts as a failed start, as a bad lane check does. After nine failed
   starts in a row a message comes, as in step 3, and the firmware starts the link no further by itself; RUN starts it
   again with a new count. The last failed start, also the one of step 3, leaves `link_ctl` at 0x2: the ADC stays powered
   until RUN or power-off, so that its rows can be read, and the firmware touches none of them any more. A record held in
   STOP stays on the screen all the while, also at that RUN. A link lost later starts a new count.

Both clocks of the crossing come from the 10 MHz input on this board (PLL3 sends the ADC clock, the ADC returns the
capture clock), so they have the same rate and an unknown but fixed phase. GUESS until a unit shows `slip` = 0
over minutes. On the second board the clock chip (8V97051) needs a reference between 14.3 and 28.6 MHz with the
original set-up words (its data sheet), so it does not run on the 10 MHz: this plan does not hold there, and the core has
to move to the capture clock. Which frequency the reference has is OPEN (board photo).

**Settings of PLL0 against the original FPGA images.** Both columns "original" are read from the decoded image of that
board; an output is written divider / coarse phase / fine phase. The HDS307S comes first as a check of the decode: its
scope runs with our values, and every loop setting and every output that both images use reads the same as ours. `link_pll_test.py`
(`fpga/common/flow/`) holds the last column against `clock_params.py` of the board.

| Setting | HDS307S original | HDS307S ours | LVDS original | LVDS ours |
|---|---|---|---|---|
| `FIN` MHz (not in an image; from the clock plan) | 125 | 125 | 250 (GUESS) | 250 |
| `REFCLK_DIV` `FBCLK_DIV` | 1 1 | 1 1 | 1 1 | 1 1 |
| `FEEDBK_PATH` | output 0 over a global clock | same | output 0 over a global clock | CLKC0_EXT |
| `CLKC0` feedback | 8 / 7 / 0 | 8 / 7 / 0 | 4 / 3 / 0 | 4 / 3 / 0 |
| `CLKC1` | 8 / 7 / 0 | 8 / 7 / 0 | 8 / 7 / 0, no load | off |
| `CLKC2` `lane_fast` | 8 / 7 / 0 | off | 4 / 3 / 0 | 4 / 3 / 0 |
| `CLKC3` `lane_word` | 8 / 7 / 0, no load | off | 8 / 7 / 0 | 8 / 7 / 0 |
| `CLKC4` | off | off | 16 / 15 / 0 | off |
| `ICP_CURRENT` (charge pump) | 13 | 13 | 13 | 13 |
| `KVCO` | 4 | 4 | 4 | 4 |
| `LPF_CAPACITOR` `LPF_RESISTOR` (loop filter) | 1 2 | 1 2 | 1 2 | 1 2 |
| `GMC_GAIN` `GMC_TEST` | 6 15 | 6 15 | 6 15 | 6 15 |
| `FREQ_LOCK_ACCURACY` | 2 | 2 | 2 | 2 |
| `DPHASE_SOURCE` `PLLRST_ENA` | ENABLE ENABLE | ENABLE ENABLE | ENABLE ENABLE | ENABLE ENABLE |
| `STDBY_ENABLE` `SYNC_ENABLE` | DISABLE DISABLE | DISABLE DISABLE | DISABLE DISABLE | DISABLE DISABLE |

- The oscillator of PLL0 runs at 1000 MHz on both boards (125 x 8, 250 x 4), and the original images use the same loop
  settings on both. So the values taken over from the HDS307S are the original ones of this board too (SEEN). What each
  loop setting does is in no vendor document that this project has; the user guide of the vendor tool only says that the
  tool derives them from a bandwidth choice.
- Outputs 1 and 4 stay off: output 1 has no load in the original, output 4 clocks a second re-timing stage that our
  crossing (section 3) does not have.
- Reset: a register that the MCU writes, on both sides (the original: 0xF9 bit 0; ours: `link_reset`).
- Phase step inputs: open in the original of this board, tied to 0 here. The original connects no step clock, so it never
  steps a phase of PLL0. The original ties `load_reg` to 0; ours leaves it open, as the running HDS307S does.

**Decision 4: the capture phase is searched in the ADC, not in the FPGA.** PLL0 has no phase stepper here, also not
as a second axis of the search: rows 0xB0 / 0xB1 of our register map (0xD0 / 0xD1 in OWON's images) are absent (read
0, writes ignored), and the phases of `lane_fast` and `lane_word` against K3 are constants of the board package. What
moves is the ADC: its register 0x29 (a word on S24, not a row of the FPGA) holds two delays of 8 steps each.

The flow checks the spread of the lanes after each route: the worst setup and the worst hold over all 16 lanes must
leave at least two values of the search (0.5 ns if the 8 values cover one lane bit). On the pad test design 1.19 ns of
2.0 ns are left for the ADC and the board.

**How long one value of the delay is has two readings**, and the search of this board depends on it:

- *The 8 values are one lane bit of the board* (0.25 ns here). Then every position of the clock against the lanes is
  in reach and the search finds the window wherever the constant phases put it.
- *A value is a fixed time.* The line "repeats after 8 steps" was seen on an HDS2202S, where a lane bit is 1 ns: a
  value is then 0.125 ns, and the 8 values are half a bit of this board. With the second delay held at 0 the search
  then may find no window, or only its edge.

Which one holds is shown by one sweep on a unit: the installer tries all 8 values and records good or not for each,
also after the first good one. A row of good values that wraps around is the first reading; good values at one end
only, or none with PLL0 locked and no lane in step, is the second. For the second reading the next search is the
second delay, then the constant fine phase below.

Why no stepper beside it:

- A stepper would move what the delay of the ADC moves: the capture clock against all 16 lanes at once. Neither moves
  one lane against another. Our place and route gives other lane delays than the original image has; the part that
  all lanes share shifts the window and the search finds it, the spread between the lanes narrows it and only place
  and route can change that.
- The original app finds its window with the 8 values alone, with every setting of PLL0 equal to ours (table above).
- The stepper of the HDS307S (`fpga/common/clocks.py`) steps one output. Here two outputs would have to move, one
  step of 125 ps at a time, so between two steps `lane_fast` and `lane_word` stand 125 ps apart. Whether the 1:4 pad
  register keeps its word through that is not known. Each `link_reset` also puts PLL0 back to its start phase, so
  every restart of the search would have to walk the steps again.

If this is wrong, the scope part stays off with a message after nine starts, or the lane check fails at some starts, and
the rest of the instrument works. The section `ADC link` of the installer's `report.txt` then holds the last delay tried
(second line of `FPGA?`) and the lane check rows; [section 8](#which-reading-tells-which-fault) says how to read them.
Then the first change is the constant fine phase of outputs C2 and C3 in `clock_params.py`, both by the same count
(1 = 125 ps, 4 = a quarter of a lane bit): a new image without new logic. The stepper comes only when no
constant gives a window of at least 2 values. It needs rows 0xB0 / 0xB1 on this board, a select that takes C2 and C3 in
turn, a step clock from `core`, and a firmware walk after every lock.

| Fact | Grade |
|---|---|
| The original app tries the 8 values of a delay and takes the middle of the good ones | SEEN (app) |
| The original image leaves the step clock and the step inputs of PLL0 open: it never steps | SEEN |
| One step of PLL0 is 1/8 of its oscillator period, 125 ps; a lane bit (2 ns) is 16 steps | SEEN (simulation model of the chip maker) |
| The 8 values of a delay cover one whole lane bit of this board | GUESS (from the line "repeats after 8 steps" below, which was seen on a board with a bit of 1 ns: the two readings above) |
| The good values belong to one FPGA image and its paths; another image has other ones | SAID |
| Only the difference of the two delays counts, and it repeats after 8 steps | SAID |
| A delay changed while the ADC runs leaves some lanes one sample off in about one of five tries; only a whole new start of the ADC cures it | SAID |
| With the test pattern on, all 8 lanes of a group turn over together, every fifth sample | SAID |

Which values are good belongs to the FPGA image. The firmware takes the first delay from the order 0, 4, 2, 6, 1, 5, 3,
7; the second one stays 0. Each try is a whole start; no delay is written into a running ADC.

1. The first start after power-on uses 0.
2. A start whose lanes are not in step, and a link that is lost, take the next value for the next start. A start without
   a lock keeps its value.
3. The first value with a good lane check stays until power-off or until the link is lost. The firmware does not look for
   the middle of the window and stores no value.
4. After nine failed starts in a row the scope part stays off with a message; RUN goes on with the next value. Nine is one
   more than there are values: the value of the first start, lost early, is tried once more as the ninth. A value that is
   lost early in a later start is found again by RUN, not by itself. `FPGA?` names the delay in use in its second line.

**The lane check** judges a step. It runs in the capture part on every sample of both groups, on `lane_word`:

- Per group a mask of 8 bits (rows `lane_align_a`, `lane_align_b`). Bit k is set when lane k XOR lane 0 of the group
  changed from one sample to the next, and stays set until the clear. Bit 0 always reads 0.
- Per group one bit "lane 0 toggled": lane 0 changed from one sample to the next. Without it a group of dead lanes
  would read as good.
- `cmd_lane_clear` clears both masks and both bits; `link_reset` = 1 does the same. Only words after the clear count.
- Good = both masks 0 and both toggle bits 1, read 1 ms after the clear with the test pattern on.

The original image has a pattern check too, register 0x3C: with a good pattern it falls from 3 to 0 after 0.54 s, with a
wrong bit or a late lane it stays 3 (SIMULATED on 6B9C037A). Our image has no such register; the masks answer after 1 ms.

The check needs pattern bytes that are complements in all 8 bits (0x3A and 0xC5, for example): then all lanes turn
over together and keep their XOR. A lane whose bit is equal in both bytes never turns while lane 0 does, so its mask
bit would read 1 on a good link; with lane 0 the toggle bit would stay 0. The check itself holds no constant of the pattern. It names the lane that is off and sees a lane that is one sample late. It does not see the same shift on
all lanes of a group (no harm: the stream has no frame, section 7 item 2) and not a shift between the two groups,
which is a time offset between the channels: OPEN until a unit with one signal on both sockets. An inverted lane, two
exchanged lanes, a wrong order of the 4 bits of a word and exchanged groups pass the check too: only `lane_snap` shows them. With a normal signal
the masks are not 0; the rows mean something only while the pattern is on.

**Outputs of PLL3 against the original FPGA images.** Read and written as in the table of PLL0; `link_pll_test.py`
holds the last column here too. The loop settings of PLL3 are equal in all four columns.

| Output | HDS307S original | HDS307S ours | LVDS original | LVDS ours |
|---|---|---|---|---|
| `CLKC0` feedback, 10 MHz | 50 / 49 / 0 | 50 / 49 / 0 | 50 / 49 / 0 | 50 / 49 / 0 |
| `CLKC1` | 4 / 3 / 0 | off | 1 / 1 / 2, clock for J6 / K5 | 1 / 1 / 0 |
| `CLKC2` pad of the pixel clock | 77 / 18 / 2 | 77 / 18 / 2 | 77 / 37 / 4 | 77 / 18 / 2 |
| `CLKC3` `core` | 4 / 3 / 0 | 4 / 3 / 0 | 4 / 3 / 0 | 4 / 3 / 0 |
| `CLKC4` `lcd` | 77 / 76 / 0 | 77 / 76 / 0 | 77 / 76 / 0 | 77 / 76 / 0 |

The oscillator of PLL3 runs at 500 MHz, so a coarse step is 2 ns and a fine step 0.25 ns.

**Decision 5: the clock for J6 / K5 keeps fine phase 0; the 0.5 ns of the original are not taken over.** The phase
of output C1 is a phase against the other outputs of PLL3, so against `core`. The ADC has no second clock to compare
with: its samples, the lanes and K3 all move with J6 / K5. In our image two things stand between `core` and that clock,
and neither reads 0.5 ns. The samples come back through the 8-entry store (section 3), which starts half a store apart:
4 words, 32 ns, on each side. The sleep bit goes to the reset of the two pad registers and to no data input ("Sleep of the
ADC clock" above), so no flip-flop samples it on this clock; the phase only changes how short the first and the last pulse
are, and the ADC is set up again after a sleep anyway. Why the original has the value is not known; it belongs to the paths of
that image as its delay values do.

If this is wrong, `link_status` bit 2 (slip) is set again after a good start, and the scope part restarts its link in a
loop. The section `ADC link` of `report.txt` shows it: it reads rows 0xE1 and 0xEF every 0.5 s for 20 s. A loop slower
than that is missed. Then output C1 gets fine phase 2 in `PLL3_PARAMS` of this board: one value, a new image.

**Decision 6: the pad of the pixel clock keeps the shift of the HDS307S, 38.5 ns.** The display pins are clocked by
output C4 and the pad of the pixel clock by C2; the phase of C2 against C4 says how long before the clock edge the
pins change. Ours: 19.25 oscillator periods = 38.5 ns, a quarter of the pixel period of 154 ns. The original of this
board: 38.5 periods = 77 ns, half a pixel period (GUESS that it uses the two outputs as the HDS307S image does; not
traced). With a quarter the panel has at least 38.5 ns before and after either edge, whichever edge it takes the
pins on. With a half it has 77 ns on one edge and nothing on the other, so that value is right only for a panel and a
set-up word that are known. Which panel this board has, and which edge it uses, is OPEN (a photo of the display
cable or the first picture of a tester). The data sheet of the panel of the HDS307S asks for 12 ns.

If this is wrong, a tester sees it at once and before any scope function, in the bootloader too: single pixels of a
wrong colour that flicker, mostly at sharp edges of a colour, or a picture that stands one pixel to the side. Then
output C2 gets 37 / 4 in `PLL3_PARAMS` of this board, the value of the original: a new image.

## 3. Capture part

**Decision 3: the first image hands the core one sample per clock and channel through `AdcIn`**
(`fpga/scope/iface.py`: `a` and `b`, 8 bits each), exactly as the pad layer of the HDS307S does. The core is not
touched, and its emitted text for the HDS307S stays byte-equal.

```
16 lane pads (1:4, lane_fast / lane_word)
  -> 64-bit word, registered on lane_word
  -> crossing: 8-entry store, written on lane_word, read on core
  -> pick: groups swapped by lane_pick[2], then
       both channels on: sample lane_pick[1:0] of each group
       one channel on:   samples s and s + 2 of its own group, s = lane_pick[0]
  -> AdcIn: a, b
```

- The crossing carries the whole 64-bit word, so the second step (section 6) needs no new crossing. Read and write
  pointer start half a store apart after the lock; the store running full or empty sets `slip` and starts it again.
- A lock output toggles while the loop settles. The link is therefore up only after the lock of PLL0 has stood for
  2,048 core clocks (16.4 us) without a break since `link_reset` fell; every break starts the count again. Until then
  the samples and the lane rows are 0, and neither a break of the lock nor a slip is counted.
- The 16 lane registers leave their reset with `link_reset`, before PLL0 has locked. The simulation model of the chip maker
  for the 1:4 register is a chain of flip-flops without a counter or any other state between its two clocks. A
  release at a different moment for each lane is therefore gone after a few clocks, and no wait for the lock is needed.
- The pick is a row and not a constant because one fact is OPEN (which input socket is on which group). The order
  inside a word is known (bit 0 first, SIMULATED). Which 4 samples in a row share a word does not matter: the lanes
  carry a stream without a frame, so for one sample in four any of the 4 serves. The swap bit spares a new image.
- `lane_snap` (0xE8 to 0xEC) keeps 8 whole 64-bit words in a row: 32 samples in a row of every lane, 64 ns at
  500 MSa/s. With a known signal on one channel it settles the socket question, and lane R2, on a unit. A pattern of
  10 samples is in it three times, so the snapshot shows which lane is wrong and how; whether a lane is wrong
  now and then is the work of the lane check (section 2). The words are in distributed RAM on `core`, no block RAM. A
  slip while they are taken breaks the row of samples; `link_status` bit 2 tells it.
- One register of the `core` clock takes the word out of the store in every clock. The pick and the snapshot both read this
  register, so the store has one reader and the 64 bits cross once.
- One channel on: the core takes `a` and `b` as two samples in a row of that channel (`interleave`, 0x22). On the
  HDS307S an analog switch puts the channel on both converter halves; this board has none, so the pick does it. With
  only CH1 or only CH2 on (`ch_enable`, through the core signal `adc_mux` that drives that switch), `a` = sample s and
  `b` = sample s + 2 of the group of this channel, s = `lane_pick` [0]. The two are 4 ns apart and in order of time.
  `lane_pick` [1] is ignored then: s + 2 would lie in the next word. With no channel on the pick is that of two.
- Rates: 125 MSa/s per channel with both on, 250 MSa/s with one channel on, and every slower rate of the core.
- Limit of this step: the ADC still samples at 500 MSa/s and three of four samples are dropped without a filter, so a
  signal above 62.5 MHz aliases, with one channel on at 250 MSa/s one above 125 MHz. The wide record removes it.

## 4. Set-up buses

Two serial buses leave the FPGA for chips of the ADC side. Names used from here on, by word length: the ADC
on S24 (GUESS), on the second board the clock chip 8V97051 on S32.

| Bus | Data | Clock | Frame lines | Other | Word |
|---|---|---|---|---|---|
| S24 | T4 | P5 | T5, P6 | - | 24 bits |
| S32 | E8 | D8 | E7 | - | 32 bits |

The frame and what is known of the lines: [set-up buses](../reverse-engineering/devices/boards.md#6-set-up-buses-of-the-lvds-boards).
T5 frames a word for the half of the ADC that serves CH2, P6 for the half of CH1 (SAID: the project FreeHDS, in use
on one HDS2202S; not shown for this board). It names select lines, not lane groups: which group a half sends on stays
the GUESS of section 1. So the frame lines of S24 are two bits of the word row. Ball D6 is no line of S32: in the original
image it carries a free-running 1 kHz square wave (SIMULATED), as ball E4 does on the HDS307S; what it feeds is OPEN.
Here it carries `toggle_1k` of the front end block (`fpga/scope/fectl.py`), the same free-running wave; no register
moves it.
Both senders (`fpga/scope/setup_bus.py`) run on `core` and send one word per write of the high row; a write while a
frame runs is ignored (`link_status` bits 3 and 4 show a running frame; they stay 1 for the pause of 1.6 us after it, so
two frames never touch). At rest clock and data are 0 and the frame lines 1; the frame line goes low with the first bit
and high with the falling clock edge after the last one (SIMULATED on the original image). A word with neither bit of
S24 set is sent with both frame lines at 1: no half takes it. The original image sets all eight balls to a class that reads as
2.5 V or 3.3 V at 4 mA. The pin table names it 3.3 V, 4 mA, slow edges (INFERRED, section 7, item 6).

Three more lines belong to a restart of the ADC. R7 and P7 are bits 1 and 2 of register 0xF9 in the original image
(SEEN); the original app writes 6, 1, 0 there before the set-up words, each value twice, and 6 again when it switches
the ADC off (SEEN, app). Bit 0 there is the link reset. In `link_ctl` bit 1 is ball R5, bit 2 R7 and bit 3 P7, and in
the original image R5 is the inverse of bit 0 of 0xF9 and of nothing else (SEEN), so the same levels are 0xE, 0x1, 0x2,
and 0xE with the ADC off: R5 gives a low pulse before the first word. GUESS: it is the active-low reset of the ADC. The
firmware writes them in that order, each twice; as in the original, the link is released before the words. What R7 and
P7 do at the ADC is a GUESS: power-down of the two halves. A reset line of the ADC on ball R5 is SAID for the HDS2202S; on
this board its role is OPEN. So R5 is a level bit of its own in `link_ctl`, which `link_reset` does not move: the
firmware chooses its level and the moment, and a later reset of the link alone does not reach the ADC. It is 1 from
power-up, as in the original image: register 0xF9 is 0 there after power-up, so R5 is high (SEEN, not simulated), and
the start of the original app makes it high, low, high before the first set-up word (SIMULATED).

**Front end lines: the order of the balls is that of the original image** (SEEN,
[control outputs](../reverse-engineering/devices/board-pins.md#control-outputs-that-follow-one-register-bit)). Two things the
original app does for tags ending in `_LS` (SEEN) are done in the board package (`fpga/boards/hds2102_ls/board_pins.py`), so
that a row means the same on every board and the firmware knows nothing of it:

- *Channels exchanged in the relay and gain registers.* CH1 has relay ball M5 and gain balls L4 N4 M4, CH2 relay ball C5 and
  gain balls E6 E4 D5, bit 0 of the gain code first. The pin order of the fields `atten` and `gain` says so: `fe_ch1` moves the
  lines of CH1, `fe_ch2` those of CH2.
- *Bandwidth bit inverted.* A high ball means limit off. The field is named in `INVERTED`; the pads (`fpga/scope/pads.py`) drive
  its inverse. Both balls are high (limit off) from power-up, the state that the original app sets in its start (SIMULATED).
  The restore image holds the same levels (`fpga/restore/chip.py`).

Coupling, offset and the generator lines need nothing of the kind: the original app writes them for an `_LS` tag as for the
HDS307S (SEEN, [the same page](../reverse-engineering/devices/board-pins.md#control-outputs-that-follow-one-register-bit)).

The words are sent as the MCU wrote them, and the original image does the same (SIMULATED on 6B9C037A and 1A8279E0). So a
word list recorded from the original firmware's register writes is given to our rows unchanged. MCU data bit 13 is on ball
A14 and bit 14 on ball B15; the pad names `exmc_d13` and `exmc_d14` are the other way round, and the pad layer evens
that out for every row.

## 5. Rows added to interface v3

New window 0xE0 to 0xEF, owner = the capture part of the board package (no window owns it today).
An image for the HDS307S has none of them: they read 0 and ignore writes.

| addr | name | kind | note |
|---|---|---|---|
| 0xE0 | link_ctl | W | [0] `link_reset`, power-up 1: PLL0, the lane registers and the lane check in reset. [1] level of ball R5, power-up 1 (section 4). [2] level of ball R7, [3] level of ball P7, power-up 1 (the level the original app leaves with the ADC off) |
| 0xE1 | link_status | R | [0] PLL0 locked now. [1] lock lost after it had stood for 2,048 core clocks since the last release of `link_reset` (stays). [2] slip: the crossing ran full or empty while the link was up (stays). `link_reset` = 1 and `cmd_lane_clear` clear both. [3] a frame runs on S24. [4] a frame runs on S32 |
| 0xE2 | lane_pick | W | [1:0] which of the 4 samples of a word goes to the core; with one channel on, samples [0] and [0] + 2 of its group go there and bit 1 is ignored (section 3). [2] 1 = group B on `a` and group A on `b`. [3] no function; [1:0] and [3] differ on a board with 8 samples a word ([register map](46-register-map.md#2-windows)). [6:4] which of the 8 words of the snapshot 0xE9 to 0xEC show, 0 = the first in time |
| 0xE3 | cmd_lane_clear | S | clears the masks and toggle bits of `lane_align_a` and `lane_align_b`, and lock lost and slip of `link_status` |
| 0xE4 | setup24_lo | W | bits 15:0 of the S24 word |
| 0xE5 | setup24_hi | W | [7:0] bits 23:16 of the word; [8] T5 low during the frame (half of CH2, SAID); [9] P6 low during the frame (half of CH1, SAID). The write sends the word |
| 0xE6 | setup32_lo | W | bits 15:0 of the S32 word |
| 0xE7 | setup32_hi | W | bits 31:16 of the word. The write sends it |
| 0xE8 | cmd_lane_snap | S | keeps the next 8 words of the crossing. The rows 0xE9 to 0xEC read 0 until all 8 are there, 14 core clocks (112 ns) after the write |
| 0xE9, 0xEA, 0xEB, 0xEC | lane_snap_0 to lane_snap_3 | R | word `lane_pick` [6:4] of the snapshot: lane n (order of section 1, group A first) in bits 4n+3:4n, bit 4n first in time. The words stay until the next `cmd_lane_snap`. 0 before the first one and after a loss of the link, also when the link is back |
| 0xED | lane_align_a | R | lane check of group A (section 2). [7:0] mask, stays: bit k = lane k XOR lane 0 changed between two samples since the last clear; bit 0 reads 0. [8] lane 0 toggled since the last clear (stays). Reads 0 while `link_reset` = 1 or K3 has no clock |
| 0xEE | lane_align_b | R | the same for group B |
| 0xEF | link_rate | R | words of `lane_word` in 32,768 core clocks (262 us), whatever `link_reset` and the lock are. 0 = K3 has no clock, 16,384 = half the rate, 32,768 = the same rate. A window may read 1 more or less, and 100 ppm are 3 or 4 words. Limited to 65,535. Reads 0 until the first window has ended |

A value of `link_rate` belongs to one window from its first to its last clock only 0.6 ms after a change of the clock or
of `link_reset`. `sleep` bit 0 = 1 stops the clock that K3 is made from, so the row reads 0 then. The window has no free address. The rows are in `fpga/scope/rows_link.py`, their registers in `fpga/scope/link.py`; the
[register map](46-register-map.md) names only the window. The strobes 0xE3 and 0xE8 take any word. A write reaches
the block over the write stream of the facade. The masks are built on `lane_word` and read on
`core`: each bit only ever goes from 0 to 1 between two clears, so two registers per bit carry it over.

Changed on this board without a new address: 0x49 and 0x4A (decision 2), 0xB9 bit 0 (the clock on J6 / K5, section 2),
0xB0 / 0xB1 absent: a board without a phase stepper (`PHASE_STEP_PLL` of its package) has neither the rows nor their
fields in the settings and command records. `map_rev` stays the one of the core; the board is told by bits 15:8 of row 0x05 (0 = HDS307S, 1 = `hds2102_ls`); the firmware of a board refuses an image with another code.

## 6. Second step: the wide record

500 MSa/s needs all 4 samples of a clock in the record: 8 bytes per clock for two channels, against 2 today.

| Memory | Chip has | Used today | Step one | Wide record |
|---|---|---|---|---|
| 32K RAM | 16 | 16, the sample store of 65,536 bytes | + 0 | + 0 |
| 9K RAM | 64 | 60 | + 0 | + 0 |
| Small RAM in logic cells | (slices are free) | - | crossing and snapshot, 8 x 64 bits each | the same |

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
| 2 | 1:4 input register with two clocks | FLOW + UNIT | cell for synthesis and packing, placement of both clocks at the pad, a simulation model. The model exists: it equals the model of the chip maker in a build of their tool (bit 0 first in time), which shows the function and not the timing on the chip. The order of the 4 bits in time is also SIMULATED on the original FPGA image. Where a word begins needs no answer: the lanes carry a stream without a frame, so any boundary gives samples in order as long as all 16 lanes share the two clocks | one lane a sample off against the others: seen by the lane check (section 2), also for the wide record |
| 3 | LVDS output (J6, K5) with output DDR register | FLOW | pad setting and the pairing of the two legs | no ADC clock, no lock: `link_status` |
| 4 | PLL0 reference from the pad K3 | FLOW + UNIT | built: the one route of the original FPGA image, arc for arc (`fpga/boards/hds2102_ls/pll_reference.py`); the router refuses every other pad clock into this reference. That the PLL locks on it can only be read on a unit | no lock: `link_status`; the highest risk of the seven |
| 5 | PLL reference and feedback divider other than 1 | LATER | the encoding, read from the image of the second board; only that board uses 2 ([its build steps](51-lvds-board-2202.md#6-build-steps)) | - |
| 6 | slow 3.3 V outputs of 4 mA (set-up buses, some control lines) | TABLE | one pad class; its bits equal those of a 2.5 V class, so the image does not tell the voltage. 3.3 V is INFERRED, not measured: a bank has one supply, and 3.3 V is the only voltage that fits every class of the banks. Two sister images leave only 3.3 V as well: 13B04F4A has the DAC pads in class `a` beside class `w`, 1A8279E0 has ball R5 in class `w` ([classes](../reverse-engineering/devices/board-pins.md)). In our image the 3.3 V name changes only the delay figure of the 16 slow outputs. The LVDS pads are named LVDS33 for the same reason, with the same bits as LVDS25 | wrong level on a set-up bus: no set-up, no lock |
| 7 | Timing of the new pads and clocks | FLOW + UNIT | delay data for LVDS pads and the 1:4 register (today only 1.8 V single-rate pads have any), clocks from K3 in the timing analysis. The margin of a 500 Mbit/s lane is inside the pad and set by the PLL0 phases; only a unit shows it, with the delay search of section 2 | bit errors on the lanes; seen in the lane check with the test pattern, and in `lane_snap` with a steady input |

Order: 1, 3, 6 (tables), then 2 and 4, then 7. Item 4 decides whether the board can work at all.

## 8. Checks without a scope

| What | Check |
|---|---|
| Tool flow | the compare of section 7: 0 differing rows, or each one named with its cause |
| No contention | the emit fails when a ball of section 1 that is an input on this board is made an output (shown once by hand) |
| HDS307S untouched | the emitted design of the HDS307S is byte-equal |

**The ADC model.** A program of our own stands at the balls in the simulation. It takes the clock of J6 / K5 (or runs
on an oscillator of its own), the S24 bus and the lines R7 and P7, and gives K3 and the 16 lanes. It records every
word and line change with its time. A word it does not know is recorded and changes nothing. The same model drives
the decoded original FPGA image and our image, so a result of grade MODEL means: our capture part and OWON's read
the same stream the same way. It does not mean that the stream is the one of the real chip.

| Subject | Shown with the ADC model (grade MODEL) | Only a unit shows |
|---|---|---|
| Capture | the MCU bus reads sample k of each word for `lane_pick` = k (0 to 3); bit 2 swaps the groups; with CH2 alone the record at 250 MSa/s and the one of 64K hold the ramp of its group only; the record equals the one of the original image after one constant shift | which input socket is on which lane group; lane R2 |
| Image as built | the same run on our built image, decoded like the original one, and not only on the source | - |
| Lane check | pattern on: both masks 0, both toggle bits 1. One lane one sample late: only that lane's bit reads 1. Pattern off and a ramp: the masks are not 0 | that the lanes of the real ADC turn over together; a shift between the two groups |
| Clock plan, K3 stopped | 0xBE, 0x04, 0x05, 0x49 answer, a word leaves on T4, `link_status` bit 0 reads 0 | the lock of PLL0 on K3 |
| Crossing | K3 made from J6: `slip` stays 0. K3 from an oscillator 100 ppm off: `slip` reads 1 within the run | `slip` = 0 over minutes; the K3 frequency (250 MHz is a GUESS) |
| Set-up and restart | our firmware sends the same words in the same order, on the same frame line, after the same levels of R5, R7 and P7 as the original app, with no shorter pause | what the words do in the chip; the roles of R7, P7, R5 and D6 |
| Sleep of the ADC clock | `sleep` bit 0 = 1 holds J6 and K5 low, 0 brings 500 MHz back, both with `link_reset` = 1; bit 1 (generator DAC) moves neither | that the ADC comes back after steps 2 to 5 of the start |
| Rate of K3 | K3 made from J6: `link_rate` 32,768, one word more or less; K3 at half that rate: 16,384; no K3: 0 | the rate of the real K3 against `core` |
| Front end lines | `fe_ch1` and `fe_ch2` move the balls of their own channel and no other, the bandwidth balls inverted (section 4); this row needs no ADC model | that each ball does on the board what the page of the balls says |
| Restart of the lane registers | - | 20 times `link_reset` = 1 then 0 with the test pattern on: the lane check is good every time |
| Delay search | each value given to the model as the only good one is found, by a whole start per try; with no good value the message comes after the last start; without a lock the value stays; no delay word into a running ADC | which values are good with our image, how many, the lane margin |
| Generator DAC pads | the flow checks that all 15 pads run from `core` (`PAD_CLOCKS`, `fpga/common/flow/cross_specs.py`) | data and `dac_clk` in time at the DAC: spurs or steps on the generator sine are the sign that they are not (1 kHz and 10 MHz into CH1) |

The order of the samples inside a lane word is SIMULATED on the original image and equal to the model of the chip
maker for the pad register: bit 0 first.

### Which reading tells which fault

The installer reads the link of a scope that runs our firmware and writes the answers into the section `ADC link` of
`report.txt`. The words of the lane test go out only while the scope part is off and PLL0 is locked. The table follows
from the rows of section 5; no such scope has been read yet.

| Fault | Reading, with the scope part off and the test pattern on |
|---|---|
| no clock on K3 | 0xE1 bit 0 and 0x4A bit 2 read 0 every time, 0xEF reads 0. Without a lock another value of 0xEF says only that the output of PLL0 runs |
| K3 not 250 MHz | 0xEF is not 32,768 (one more or less is good; 16,384 = half the rate), or slip (0xE1 bit 2) comes back while the lock stands |
| one bad lane | one mask bit in 0xED or 0xEE, bit 8 = 1; the snapshot shows how: late, stuck or noisy |
| dead group | bit 8 = 0 in the row of that group, and its snapshot does not change |
| wrong delay | many mask bits in one group or both, other ones from start to start |
| wrong order of the 4 bits of a word | the masks are 0; in the snapshot a lane has no runs of 5 equal samples |
| inverted or exchanged lanes | the masks are 0; the lane test names another bit for the lane, or "inverted" |
| groups exchanged | the last two lines of the lane test: which half of the ADC sends on which group |
| sockets exchanged | scope part up, a signal on CH1 only: the curve is in the points of CH2 |
| none | 0xE1 bits 2 to 0 read 1, 0xEF reads 32,768 (one more or less), 0xED and 0xEE read 0x100 |

### Proof of a built image

Two commands show that a built image is the design on the right pads. None needs a scope. Run them from the directory
that holds `fpga/` and `toolchain/`; the netlist (`hds.v`) comes from the decoded image, not from the source.

```
NETLIST_V=<hds.v> HDS_BUILD_NL=<build word> bash fpga/scope/verify/chip_lvds/verify.sh
HDS_BOARD=hds2102_ls bash fpga/scope/verify/chip_lvds/image_pads.sh <fpga.bin> <frames.bin of the original image>
```

`pnr.sh` runs the second command for each seed of this board, and a `FAIL` fails the seed. It takes the frames of the
original image from the path `pad_reference` in the board package; on the [second LVDS board](51-lvds-board-2202.md)
that is the original image of that board. Without that file (on GitHub it is not there) only an image passes that has
its record in `toolchain/flash/fpga-images.pads`; every other seed fails.

Each ends with one `VERDICT` line, and a wrong image gives `FAIL` there. `python3 -m prjeagle.bitfile <file> --dump <dir>`
makes the `frames.bin` of the original image; `. toolchain/prjeagle_env.sh` makes that tool available.

On `PASS` the second command writes the record `<fpga>.pads` beside the image: the board, the kind (`product` or `restore`),
the sha256 of the image and of its frames, and the date. `release_pack.py` makes no release file for this board unless the FPGA image and the restore
image each have such a record, for the same bytes, the same board and the right kind. Where the records are kept:
`fpga/restore/README.md`, "Pad records". For the restore image, write `restore` in front of the two files: then the pads are
judged as described below the table, and the word clock check is left out, because that image has no lanes.

| Check | Shows | A wrong image gives |
|---|---|---|
| Netlist mode, lanes | the 16 lanes of the image arrive at their own bits of the record | a `BAD` line of the lane rows. Two lanes exchanged in a copy of the netlist must be caught, or the verdict is `FAIL` |
| Netlist mode, bits | the 4 samples of a lane word are in their order in time | a `BAD` line of the lane bit rows. Two samples of one lane exchanged in a copy must be caught too |
| Pad bits (`pad_bits.py`) | every bit of the pad cells and of their clock switches equals the original image, at every pin of the board; at the other IO sites of the chip our image has no output and no register | one line per bit with `FAULT`, below the ball. `explained` is no fault: another global IO clock line, the reset mode of a pad without a register, or the register of the DAC data pads (below) |
| Word clock (`lane_ipclk.py`) | each of the 16 lanes is a 1:4 register on an IO clock line, and no leg uses the second clock switch `IPCLKSWI` | the ball with `FAULT` and the term that is wrong or missing |

The 14 DAC data pads `dac_d0` to `dac_d13` have an output register clocked by `core`, as on the HDS307S, where the original
image drives them without one: the check wants exactly this register mode there, on no other pad, and at `dac_clk` (ball C8)
the register that both images have. By design a data word changes 4 ns, half a clock of 125 MHz, before the rising edge of
`dac_clk`. The check compares the mode of the pads; that all 15 run from `core` is checked by `cross_specs.py`, and in the pad
report of every routed seed they arrive at the same time, as in the image of the HDS307S.

The restore image of this board (`docs/developer/43-top.md`) has pads without a register. The word `restore` in front of
the two files asks that of it: every pin has the direction, level, drive, slew, pull and termination of the original image, no
pad uses a register, and a pin that the original image does not drive is no output. The registers of the original image are listed
as `explained`. A copy with an output at one lane ball must give a fault.

```sh
HDS_BOARD=hds2102_ls bash fpga/scope/verify/chip_lvds/image_pads.sh restore <fpga.bin> <frames.bin of the original image>
```

What they do not show: the timing of the lanes on the chip, the lock of PLL0, and what a line does on the board. The
analog margin of a lane is seen only on a unit.
