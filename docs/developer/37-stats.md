# 37 - Streaming stats

Specifies the streaming stats: per channel a reciprocal frequency counter on own Schmitt edges, on the full-rate `raw`
stream (the frequency does not depend on the time base). The signal extremes of a level block place the Schmitt
thresholds and are read rows.

- **Code:** `fpga/scope/stats.py` (components `Stats` and `ChannelStats`), clock domain `core`.
- **Verification:** `fpga/scope/verify/stats/verify.sh`.
- **Rows** (docs/46 §4, names there, addresses there): `cmd_stats_snap`, `events_lo_ch1`, `events_hi_ch1`, `ticks_lo_ch1`,
  `ticks_hi_ch1`, `events_lo_ch2`, `events_hi_ch2`, `ticks_lo_ch2`, `ticks_hi_ch2` (low word first), `extremes_ch1`, `extremes_ch2`. The fields of the
  struct `StatsStatus` are `events_ch1`, `ticks_ch1`, `latches_ch1` (`ticks_hi_ch1` [14:11]), `events_ch2`, `ticks_ch2`, `latches_ch2`, `extremes_ch1`, `extremes_ch2`; the row table takes width from it.
- **Ports:** `raw` (`RawStream` from the front end), `timebase` (26 bits: the low bits of the shared core timebase counted
  in `top.py`), `cmd` (`Commands`; the block uses `cmd_stats_snap`), `status` (`StatsStatus`). The block has no settings.
- **Firmware use:** the firmware strobes `cmd_stats_snap`, then reads the events and ticks pair of a channel
  (`mcu/fpgamap/src/stats_regs.rs`) and computes f = events x 125 MHz / ticks (`counter_milli_hz` in
  `mcu/scope-core/src/measure.rs`). In SINGLE it reads the CH1 rows for the channel that is on, CH2 too; a channel
  that is off has no reading (`rows_of`). On an image of `map_rev` 4.4 or later it reads the extremes row of the channel
  too (`read_extremes`, the field `extremes` of `StatsRaw`; an older image gives `None`).

## 1. Contract
| Item | Rule | Rows |
|---|---|---|
| samples | `raw` every clock: DUAL lane 0 = CH1, lane 1 = CH2; SINGLE lane 0, lane 1 = samples n, n+1 of the channel that is on, counted in the CH1 rows, for CH2 too (the CH2 rows have none) | - |
| tick | one clock pulse when the low 22 bits of `timebase` were 0 in the previous clock: every 2^22 clocks = 33.6 ms (125 MHz core clock); `TICK_BITS` | - |
| tick numbering | the 4 `timebase` bits above the tick bits count the ticks of a hold span (`SPAN_TICKS` = 16); window, level block and hold span are the low bits of this count, shared by both channels, so their ends coincide | - |
| extremes | per channel running signed 8-bit max / min over a level block of 8 ticks (2^25 clocks = 268 ms, `LEVEL_TICKS`), restarted at the end of the block; the clock's samples are reduced first and registered, the block runs one clock later as a whole. The finished pair is held until the next block ends; a block without a sample holds 0 / 0. A row is {max [15:8], min [7:0]}, signed codes | `extremes_ch1`, `extremes_ch2` |
| edge level | per channel from the pair of the previous block, held for the next block; for a slow signal from the extremes of the previous two blocks together (537 ms). Slow = the last two latched pairs each had an interval between events of 32 quarter ticks (268 ms, a level block) or more, true above 268 ms and never below 260 ms; a faster pair or 0 / 0 ends it at once. Upper level = (3 max + min) >> 2, lower level = (max + 3 min) >> 2: a quarter of p2p (max - min) inside the extremes, so noise up to half of p2p gives no second event on one edge; each is rounded once, so an extreme that moves by one code moves it by one at most; p2p < 16 (`MIN_P2P`) -> no events (16 is a chosen limit) | - |
| event | Schmitt state set at x > upper level, cleared at x < lower level; event = each set (rising edge). SINGLE: both lanes in order (at most 1 event per clock: a rise in the first lane leaves the state high for the second). Without valid levels the state waits high | - |
| snapshot | `cmd_stats_snap`: the strobe is registered once, then every read row of both channels is copied in one clock; the rows read the snapshot only (last strobe, power-up 0), so both words of a pair and both channels belong to one counter window, and both extremes to one level block | `cmd_stats_snap`; every read row |
| counter | per channel: window = 2 ticks (2^23 clocks = 67 ms). The first event starts it; ticks +1 per clock (stops at 2^26); each later event: events + 1, last ticks = ticks. Window end with at least one counted event: latch {events, last ticks} into the read-back pair and restart. No event after the first: the window extends until one comes or ticks stop (low frequencies; then 0 / 0). An event after the ticks stop is not counted. A window without an event keeps the read-back pair. events is 26 bit (`EVENT_BITS`), ticks 27 bit (`TICKS_BITS`). Each latch of the pair, also of 0 / 0, adds 1 to the 4-bit count `latches` (`LATCH_BITS`) in the same clock, so a new pair of the same value is told from a held one | `events_lo_ch1`, `events_hi_ch1`, `ticks_lo_ch1`, `ticks_hi_ch1`, `events_lo_ch2`, `events_hi_ch2`, `ticks_lo_ch2`, `ticks_hi_ch2` |
| hold span | 16 ticks (537 ms, `SPAN_TICKS`), shared by both channels, one flag per channel ('event in this span'). A span without any event sets the channel's pair to 0 / 0 and restarts its counter | - |
| formula | events counts the events after the first, ticks the clocks from the first to the last counted event: f = events x 125 MHz / ticks | - |

**Lower frequency limit and settling** (test rows (f) of §4: 2-20 Hz squares of 50 % duty, sines of 2, 3 and 5 Hz; the limits themselves are
derived, not tested):
- A signal needs both of its levels inside every 8-tick block, and the next event must come before `ticks` stops at 2^26
  clocks (16 ticks). For a square of 50 % duty both limits are the same period: 537 ms = 1.86 Hz (derived; lowest tested row 2 Hz). At another duty the
  longer flat part must also stay below 268 ms to give levels in every block
  (derived, not tested).
- A sine is exact while its period fits into the blocks of its levels: one block above 3.73 Hz, two blocks from 1.86 to
  3.73 Hz. Until two long pairs are latched the levels of a slow sine come from one block, and its crossing points differ
  from block to block: readings can be up to 7 % off at 2 Hz for up to 3.3 s after another signal, 4.1 s after a step of
  its height or offset (a model of the block, not seen on the scope).
- A single reading of a slow sine is one period. The edge level is made of two truncated halves, so a one-code change of an
  extreme moves it by up to 2 codes, 0.35 % of a period per code at 104 codes: the mean is exact, a single reading is off by
  up to about 1 % (sines of 2 to 4 Hz on the scope, 12-30). With N periods in the window it is 1/N of that; a square has none of it.
- Below 14.9 Hz the period is longer than the 2-tick counter window. The rows then hold the last pair until the next
  one is latched, so a slow signal reads its exact value all the time.
- 0 / 0 means no signal: no event in a whole hold span of 16 ticks. The gap between two events is then longer than 537 ms,
  so a signal of 1.86 Hz or more with valid levels is never blanked. A vanished signal, an amplitude below 16
  codes, and the CH2 rows in SINGLE read 0 / 0 after 0.54 to 1.07 s (16 to 32 ticks after the last event).
- Settling: after a reset the first levels load after 7 whole ticks (235 ms) and the first full window ends 2 ticks later
  (302 ms) for a signal faster than the window (a rise under way at the load is not counted: that window can hold one
  event less, its ticks match its events). After a change of amplitude or offset the levels are those of the new
  signal alone after 8 to 16 ticks (268-537 ms; the block of the change mixes both signals). The load of new levels
  can give one false event. The pair that contains it is replaced after at most 4 more ticks when the period P is below one tick
  (30 Hz or more): no wrong reading later than 20 ticks (671 ms) after the change. For a longer period the limit
  is 20 ticks + 3 P (derived; 20 Hz 0.82 s, 5 Hz 1.27 s), below 3.73 Hz one level block more (2 Hz 2.44 s for a square), because the read-back holds the wrong pair until
  the next one is complete. Test rows (h): 100 Hz and 5 Hz.
- The firmware (`CounterHold` in `mcu/app/src/readout_view.rs`) covers this after its own changes (V/div, offset, coupling,
  invert, on / off, 20 MHz bandwidth limit, probe) and after a change of the row `interleave` (the second ADC lane changes
  its input): the channel has no reading for `COUNTER_HOLD_MS` = 810 ms. The extremes are not passed on in this time either: the level block of the change mixes both
  ranges, and the next one, finished 268 to 537 ms after the change, can begin inside the settling of the front end. The
  hold of 3 level blocks (805 ms) leaves both out. AUTO and, without a record of the source, Trigger Center
  (`CentreWait::see`: blocks that began after the key) take the extremes after this hold; Trigger Center says "No signal"
  at the earliest two level blocks after it (`CentreWait::held`). A change of the signal itself is not known to
  the firmware and can show a wrong value for the times above.
- After the hold a pair can still hold a false event and the next real one: at 2 Hz any time up to one period, which reads
  as a higher frequency. The load at the end of the third level block (805 ms) can give the false event too, because the
  offset path needs about 0.5 s to settle, so the second block can hold a part of that. The switching of the front end, and
  the new signal at edge levels of the old one (up to 16 ticks), can give many false events: with 8 or more over 50 ms or
  more their pair looks like a steady signal. The firmware therefore takes a pair only once the count `latches` shows that it replaced the pair (or 0 / 0) that was read 850 ms + 2 ticks + its own
  `ticks` after the change (`StatsRaw::counter_replaced`; a pair of 8 events or more over 50 ms or more: 544 ms in place of 850 ms, because the one
  false event of a load changes it little), and a pair that never changes from `counter_settled_ms` on:
  810 ms + 3 periods (when above one tick), at least 1400 ms, when the period before the change is known, else 986 ms + 3 of the longest periods (2597 ms).
- Below 3.73 Hz the levels are of two blocks and hold the settling one block longer: the fourth load, up to 1073 ms after
  the change, or the end of the two blocks before it (the pair in between is 0 / 0 or a short one) can give the false event.
  `LevelBlocks` in `mcu/scope-core/src/measure/counter.rs` follows this from the pairs it reads: for a signal that was slow
  before the change, the time of the last false event is the first read after the last levels of two blocks, 850 ms at the
  least and 1122 ms at the most. It takes the place of the 850 ms (and 544 ms) above; the second time is then that time
  + 2 ticks + 3 periods, or + 4 ticks + 3 of the longest periods, if later. In a model of the block and the firmware a range
  change of a signal of 1.9 to 3.7 Hz has its reading 40 to 135 ms later in the mean, at 4 Hz and above nothing changes.
  Left: a sine of 2 Hz can still read more than 4 % off for up to 4.3 s after a range change, one of 2.5 Hz less often (the
  same model); then it is right without a key press.
- An image before `map_rev` 4.5 has no count: there a steady pair counts from 810 ms (+ 3 periods above one tick) on, also a wrong one of many false events, and for
  any other pair only the second time applies, so AUTO waits longer.
- 0 / 0 after the hold does not say that no signal is there: the first pair of a slow one can come up to 850 ms + 2 of the
  longest periods + 2 ticks = 1992 ms after the change (`COUNTER_EMPTY_MS`). AUTO waits that long before it ends without a
  frequency on a channel of 16 codes or more above its noise.
  Left: a sine of 1.9 Hz, at the lower limit, ends without a frequency in 3.8 % of the AUTO presses (the same model).
- When another channel feeds a lane (a change of `interleave`, or of the one channel that both lanes sample), the rows keep
  the steady pair of the channel before for up to 40 ticks (1343 ms) if the new input gives no event. The hold is then at
  least `COUNTER_CLEAR_MS` = 1400 ms, and a later change does not end it earlier.

Every row the MCU reads is the snapshot of the last `cmd_stats_snap` (power-up 0): the firmware writes the strobe, then reads.

## 2. Structure
- One channel component (`ChannelStats`) used twice; the event detector takes 1 or 2 samples per clock (Schmitt state through
  both lanes in the same clock, 8-bit compares only).
- The extremes take the clock's samples through one registered reduce stage first; max + min and p2p, then the thresholds,
  then the per-sample threshold flags, then the edge flag are each registered, so the levels follow the last tick of a
  block after a few clocks, and the counter runs two clocks after the tick as a whole (its window end is delayed with it).
- The pair of the block before is kept beside the finished one. A 6-bit count of quarter ticks per channel measures the
  interval between events; from it comes the flag that joins the two blocks. The flag needs two long pairs in a row,
  because a change of the front end can give a faster signal one long pair, which would then settle a block later.
- The 4 timebase bits above the tick bits count the ticks of the span: no own counter for window, block or span. The
  running max / min pair of each channel restarts once per block.
- Without valid levels the Schmitt state waits high, so the first event after they load is a real rising edge (a fall,
  then a rise), not the level of the signal at that clock. Checked by the first strobe after the boot in §4.

### Counter structure: window
The block keeps a window counter per channel: one pair is valid whenever it is read, the firmware keeps no state and
divides one pair, and the hold and blank rules are in the block, where the testbench proves them on the emitted design.
Per channel it holds 197 counter flip-flops (counted from the register widths: events 26, `ticks` 27, last ticks 27,
read-back 57, snapshot 57, flags 3). A free-running design (event count and clock count at the last event, differences
in the firmware) would need about 140 fewer flip-flops in total, but would give a wrong value after a read gap above
0.537 s (2^26 events at 125 million per second) unless the firmware drops its history, and would leave the blank rule to
the firmware. The price of the window is the flip-flops and the longer settling of signals slower than the window (see
'Settling').

## 3. Not in the block
Frequency from trigger-window crossings or from a channel's trigger mode bit, and an alternating CH1 / CH2 cycle.

## 4. Verification: `fpga/scope/verify/stats/verify.sh`
Testbench on the emitted `stats` (full-size tick and window, ~140M clocks): DUAL squares CH1 P=1000 / CH2 P=1250 clocks,
then SINGLE (CH1 period 1600 samples, CH2 none: it holds its last pair); expected ticks = events x P, events = floor(2^23 / P) or one
less, each read after a cmd_stats_snap (10 rows: events, ticks and extremes of both channels). Snapshot rows: (a) every row reads 0 before the first
strobe; (b) after a strobe the events / ticks expectations hold; (c) no strobe over two windows (> one
counter window) while the period changes: every row bit-identical; (d) the next strobe shows the new values; (e) CH1 /
CH2 periods swapped at every window end, 12 strobes over 4 windows: CH1 and CH2 events + ticks of one strobe belong to
one window (ticks = events x P for both, both sets seen); (f) slow signals: squares of 2, 3, 5, 10, 12, 20 Hz and sines of 2, 3 and 5 Hz
on both channels, 48 snapshots each;
(g) signal gone (0 / 0 within 34 ticks, and it stays) and back (first reading exact) at 2, 5 and 12 Hz, CH2 in SINGLE 0 / 0;
(h) amplitude and offset steps at 100 Hz and 5 Hz, limits as in 'Settling'; (i) extremes: the levels of the DUAL squares, of the offset
steps of (h), and 0 / 0 for CH2 in SINGLE; (j) a 1 kHz sine with noise of 16 codes, 61 codes high in all, on both
channels: 3 or 4 events in each of 8 windows and the frequency within 1 % (timebase steps by 16, the period is not scaled); (l) the edge levels while the maximum, then the minimum rises by 236 codes, one per level block: at most one code per block. Rows (f) to (h) run on a scaled tick (timebase steps by 1024, all periods divided by 1024;
the 2^26 stop of `ticks` is not scaled and not reached). Every reading of rows (f) must be exact, none
0 / 0. Damages that must FAIL: CH1 ticks count 2 per clock; snapshot
follows live (snapshot enable forced 1: row (c)); edge levels from one tick (level block of 1 tick: rows (f)); Schmitt
state not held high without levels (a false first event: the first strobe after the boot); a window without an event copies 0 / 0 (rows (f)); no blank after a
silent hold span (row (g)); the levels of a slow signal from one block only (row (f), 2 Hz sine); edge levels without the block mid-point (thresholds stay around 0: row (h) offset step); the window ending on another timebase bit than 2 ticks (rows of the first phase); the hold span ending one tick early, never at a window end (row (g)); maximum and minimum swapped in the extremes rows (row (i)); a hysteresis of p2p / 16 (row (j)); middle and quarter of the swing rounded one by one (row (l)).
