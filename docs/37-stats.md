# 37 - Streaming stats

Specifies the streaming stats: per channel the signal extremes per read-back tick and a reciprocal frequency counter on
own Schmitt edges, all on the full-rate `raw` stream (the frequency must not depend on the time base).

- **Code:** `fpga/hds307s/stats.py`.
- **Verification:** `fpga/verify/stats/verify.sh`.
- **Stock behaviour it is modelled on:** the stock firmware's readers of the extremes (0x62/0x63/0x65/0x66,
  0xDA-0xDD) and of the frequency counter (0x41-0x48, 32-bit reads), and the stock simulation of the measurement registers
  (0x65/0x66 = CH2 max/min, +127/-128 on a full ramp); provenance per row in §1 'Src'. The recovered RTL is not stock
  evidence here.
- MCU registers: docs/46 §4 rows 0xF0-0xF9 (`regmap_v3.STATUS_FIELDS`). Register numbers below are stock word
  addresses (docs/31), behaviour references: the stock words win_max/win_min = 0x62/0x63 (CH2 0x65/0x66),
  ext_max/ext_min = 0xDA/0xDB (CH2 0xDC/0xDD), events hi/lo = 0x42/0x41 (CH2 0x44/0x43), ticks hi/lo = 0x46/0x45 (CH2
  0x48/0x47) are the v3 rows 0xF2-0xF5 (CH2 0xF6-0xF9; events lo, hi, ticks lo, hi: low word first).

## 1. Contract
| Item | Rule | Regs | Src |
|---|---|---|---|
| samples | `raw` every clock: DUAL lane0 = CH1, lane1 = CH2; SINGLE lane0, lane1 = CH1 n, n+1 (CH2 none) | - | OWN |
| tick | free 22-bit counter, one-clock tick at 0 (2^22 clocks = 33.6 ms, chosen) | - | OWN |
| extremes | per channel running signed max/min, restart at the end of a level block; finished values = block pair (edge level only, no read row); read-back pair = the loaded record extremes (`load` input), held between loads, init 0; the tick copies into the read-back pair only in scan (0x26 = 1; stock roll window HYPOTHESIS); no sample in the period -> 0 (the firmware computes Vpp = 0x62 - 0x63) | R 0x62/0x63 (CH1 max/min), 0x65/0x66 (CH2), sign-extended 16 bit; R 0xDA/0xDB (CH1 max/min), 0xDC/0xDD (CH2) = the tick pair, every tick, never loaded (stock on the unit: DA/DB follow the input while waiting with the record frozen, 0x62/0x63 hold), sign-extended 16 bit | stock firmware + stock simulation (0x65/0x66) |
| edge level | per channel from the extremes of the previous level block = 8 ticks (2^25 clocks = 268 ms, `LEVEL_TICKS`), loaded once per block and held for the next: mid = (max + min) / 2, hysteresis = p2p / 8; p2p < 16 -> no events (HYPOTHESIS: stock = trigger window) | - | OWN |
| event | Schmitt state set at v > mid + hyst, cleared at v < mid - hyst; event = each set (rising edge); SINGLE: both lanes in order (at most 1 event per clock: a rise in the first lane leaves the state high for the second) | - | OWN |
| snapshot | cmd_stats_snap (v3 0xF0, `cmd.stats_snap`): the strobe registered once, then every read row of both channels copied in one clock; the rows read the snapshot only (last strobe, power-up 0), so both words of a pair and both channels belong to one counter window; no facade snapshot | W 0xEF; every R row above | OWN (A6) |
| counter | per channel (chosen): window = 2 ticks (2^23 clocks = 67 ms); the first event starts it, ticks +1 per clock (stops at bit 26), each later event: events + n, last = ticks; window end -> latch {events, last}, restart; no event after the first -> the window extends until one comes or ticks stop (low frequencies; then 0 / 0); an event after ticks stop is not counted: 0 / 0 (derived, no bench row); a window without an event keeps the read-back pair. Hold span: 16 ticks (537 ms, `SPAN_TICKS`), shared by both channels; a span without any event sets the channel's pair to 0 / 0 and restarts its counter. The firmware computes f = events x 1e9 / (ticks x k) | R 0x41/0x42 CH1 events (26 bit: low / high word), 0x43/0x44 CH2; 0x45/0x46 CH1 ticks (27 bit), 0x47/0x48 CH2 | stock firmware; window OWN |
**Lower frequency limit and settling** (bench rows (f) of §4: 2-20 Hz squares of 50 % duty, 5 Hz sine; the limits themselves are
derived, no bench row):
- A signal needs both of its levels inside every 8-tick block, and the next event must come before `ticks` stops at 2^26
  clocks (16 ticks). For a square of 50 % duty both limits are the same period: 537 ms = 1.86 Hz (derived; lowest bench row 2 Hz). At another duty the
  longer flat part must also stay below 268 ms to give levels in every block
  (derived, no bench row).
- A sine is exact while its period fits into one block (above 3.73 Hz). Between 1.86 and 3.73 Hz the extremes, and with
  them the crossing points, differ from block to block: single readings are off by a few percent (derived,
  no bench row).
- Below 14.9 Hz the period is longer than the 2-tick counter window. The rows then hold the last pair until the next
  one is latched, so a slow signal reads its exact value all the time.
- 0 / 0 means no signal: no event in a whole hold span of 16 ticks. The gap between two events is then longer than 537 ms,
  so a signal of 1.86 Hz or more with valid levels is never blanked. A vanished signal, an amplitude below 16
  codes, and CH2 in SINGLE read 0 / 0 after 0.54 to 1.07 s (16 to 32 ticks after the last event).
- Settling: after a reset the first levels load after 7 whole ticks (235 ms) and the first full window ends 2 ticks later
  (302 ms) for a signal faster than the window (a rise under way at the load is not counted: that window can hold one
  event less, its ticks match its events). After a change of amplitude or offset the levels are those of the new
  signal alone after 8 to 16 ticks (268-537 ms; the block of the change mixes both signals). The load of new levels
  can give one false event. The pair that contains it is replaced after at most 4 more ticks when the period P is below one tick
  (30 Hz or more): no wrong reading later than 20 ticks (671 ms) after the change. For a longer period the limit
  is 20 ticks + 3 P (derived; 20 Hz 0.82 s, 5 Hz 1.27 s, 2 Hz 2.17 s), because the read-back holds the wrong pair until
  the next one is complete. Bench rows (h): 100 Hz and 5 Hz.
- The firmware covers this after its own changes (V/div, offset, coupling, invert, on / off, 20 MHz bandwidth limit, probe) and
  after a change of row 0x22 `interleave` (the second ADC lane changes its input, both channels held): the channel has no counter
  value for 700 ms, plus 3 periods when the last reading had a period above one tick (`CounterHold`). A change of the
  signal itself is not known to the firmware and can show a wrong value for the times above.

The `load` input is driven only by the measurement engine (facade STOCK-COMPAT, docs/31 §12), which no interface-v3
image contains: in a v3 image the read-back pair changes only through the scan-mode tick copy. Every row the MCU reads
(docs/46 0xF2-0xF9) is the snapshot of the last cmd_stats_snap (power-up 0): the firmware writes 0xF0, then reads.

## 2. New inside
- One channel component used twice; the event detector takes 1 or 2 samples per clock (Schmitt state through both lanes in
  the same clock, 8-bit compares only).
- Window, level block and hold span: the 4 timebase bits above the 22 tick bits count the ticks of the span, shared by both channels, so their ends coincide (no own counter). The hold span
  adds one flag per channel ('event in this span'); the running max/min pair of each channel restarts once per
  block instead of once per tick (no further state).
- Without valid levels the Schmitt state waits high, so the first event after they load is a real rising edge (a fall,
  then a rise), not the level of the signal at that clock. Checked by the first strobe after the boot in §4.
- Counters 26/27/22 bit on eg4 `carry()`; the levels follow the last tick of a block after 4 clocks.
  The extremes take the clock's samples through one registered reduce stage first; the period boundary is delayed
  with it.

### Counter structure: window or free-running count
Two structures were compared. The block keeps the window.

| | Counter window (used) | Free-running event count + clock count at the last event |
|---|---|---|
| Flip-flops per channel (counted from the register widths) | 189: events 26, `ticks` 27, last ticks 27, read-back 53, snapshot 53, flags 3 | 106: events 26, clock count 27, snapshot 53; plus one 27-bit clock counter for both channels (about 140 less in total) |
| Firmware | divides one pair, keeps no state | keeps the last pair, a time and a value per channel; subtracts modulo 2^26 / 2^27; decides itself when a signal is gone |
| Longest gap between two reads | none: a pair is valid whenever it is read | below 0.537 s (2^26 events at 125 million per second); after a longer gap the history must be dropped, or the value is wrong |
| Blank and hold rule | in the block, tested on the emitted Verilog | in the firmware; the testbench could only test a copy of the rule |
| After a change of the levels | a false event stays in the read-back until the next pair is latched (see 'Settling') | the firmware can drop all events of the settling time |

Reason: the hold and blank rules can be proven on the block itself, including the damages that remove them, and a late
read can never give a wrong value. The price is the flip-flops, and the longer settling of signals slower than the window.

## 3. Not kept
Stock event sources (trigger-window crossings, CH1 edge/level mode bit), the alternate CH1/CH2 cycle of the stock unit.

## 4. Verification: `fpga/verify/stats/verify.sh`
Testbench on the emitted `stats` (full-size tick and window, ~140M clocks): DUAL squares CH1 P=1000 / CH2 P=1250 clocks,
then SINGLE (CH1 period 1600 samples, CH2 none: it holds its last pair); expected ticks = events x P, events = floor(2^23 / P) or one
less, extremes in both formats, each read after a cmd_stats_snap. Snapshot rows: (a) every row reads 0 before the first
strobe; (b) after a strobe the events / ticks / extremes expectations hold; (c) no strobe over two windows (> one
counter window) while the period changes: every row bit-identical; (d) the next strobe shows the new values; (e) CH1 /
CH2 periods swapped at every window end, 12 strobes over 4 windows: CH1 and CH2 events + ticks of one strobe belong to
one window (ticks = events x P for both, both sets seen); (f) slow signals: squares of 2, 3, 5, 10, 12, 20 Hz and a 5 Hz sine
on both channels, 48 snapshots each;
(g) signal gone (0 / 0 within 34 ticks, and it stays) and back (first reading exact) at 2, 5 and 12 Hz, CH2 in SINGLE 0 / 0;
(h) amplitude and offset steps at 100 Hz and 5 Hz, limits as in 'Settling'. Rows (f) to (h) run on a scaled tick (timebase steps by 1024, all periods divided by 1024;
the 2^26 stop of `ticks` is not scaled and not reached). Every reading of rows (f) must be exact, none
0 / 0. Damages that must FAIL: CH1 ticks count 2 per clock; snapshot
follows live (snapshot enable forced 1: row (c)); edge levels from one tick (level block of 1 tick: rows (f)); Schmitt
state not held high without levels (a false first event: the first strobe after the boot); a window without an event copies 0 / 0 (rows (f)); no blank after a
silent hold span (row (g)).
