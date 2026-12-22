# 33 - Trigger

Specifies the trigger: edge / level compare with hysteresis on the `raw` stream, auto and force, the running mean, and
the trigger hand-over to the recorder (docs/31 §2).

- **Code:** `fpga/hds307s/trigger.py`.
- **Verification:** `fpga/verify/trigger/verify.sh`.
- **Stock behaviour it is modelled on:** ../docs/14 "Trigger and read-out window" (black-box simulation of the stock
  bitstream; wins at the MCU boundary), ../docs/10 Trigger; recovered stock headers `../fpga/rtl/human/trig_*_h.v`
  only for the RTL-IF rows (their register labels are netlist latch names).
- MCU registers: docs/46 §4 window 0x30-0x3F; register numbers below are stock word addresses (docs/31), except the S4-4
  rows (types, time, holdoff: 0x39-0x3C, 0x3F), which are native v3 rows of docs/46 and have no stock address.

## 1. Contract
| Item | Stock behaviour kept | Registers | Src |
|---|---|---|---|
| source | W = {0x32[3:0], 0x31[15:0]}: the firmware writes W[16:14] = source 0 = CH1, 1 = CH2 -> W14 = CH2 = group b (DUAL lane 1, 0x4C), else CH1 = group a (lane 0, 0x4B); W15/W16 never written (HYPOTHESIS: ignored) | 0x31/0x32 | stock firmware |
| levels | source CH1: hi 0x33, lo 0x34; source CH2: hi 0x35, lo 0x36 (stock firmware level table; the ../docs/14 'W14 -> 0x33' row is not a firmware state); 8-bit signed (0x400 acts as 0x00) | 0x33-0x36 | stock firmware |
| relative | 0x2F[1:0] == 1: threshold = level + running mean of the group, saturated to -128..127 (the stock design wraps at 8 bits) | 0x2F | RTL-IF |
| hysteresis | state 1 at sample >= hi, 0 at sample <= lo, else held; rising event = state 0 -> 1, falling (W[0] = 1) = 1 -> 0 | 0x31 bit 0 | stock simulation |
| SINGLE | two samples per clock in time order (lane 0 then lane 1); `lane` = the one that changed the state | (0x14 bit 1) | OWN |
| settle | 0xAE[0] = 1: edges do not count; 0x7F[0] = 1: no auto ticks (HYPOTHESIS which is which) | 0x7F, 0xAE | RTL-IF |
| auto | W[13:12] == 0: a tick every 2^20 clocks (8.39 ms, chosen) forces a trigger unless the source channel is on and a real edge came in the last 2^26 clocks (0.537 s, chosen) | 0x31, 0x27 | stock firmware W[13:12] (../docs/10); constants OWN |
| force | W[13:12] != 0 (normal / single): each write to 0x30 forces one trigger | 0x30 (`cmd.trig_force`) | stock firmware (../docs/10) |
| running mean | per group: sum over 2^22 clocks (chosen), mean = sum[29:22], latched at each period end; read at 0xB2 (a) / 0xB3 (b) sign-extended | R 0xB2/0xB3 | RTL-IF (stock firmware reads it signed) |
| 0x3C | both bits = the source channel's enable (0x27 bit of W14; stock simulation: CH2 off, source CH1 -> 3) while a real edge came within the auto timeout 2^26 clocks (power-up counts; forced events do not; stock cosim reads 3 only before 536.9 ms, 0 after, without edges), in scan mode too (stock on the unit reads 0 from 20 s in roll), else 0 (../docs/14: reads 3 with both channels on) | R 0x3C | stock simulation (../docs/14) |
| type | S4-4: 0x3F [2:0] = 0 edge, 1 pulse width, 2 timeout, 3 runt, 4 slope, 5 window, 6 serial pattern (S4-8, §2.2; 7 = edge); a type decides its event at the sample that ends it, with that beat's `idx` / `lane`; type 0 with holdoff 0 = the edge trigger above bit for bit (testbench: 0 changed rows, a 59510-clock trace identical) | 0x3F | OWN |
| condition | S4-4: 0x3F [3] = 0 longer than the time ("Longer"), 1 shorter ("Shorter"); acts for pulse width and slope only, timeout and runt are always "longer" | 0x3F | OWN |
| time | S4-4: 32-bit count of 8 ns clocks, pulse width / timeout / slope only (runt and window ignore it); COMMIT group, commits on 0x3A | 0x39 / 0x3A | OWN |
| holdoff | S4-4: 32-bit count of 8 ns clocks, 0 = off; COMMIT group, commits on 0x3C; a real (not forced) event fires only more than this many clocks after the last real event; forced events are not gated and do not restart it | 0x3B / 0x3C | OWN |
The window position relative to the trigger (first = trigger + 0x17 + 7 - 0x1A + 0x1C) is the recorder's, from `idx`
(docs/34).

## 2. New inside
Pipeline on the raw stream, one register between the stages (`LATENCY` = 6 clocks raw beat -> `event`):
1. samples: the two samples of the source channel (DUAL: the same one twice);
2. zones: each sample against the thresholds;
3. qualifier: the state after each sample and the event of the selected type (§2.1);
4. wait: one clock for the serial engine (§2.2);
5. merge: qualifier or serial engine;
6. event: armed, not yet fired and holdoff over, or a forced event.

One event per `arm` rise; `idx` = raw `idx` of the event's beat, carried through the stages, so `LATENCY` does not move the
trigger point; `forced` = tick / 0x30. The hysteresis state runs always (also while not armed), so the first event after arm
needs a real crossing.

**Restart rule:** a write to a trigger row restarts the qualifier. All settings of the write act from the same beat, the one
that enters 2 clocks after the write (`SETTLE`), whether armed or not. A pulse, slope, runt or idle stay that started before
that beat is not timed, and a running serial frame is dropped; one that starts at that beat or later counts. This holds
also when the write repeats the old value. The hysteresis state and the window state run on, so an edge (type 0) or a window
event is never lost. The facade gives the restart as one pulse (`trigger_restart`), high in the first clock of the new
value; the channel enable row (0xA0 ch_enable) and the commands do not restart. The holdoff time and the sweep mode are no part of the
qualifier: they act within 3 clocks of their write.

**Timeout consumed:** a fired timeout ends its idle stay one clock after the event's decision (a register). The up to 4 later
beats that are already on the way are removed with it. If a next idle stay is due within these 4 beats it is lost too. That
needs a time of 0 or 1 clocks; from 2 clocks on (the shortest time the firmware writes, 16 ns) nothing is lost.

0x2D is the recorder's stop request (`stop_req`, docs/34).

### 2.1 Types and holdoff (S4-4)
Zones: per sample high = at hi, low = not above lo (hi wins when lo >= hi), mid = between. For a rising slope "active" =
high and "idle" = low, for a falling slope the reverse. The types, from the same two comparator bits per slot:
- **Pulse width (1):** the event is the edge back to idle; the time since the edge to active is compared with the time ("Longer"
  / "Shorter"). A rising slope measures a high pulse, a falling slope a low pulse.
- **Timeout (2):** the hysteresis state has been idle for longer than the time since the last edge to idle; fires at the
  instant the time is passed, once per idle stay. It needs a first edge to idle (it does not fire from power-up).
  A timeout passed while unarmed or in holdoff fires at the first armed / holdoff-free clock (once per idle stay).
- **Runt (3):** a signal that leaves idle into the mid zone and returns to idle without reaching active, mid time at least 2
  clocks (16 ns); the time register is ignored. Depth hysteresis (S4-4 runt-neg D2, `RUNT_DEPTH`): the excursion must go at
  least 4 codes past the idle-side threshold (thr_lo + 4 for a rising slope, thr_hi - 4 for a falling slope, saturating to
  -128..127); runts shallower than 4 codes past the idle-side threshold do not fire (they are noise / dither at the threshold).
- **Slope (4):** the edge to active that came from idle through the mid zone; the time from leaving idle is compared with the
  time. A jump idle -> active inside one clock counts as elapsed 0: shorter than any time, never longer. The time runs
  from the LAST leaving of idle to the first active sample (the counter restarts at every zone change): noise at the
  idle threshold makes it short by up to the noise / band fraction of the edge time (2 codes p-p in the 13-code band:
  ~15 %; item-4 review F5).
- **Window (5):** an `inside` state with depth hysteresis (item-4 D1): set by a sample in [thr_lo + 4, thr_hi - 4]
  (`RUNT_DEPTH` codes inside the band, saturating as for runt), cleared by a high or a low sample, held by the other
  mid samples; power-up 0 (outside); it runs at every type. Rising slope: the event is its clear (the signal leaves
  the band); falling slope: its set (the signal enters the band); the time register is ignored. A slow crossing with
  +-1-code noise at hi or lo changes it once (the noise never reaches the inner band), so one event per crossing and
  none of the other direction; a DC level at hi / lo fires nothing. A jump across the whole band without an inner sample
  (below lo -> above hi inside one sample) is no window event (the signal was never inside); a band with hi - lo < 8
  has no inner code and never fires (the firmware's smallest band, 13 codes, leaves 5 inner codes).
Thresholds: types 0, 1, 2 keep the edge hysteresis (rising: hi = level, lo = level - 12 codes; falling: hi = level + 12, lo =
level; the firmware's `TRIG_HYST`), so widths are taken at hi (rising) and at lo (falling), 12 codes apart: a slow edge makes
a pulse measure longer or shorter by its crossing time of 12 codes. Types 3, 4, 5 use a band around the level, hi = level +
half band, lo = level - half band, with the band 0.5 / 1 / 2 / 4 div = 13 / 25 / 50 / 100 codes (25 codes per div, firmware
`band_codes`). Relative levels (mean + level) saturate to -128..127 for every type.
Timer: ONE 33-bit down-counter on the 125 MHz raw clock, so the resolution is 8 ns at every timebase, also in SINGLE
(two samples per clock; a start and an end inside one clock = elapsed 0). SINGLE widths are therefore +-1 clock: the
time is counted in clocks from the clock of the start sample to the clock of the end sample, whichever slot (4 ns
phase) each one is in. The 32-bit time gives at most 2^32 - 1 clocks
= 34.4 s; the lower limit is 16 ns (">" needs more than one clock; runt mid time >= 2 clocks), and the firmware clamps
every time to at least 2 clocks (`ns_to_clocks`, rounded half up). The menu offers a 28-entry 1-2-5 table 20 ns .. 20 s.
A time shorter than the sample period of the timebase still triggers, but the record shows it only in Peak (review
2026-12-13-s4-4-trigger-fable.md Q1, judgement).
Holdoff: a second 33-bit down-counter, loaded with H - 1 at each real event; a qualified event fires only once it is
negative, so an event that qualifies while the holdoff runs is ignored and the next qualifying one after it fires.
H = 1 acts as 0 (re-arm takes at least 2 clocks). It is effective only above the re-arm interval (record + read-out):
Single cycles at 500 us/div measured <= ~26 ms at 4K and <= ~9 ms at 8K (same review, D1 Status), so a holdoff below
~30 ms changes nothing visible. The auto timeout and the auto tick restart at the qualified event, not at the raw edge
(type 0: the same).
Scan: the recorder's arm excludes scan, so no type and no holdoff acts there. A type change restarts the acquisition
(firmware). Write order: time and holdoff first, type last. The menu is design.md 3.20.

### 2.2 Serial pattern trigger (type 6, S4-8)
`fpga/hds307s/trigser.py` (owner `trigger.py`: its `hit` joins the other types at pipeline stage 5). Type 6 = 0x3F [2:0] = 6 (7 stays edge).
One generic bit-pattern engine for UART / LIN / CAN (async), I2C and SPI: a frame starts at a start condition, takes N <= 16
samples of the data line's hysteresis state (the same state the edge type uses; thresholds from the level rows) and hits
iff `(samples ^ ser_pattern) & ser_mask == 0` at the N-th sample. Bit order: sample i of the frame lands at pattern bit
N - 1 - i (the first bit on the wire = the highest pattern bit, so the pattern reads like the frame). Rows: 0x40 ser_pattern (+ 0x41-0x43),
0x44 ser_mask (+ 0x45-0x47), 0x48 ser_cfg ([3:0] N - 1, [5:4] mode, [6] SPI clock polarity, [10:7] idle count K), 0x39/0x3A time T (docs/46).
Modes (cfg [5:4]):
- 0 async: start = the data edge in the slope direction (the falling bit of the slope row, as for the edge type) while no frame runs and the idle rule below holds; sample i at
  (T >> 1) + i x T clocks after the start clock (the middle of bit cell i, the start bit = cell 0), T = the bit period in
  8 ns clocks (2 .. 2^20 - 1). The tolerance is the host's: N x |period rounding error| < 0.25 bit (decode_patterns / D9).
- 1 I2C: start = data falls while the clock channel is high (this clock and the one before; a repeated START restarts the
  frame); samples at the clock's rising edges. DUAL beats only (data = one channel, clock = the other).
- 2 SPI: start = the first clock edge of the selected polarity with no frame running and the idle rule on the clock; that
  edge is sample 0, the next N - 1 edges of that polarity follow. DUAL only.
Idle rule (D3 CHANGED, V2783): the idle count steps on the line's sample grid, (T >> 1) + i x T clocks after its last
change (data in modes 0 / 1, clock in mode 2) and saturates at 15; a start needs count >= K, i.e. the line unchanged for
more than (T >> 1) + (K - 1) T clocks = K bit cells seen at their centres = >= K - 0.5 bit periods (not K: UART with K = 1
and back-to-back bytes has its next start bit edge exactly one bit after the last stop-bit change at +-2 % baud error).
Power-up counts as idle since ever.
Timing: the hit is a register, valid one clock after pipeline stage 3; the trigger's stage 4 waits for it, so `trig.idx` =
the raw `idx` of the beat of the last sample, lane 0 (no correction by the MCU). From there the event takes the same path
as every other type (arm, holdoff, auto). A write to any trigger row stops the engine until the first beat of the new
settings (§2), a last sample in that time included, so a frame started before a write never fires. The time row has 32
bits, the engine 20: a longer time counts as 2^20 - 1.
Leaving type 6 aborts it. SINGLE beats: modes 1 / 2 never run (async runs). The engine's `single`
input is `beat.single` of pipeline stage 0 (the entry b + 2 for beat b), not stage 3; the cycle model matches it, and it
is harmless while `single` is static for a timebase (it only changes with the timebase, which restarts the acquisition).
#### What the firmware writes
Every combination of engine options that `mcu/scope-core/src/serial_rows.rs` (`trigger_rows`) can write; the engine has to
support these and no others. F = bits of one UART frame (start, 7 or 8 data bits, parity if set, stop) = 9, 10 or 11.
T = `trig_time` in 8 ns clocks.

| protocol | mode | destuff | resync | seg | slide | N | K | T |
|---|---|---|---|---|---|---|---|---|
| UART one byte, Modbus, 1-Wire, NEC | async | 0 | 0 | 0 | 0 | F | 1 | 63 .. 104167 (2 Mbit/s .. 1200 bit/s) |
| DMX512 | async | 0 | 0 | 0 | 0 | 10 | 1 | 500 (250 kbit/s) |
| LIN | async | 0 | 0 | 0 | 0 | 10 | 1 | 1085 .. 104167 (115200 .. 1200 bit/s) |
| UART two bytes | async | 0 | 0 | F | 1 | 2 F | 1 | as UART one byte |
| CAN 11-bit ID, + data byte | async | 1 | 1 | 0 | 0 | 19, 27 | 6 | 125 .. 12500 (1 Mbit/s .. 10 kbit/s) |
| CAN 29-bit ID, + data byte | async | 1 | 1 | 0 | 0 | 33, 47 | 6 | as CAN 11-bit |
| I2C address, + data byte | I2C | 0 | 0 | 0 | 0 | 8, 17 | 0 | 0 (not a bit period, not used) |
| SPI | SPI | 0 | 0 | 0 | 0 | 8 | 8 | 125 (1 us, unit of the clock rest, not a bit period) |

Engine v2 (NI10 D3): N = 1..64 logical bits, N-1 = Cat(ser_cfg [3:0], ser_cfg2 [1:0]) (row
0x4B ser_cfg2: [1:0] n_minus_1_hi, [2] destuff, [8:3] seg, [9] resync, [10] slide; map_rev 12); 64-bit pattern / mask = 0x40-0x43 / 0x44-0x47 (ser_pattern, ser_pattern_1..3 / ser_mask, ser_mask_1..3, low word first);
hit when (shift ^ pattern) & mask == 0. Destuff (any mode): after 5 equal raw samples the next one is a stuff sample and
is skipped; a 6th equal sample drops the frame. Seg (async only): after seg logical bits the frame pauses (still busy, no
timeout) until the next start edge, which restarts the bit grid at T/2 (UART 8N1: seg = 10). A 0x4B write drops a running
frame. Hit latency unchanged from v1 for every mode, N, destuff and seg; ser_cfg2 = 0 = v1 clock for clock (`trigser.py`).
125 MHz (NI10-SERLAST, review ni10-pnr3 F2): the frame counter counts down (`ser_left` = N - 1 - samples taken,
loaded at a start from the registers N - 1 / N - 2); the at_last register's D is `ser_left == 1` (a constant compare) or
the registered N decodes `ser_n_is0` / `ser_n_is1`, all loaded from the record in the clock of the cfg copies; at_last is
read only inside a frame, which a changed N aborts. The mode one-hot, the sample / SPI clock edges, the I2C start and
seg_on are registers whose D decodes the record and the inputs (built like `ser_idle_ok`), equal to the old comb decodes
in every clock. Hit clock unchanged.
Registered serial gates (NI10-SERGATE, review ni10-pnr4 F2): `ser_take_ok` / `ser_stuff_ok` / `ser_busy` take no
increment and no 6-bit compare in their D. The stuff decision is written per case of the run counter's next value (a
sample inside the frame: equal to the run bit and `run_cnt == 4`; else no start, no skip and `run_cnt == 5`), and the
segment end is the register `ser_seg_zero` = `ser_seg_left == 0` (D: `ser_seg_left == 1` at a sample, the registered
`ser_seg_m1_is0` at a start / resume, else hold). Both are the same functions as before in every clock (random old/new
compare over async / I2C / SPI with destuff and seg, `work/trigser_eq2/run.sh`). Hit clock unchanged.
ni11 (review 2026-12-21-ni11-serial D4-D7, map_rev 12): [9] resync (mode 0): while a frame runs and is not
paused, each data edge in the trig_slope direction restarts the bit grid only: next sample (T >> 1) clocks after the edge
clock, then every T; a sample due in the edge's clock is taken first; no sample added or dropped, destuff run and idle
count untouched, hit at the last sample. Needs T >= 4 (two samples >= 2 clocks apart; the MCU never writes
resync with T < 4, CAN T >= 125). Tolerance with resync: about 5 % of bit rate ideal (half a bit over the <= 10 bits
between resync edges, CAN stuffing); +-3 % is what the vectors and the unit check. [10] slide (mode 0, seg != 0,
destuff 0; else ignored): the frame does not end at a compare; it pauses at each seg end as with seg, and after the
first N samples every further seg samples compares the latest N (the MCU's mask is 0 above N); only a write / type /
time change or SINGLE in modes 1 / 2 ends it. UART byte pair: N = 2F, seg = F, slide = 1, K = 1 matches every adjacent
byte pair, also across a gap; bytes are framed from the first idle gap (a start mid-burst can misframe until then).
NI10-SERGATE retime (ni11 (a)): `ser_take_ok` / `ser_stuff_ok` D as one-hot frame states (idle / take / stuff /
paused), the run counter's 4 / 5 decodes as registers `ser_stuff_arm` / `ser_stuff_pend`; no start or take mux select in
front of them; equal at `trig.idx` to the ni10 engine with ser_cfg2 [10:9] = 0.
SERGATE-TAKEOK: the `ser_take_ok` D is `~abort & (idle start | take kept | stuff sample taken or resume)`; the stuff
sample term reads `ser_stuff_ok`, the sample strobe and no stuff error instead of the next `ser_busy` (the same
function in every clock by the frame-state invariants), so the D is <= 3 LUT4 levels. Hit clock unchanged.
Limits (v2): CAN with destuff = 1: N <= 64 logical bits (29-bit ID through RTR = 33; 11-bit ID + DLC + data byte = 27).
(v1 limits, kept for ser_cfg2 = 0:) CAN matches the exact 11-bit ID only (stuff bits in the pattern, no in-frame data); no in-frame
data for any protocol (UART one byte, LIN the ID byte, I2C address + RW, SPI the first word after clock idle); a LIN ID
byte also matches an equal data byte of the frame (the engine sees bytes, not the LIN frame); the LIN break is the
pulse-width type (§2.1). The I2C / SPI clock channel uses its own level rows 0x35-0x38.
MCU side (f4-mcu-b, F4-MCU-CAN): the trigger write (`serial_rows::trigger_rows`) uses the v2 layout
(CAN always destuff = 1; the v1 stuffed 11-bit CAN rows are gone); UART without byte 2 and I2C without a data byte
keep the one-frame rows (0x4B = 0); the UART byte pair has K = F: it matches only after one frame time of idle, so a
pair inside a back-to-back burst (e.g. CR LF) does not trigger.
Verification: type-6 vectors in `ref_model.py` / `tb_trigger_ref.v` (§4); the engine is not ported to the MCU model.

## ETS (equivalent-time sampling, F5-ETS, MCU only)

HOR > Acquisition `ETS` (SCPI `:ACQuire:MODe ETS`). No FPGA change: the bus reads of a run equal Sample's.
- Bins: at INTERP timebases (ratio >= 5 columns per sample) each running, non-Single, edge-triggered record whose trigger
  crossing is found (unclamped skip, bracket step >= 8 codes) is placed to a sub-sample column by a 16-tap windowed-sinc
  crossing on the raw samples (`trig_align::ets_place`, ETS reads only; the drawn skip is unchanged). Each source sample
  goes to the bin of its column (1 column, 2 when ratio > 20): first hit = the sample, then mean += (v - mean) / 4.
- Lock (ETS-FASTLOCK, review 2026-12-21-ets-multiedge-fable): drawn from the bin means once no run of more than 3
  adjacent trigger-lane bins is empty (`ETS_MAX_GAP`) and the 20-entry residue histogram is balanced (each entry within
  1/4..4x of the mean, +-2 records slack); until then the frame equals Sample. An empty bin is drawn on the line of its
  nearest filled neighbours, an outer empty bin on the line of the two nearest filled bins; the trace refines as the
  bins fill (host: lock within 40 records, first locked 50 MHz trace <= 12.5 codes = below Sample's 16.68, settled
  1.9). The histogram entry is the record's bin class. Cleared on a setup change, RUN after STOP and after 256
  records without lock. HOR cell: `ETS` grey filling, white locked, orange `ETS?` timeout. Console `ETS?`
  (debug-cmds): state, bins, fed / rejected, histogram.
- Limits: edge >= 1 sample period (a faster edge never locks), the signal asynchronous to the sample clock (a
  commensurate phase times out), measure and decode stay real-time (byte-equal to Sample). Single, Math / FFT / XY,
  64K and segmented records draw real-time. RAM: 60 B in the Hold buffer (ETS and Hold modes exclude each other).

## 3. Not kept
- Two-sided configurations (W[19:17] != 0), the per-side
  banks and per-side triggered flags, the sub-sample phase register chain: the stock firmware writes none of them (its 0x31
  packer writes bits 7:0, 13:12, 16:14). The stock advanced trigger block is replaced by the S4-4 types (§2.1), which have
  their own native rows. HYPOTHESIS: W[19:17] != 0 decodes as the single-source table.
- Stock trigger latency (5 clocks): the recorder places the window from `idx`, not from clock time.
- Frequency-counter comparator band: streaming stats (docs/37).

## 4. Verification: `fpga/verify/trigger/verify.sh`
Directed + random testbench on the emitted Verilog (constructor args `tick_bits`, `timeout_bits`, `mean_bits` shrink
the auto / mean counters for the testbench build): ramps and random signals in DUAL and SINGLE, rising / falling,
absolute and relative levels, both sources, one event per arm, idx = beat of the crossing, auto tick + timeout, 0x30
force, 0x3C, means. S4-4: `fpga/verify/trigger/ref_model.py` (a sample-level reference model, no amaranth) generates
seeded random vectors for every type x condition in DUAL and SINGLE, and the RTL must equal it (72 vectors, V2655).
The model is independent of the RTL structure (elapsed times as beat differences) but SHARES the RTL's semantics
(per-sample zones, timer restart rules, runt depth and window inside states): its random vectors prove RTL = model,
not RTL = intent; the intent is pinned only by the directed vectors with literal expectations and their damages
(item-4 review F3). `mcu/fpga-model/src/trigger.rs` is a register-for-register port of the RTL (MCU-side model), no
independent evidence; testbench
phase F holds the holdoff at 0, 1, 2 and 2^20 clocks; one damage per type and one for the holdoff must FAIL. Damage: low compare made inclusive -> must FAIL. S4-4 runt-neg D2 (V2690): 19 directed dither / peak / narrow / saturation vectors for `RUNT_DEPTH` = 4 plus a depth-removed damage (sim 947 / 0, damage 10 / 10). REVIEW-TARGETS item 4 D3 / D4 (boundary vectors, expected clocks hand-derived from this document alone, `bnd_*` in `ref_model.py`): pulse and slope x ">" / "<" x DUAL / SINGLE x T 0..3 (falling for T = 1) with elapsed T-1, T, T+1 and 0 (SINGLE: same clock, slot 1 -> slot 0 of the next clock = elapsed 1, all four start / end slot phases; slope jumps), timeout T 0..2 (48 vectors); pulse T = 65535 / 65536 / 65537 with elapsed T-1, T, T+1 in both conditions and "<" T = 65536 with elapsed 0 (7 `bnd_long_*` vectors of ~200k clocks, last in the file; `tb_trigger_ref.v` parameter LONG = 0 skips them). Quick synthesis (s7_trigger_s44d): LUT 365, FF 479, 0 MULT18, 0 BRAM (+41 LUT / +11 FF vs s7_trigger_s44b: LUT 324, FF 468, V2664).
Item-4 D1 / D2 (window inside state): 8 directed window vectors, minimum firmware band (hi 6, lo -6), +-1-code dither at
hi and at lo, rising (leave) and falling (enter), DUAL and SINGLE, three slow crossings each way per vector: the real
event clocks equal a literal list from the construction (first sample at / past the threshold after the inner band, or
first inner sample after the outside; re-armed every second clock so no qualified beat hides), and the rule without
hysteresis gives more events; refdmg 'window hysteresis removed' must FAIL. D6: `sat()` asserts a signed(9) sum,
`RUNT_DEPTH` asserts 0 < d < 128; tb phase E checks relative sums 127 / 128 / -128 / -129 and one threshold saturated
with the other not on pulse width / slope, with the inner thresholds `thr_in_hi` / `thr_in_lo`. 
Restart vectors (`restart_rows` in `ref_model.py`): a write next to an edge, the edge at clocks 0 .. 3 after it = two and
one beats before the first beat of the new settings, at that beat and one after it: pulse width, timeout and serial with
the same values written again, and one vector each for slope, level and source; a serial bit time of 2^20.
