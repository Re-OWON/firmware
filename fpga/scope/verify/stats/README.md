# stats/ - bench of the streaming statistics block

`tb_stats.v` drives the emitted `stats` block (spec: `docs/developer/37-stats.md`) with square and sine
streams of known period on both channels and reads the 10 status words (events, ticks and
extremes of both channels, rows 0xF2 to 0xFB of `docs/developer/46-register-map.md`) after `cmd_stats_snap`. The edge levels
come from the block's own extremes of the previous 8-tick block.

Rule of the window (`docs/developer/37-stats.md`, window): events after the first one in a window of 2^23
clocks, ticks from the first to the last event, so ticks = k * P exactly, k = floor(2^23 / P) or
one less (P = period in clocks).

Rows, in the order of the bench (each failed check prints one `BAD` line):

- (a) before the first strobe every row reads 0 (the counters run, the read-back holds the boot
  value).
- (b) phase 1 DUAL, CH1 P = 1000 (+-50) and CH2 P = 1250 (+-30): the first strobe shows both.
- (c) no strobe for two windows while the stream switches to SINGLE (both channels from CH1, period
  1600 samples = 800 clocks): every row is bit-identical.
- (d) the next strobe shows the new period for CH1; CH2 has no samples and holds its last pair
  (row `ch2 hold`: ticks = events x 1250); back to DUAL, after two windows the strobe shows the DUAL
  periods again.
- (e) the CH1 / CH2 periods swap at every window end (A: 1000 / 1250, B: 1250 / 1000); each of 12
  strobes over 4 windows shows both channels of one window (A for both or B for both), and both A
  and B are seen.
- (f) slow signals: squares of 2, 3, 5, 10, 12 and 20 Hz and sines of 2, 3 and 5 Hz on both channels. Scaled
  time: the shared timebase steps by 1024 per clock, so a tick is 2^12 instead of 2^22 clocks and
  every period is divided by 1024 (P = 125 MHz / 1024 / f clocks): the ticks per period are those
  of the real signal. Not scaled: the stop of the `ticks` counter at 2^26 clocks (16 real ticks =
  1.86 Hz), never reached here. Per row 48 snapshots, one per counter window, after a settling
  time of 80 ticks; each reading must be exact (ticks = events x P), none wrong, none 0 / 0 (the
  read-back holds between two events).
- (k) the count of latched pairs: + 2 over two windows of one unchanged period (DUAL squares), and in
  the rows (f) with a period above the window one pair per two periods.
- (g) signal gone and back at 2, 5 and 12 Hz: flat input gives 0 / 0 no later than 34 ticks after
  and stays so for 16 ticks; when the signal is back the first reading that is not 0 / 0 is exact.
  Then SINGLE: CH2 (no samples) reads 0 / 0 after 34 ticks (row `(g) SINGLE`).
- (h) amplitude step and offset step, each there and back, at 100 Hz and 5 Hz: no wrong reading
  later than 16 + 4 ticks after the step (a period of more than one tick: 16 + 4 ticks + 3 P,
  `docs/developer/37-stats.md`, settling); the last reading is exact.
- (i) extremes: after the first strobe {50, -50} and {30, -30}; CH2 in SINGLE 0 / 0; after each
  offset step of (h) {120, 20} and {-40, -100}.
- (j) noise on a small signal: a 1 kHz sine with noise of 16 codes peak to peak on every sample, 61
  codes high in all (extremes 31 and -30), on both channels. Not scaled: the period (125000 clocks)
  and the noise; the timebase steps by 16, so a window is 2^19 clocks = 4.19 periods. After 20 ticks
  8 snapshots, one per window: 3 or 4 events each and the frequency within 1 %.
- (l) the edge levels follow the extremes: both channels change between two codes every clock, first the
  maximum rises from -109 to 127 over a minimum of -128, then the minimum to 108, one code per level block
  (64 clocks: the timebase steps by 2^19). Read inside the block (`thr_hi`, `thr_lo`): no level moves by more
  than one code per block, and in all by 3/4 of the way (level beside that extreme) or 1/4 (the other one).
