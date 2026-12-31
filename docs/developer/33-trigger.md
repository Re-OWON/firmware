# 33 - Trigger

Specifies the trigger: edge / level compare with hysteresis on the `raw` stream, auto and force, the running mean, and
the trigger hand-over to the recorder (docs/31 §2).

- **Code:** `fpga/scope/trigger.py`, `fpga/scope/trigser.py` (serial pattern engine), clock domain `core`.
- **Verification:** `fpga/scope/verify/trigger/verify.sh`.
- **Origin:** own design. Taken over from the original instrument, because they suit the user: the fixed auto wait (0.54 s,
  longer than every screen that waits for a trigger in Auto), Force in Normal and Single only, the level relative to the
  running mean (trigger coupling AC) and two thresholds per channel. The types, the holdoff, the level qualifier and the
  serial engine are specified here; section 4 says what they are verified against.
- **Rows** (docs/46 §4, names there, addresses there): `cmd_force`, `trig_source`, `trig_slope`, `trig_sweep`,
  `trig_level_mode`, `trig_hi_ch1`, `trig_lo_ch1`, `trig_hi_ch2`, `trig_lo_ch2`, `trig_time_lo` / `trig_time_hi`,
  `trig_holdoff_lo` / `trig_holdoff_hi`, `trig_type`, `trig_mean_ch1`, `trig_mean_ch2`, the serial rows `ser_pattern_0` ..
  `ser_pattern_3`, `ser_mask_0` .. `ser_mask_3`, `ser_cfg`, and the status bit `trig_seen`. The settings of the block are
  the struct `TriggerSettings`; it also holds `ch_enable`, which belongs to the front-end rows.

## 1. Contract
| Item | Behaviour | Rows |
|---|---|---|
| source | `trig_source` = 0: channel 1 (group a, lane 0), 1: channel 2 (group b, lane 1); in DUAL beats the chosen channel's sample is used twice. SINGLE beats have one channel and ignore the row. The other channel is the clock line of the serial types and the level qualifier of the edge type (§2.1) | `trig_source` |
| levels | hi and lo per source channel, 8-bit signed (the row word is cut to 8 bits); the source's pair is used | `trig_hi_ch1`, `trig_lo_ch1`, `trig_hi_ch2`, `trig_lo_ch2` |
| relative | `trig_level_mode` = 1: threshold = level + the integer part of the running mean of the source channel, saturated to -128..127; any other value: the level alone | `trig_level_mode` |
| hysteresis | state 1 at sample >= hi, 0 at sample <= lo (and < hi), else held; rising event = state 0 -> 1, falling (`trig_slope` = 1) = 1 -> 0 | `trig_slope` |
| SINGLE | 250 MSa/s: two samples per clock in time order (lane 0 then lane 1); `lane` = the one that changed the state | - |
| packed SINGLE | (docs/32 §1) only group a, the recorded one: its sample is used twice; `lane` = the interval of the event's beat in its element, 0 = interval n, 1 = n + 1 (raw `second`) | - |
| auto | `trig_sweep` = 0: a tick every 2^20 clocks (8.39 ms) forces a trigger unless the source channel is enabled (`ch_enable`) and an event came less than 2^26 clocks ago (0.537 s; counted in ticks, so the first forced event comes 64 to 65 ticks after the last real one). The time is the same at every time base: it exceeds the longest screen that waits for a trigger in Auto, 0.24 s at 20 ms/div (from 50 ms/div on Auto rolls) | `trig_sweep`, `ch_enable` |
| force | `trig_sweep` != 0 (normal / single): each write to `cmd_force` forces one trigger (`cmd.cmd_force`); in auto sweep the command does nothing, a forced frame is redundant there: the auto tick gives one without a trigger | `cmd_force` |
| running mean | per group: sum of the lane's samples over 2^25 clocks (0.27 s), over 2^22 clocks (33.6 ms) for 0.4 s after a change of the front end (section 2, Running mean), latched at each period end as a signed 16-bit value = codes x 256 (8 integer + 8 fractional bits; the integer part feeds the relative levels) | `trig_mean_ch1`, `trig_mean_ch2` |
| trig_seen | status bit (docs/46) = the source channel's `ch_enable` bit while the auto timeout runs: until the 64th tick after the last real event, 63 to 64 ticks (power-up counts; forced events do not), in scan mode too, else 0 | `trig_seen` (status) |
| type | `trig_type` [2:0] = 0 edge, 1 pulse width, 2 timeout, 3 runt, 4 slope, 5 window, 6 serial pattern (§2.2); 7 is reserved: no signal event. A type decides its event at the sample that ends it, with that beat's `idx` / `lane`; type 0 with holdoff 0 is the plain edge trigger | `trig_type` |
| condition | `trig_type` [3] = 0 longer than the time, 1 shorter; acts for pulse width and slope only, timeout and runt are always "longer" | `trig_type` |
| time | 32-bit count of 8 ns clocks, pulse width / timeout / slope only (runt and window ignore it; the serial type reads it as its bit time, §2.2); the low word waits and both words change when the high word is written | `trig_time_lo`, `trig_time_hi` |
| holdoff | 32-bit count of 8 ns clocks, 0 = off; low word waits as for the time; a real (not forced) event fires H + 2 clocks after the last real event or later (H = the count); forced events are not gated and do not restart it | `trig_holdoff_lo`, `trig_holdoff_hi` |

The window position relative to the trigger is the recorder's, from `idx` (docs/47 section 4).

## 2. New inside
Pipeline on the raw stream, one register between the stages (`LATENCY` = 6 clocks raw beat -> `event`):
1. samples: the two samples of the source channel (DUAL and packed SINGLE: the same one twice);
2. zones: each sample against the thresholds;
3. qualifier: the state after each sample and the event of the selected type (§2.1);
4. wait: one clock for the serial engine (§2.2);
5. merge: qualifier or serial engine;
6. event: armed, not yet fired and holdoff over, or a forced event.

One event per `arm` rise; `idx` = raw `idx` of the event's beat, carried through the stages, so `LATENCY` does not move the
trigger point; `forced` = auto tick / `cmd_force`. The hysteresis state runs always (also while not armed), so the first event after arm
needs a real crossing.

**Restart rule:** a write to a trigger row other than the four thresholds restarts the qualifier, whether armed or not and also when it repeats the old
value. The rows reach their stages at different clocks, so the beats around the write are blanked: from the one that enters in
the clock before the write to the restart beat, which enters 2 clocks after the write (`SETTLE`) and is the first one judged by
the new settings alone. A blanked beat fires no event and starts no pulse, runt or slope time and no serial frame, because a change of the state
there can come from the write alone (a level moved across a constant signal, the other channel). The hysteresis state and the
window state run on, so from the beat after the restart beat on every event is reported at its exact beat. The price is an
event inside these 4 clocks (32 ns). The write also ends a running holdoff: the first event after the restart beat fires and
starts the holdoff with its new time. The facade gives the restart as one pulse (`trigger_restart`), high in the first clock of
the new value; a write to any W row of the trigger window but the thresholds restarts it (`trig_sweep` and the serial rows included); the channel enable row (`ch_enable`) and the commands do not.

**Threshold rule:** a write to `trig_hi_ch1`, `trig_lo_ch1`, `trig_hi_ch2` or `trig_lo_ch2`, alone or in a burst, restarts
nothing: a running holdoff, pulse, timeout, runt or slope time and a running serial frame go on. The firmware writes these rows
while the trigger is armed, as they follow the height of the signal. The facade gives the write as the pulse `thresholds_written`.
All thresholds take the same way to the compare, so each write has one first beat judged by the new value, 2 clocks after
the write. Only there can the state of the qualifier change by the write alone (a threshold moved across the level of the signal), and
that cannot be told from an edge in the same beat. So for each write:
- A change of the state in this beat is no event. The price is a real event in this one beat (8 ns).
- The state is the new one from this beat on. No pulse, runt or slope is timed from the change, so a pulse that was running ends
  without an event and the next one is measured from its own edge. A window the signal is now inside of can be left with an event.
- Timeout: a line that becomes idle by the write starts its time with this beat; one that is no longer idle has no timeout. If it
  stays idle, the time runs on and fires at its exact beat, and a timeout that has fired does not fire again.
- Serial: a change of the data line (I2C, SPI: or of the clock line) drops the running frame, starts none, and the rest of the line
  counts from there. For this the engine stops for the next beat too.

If the state does not change, a time that is running has its start by the old thresholds and its end by the new ones.

**Running mean:** the thresholds of the relative levels follow the mean, so a ripple of the mean moves the trigger point.
A sine of f Hz leaves up to |sin(pi f T) / (pi f T)| of its height in a mean over T: at 50 Hz 16 % for 2^22 clocks, 2 %
for 2^25. Measured on the instrument with the mean over 2^22 clocks (sine of 4 divisions, Auto, 20 frames), the edge
spread sideways by 4.05 px at 50 Hz and 5 ms/div with trigger coupling AC, 0.33 px with DC; 0.67 px at 1 kHz with AC. The
limit is 2 px, so the mean covers 2^25 clocks = 8 blocks of 2^22.

- After a V/div, position, coupling, bandwidth limit or invert change the input moves for up to 0.4 s (attenuator relay).
  For 12 blocks (0.40 s) from the end of the block of the change each block gives a mean of its own, so a Single that arms
  when the input has settled has the mean of the new input. Then the long sums start, clean of the move. During these 0.4 s, and until the first
  long mean 0.27 s later, a 50 Hz signal has the larger ripple.
- The facade gives the change as one pulse (`front_end_changed`), only when a front-end row gets another value: the
  firmware writes these rows at every start, and Run or a time base key does not shorten the mean. A long sum with a change in it is dropped.
- A DC step of the input itself is no front-end change: the level and its marker follow it after 0.27 to 0.54 s. Until then
  Auto shows the signal untriggered if it does not cross the old level.

**Timeout consumed:** a fired timeout ends its idle stay one clock after the event's decision (a register). The up to 4 later
beats that are already on the way are removed with it. If a next idle stay is due within these 4 beats it is lost too. That
needs a time of 0 or 1 clocks; from 2 clocks on (the shortest time the firmware writes, 16 ns) nothing is lost.

The recorder's stop request is the row `stop_req` (docs/47 section 4).

### 2.1 Types and holdoff
Zones: per sample high = at hi, low = not above lo (hi wins when lo >= hi), mid = between. For a rising slope "active" =
high and "idle" = low, for a falling slope the reverse. The types, from the same two comparator bits per slot:
- **Pulse width (1):** the event is the edge back to idle; the time since the edge to active is compared with the time ("Longer"
  / "Shorter"). A rising slope measures a high pulse, a falling slope a low pulse.
- **Timeout (2):** the hysteresis state has been idle for longer than the time. The idle stay begins with an edge to idle or, on a
  line that is already idle, with the restart beat of a settings write. It fires at the instant the time is passed, once per idle
  stay: on a silent bus T + 1 beats after the restart beat. A line that is not idle at the restart beat needs its edge to idle.
  A timeout passed while unarmed or in holdoff fires at the first armed / holdoff-free clock (once per idle stay).
- **Runt (3):** a signal that leaves idle into the mid zone and returns to idle without reaching active, mid time at least 2
  clocks (16 ns); the time register is ignored. Depth hysteresis (`RUNT_DEPTH`): the excursion must go at
  least 4 codes past the idle-side threshold (thr_lo + 4 for a rising slope, thr_hi - 4 for a falling slope, saturating to
  -128..127); runts shallower than 4 codes past the idle-side threshold do not fire (they are noise / dither at the threshold).
- **Slope (4):** the edge to active that came from idle through the mid zone; the time from leaving idle is compared with the
  time. A jump idle -> active inside one clock counts as elapsed 0: shorter than any time, never longer. The time runs
  from the LAST leaving of idle to the first active sample (the counter restarts at every zone change): noise at the
  idle threshold makes it short by up to the noise / band fraction of the edge time (2 codes p-p in the 13-code band:
  ~15 %).
- **Window (5):** an `inside` state with depth hysteresis: set by a sample in [thr_lo + 4, thr_hi - 4]
  (`RUNT_DEPTH` codes inside the band, saturating as for runt), cleared by a high or a low sample, held by the other
  mid samples; power-up 0 (outside); it runs at every type. Rising slope: the event is its clear (the signal leaves
  the band); falling slope: its set (the signal enters the band); the time register is ignored. A slow crossing with
  +-1-code noise at hi or lo changes it once (the noise never reaches the inner band), so one event per crossing and
  none of the other direction; a DC level at hi / lo fires nothing. A jump across the whole band without an inner sample
  (below lo -> above hi inside one sample) is no window event (the signal was never inside); a band with hi - lo < 8
  has no inner code and never fires (the firmware's smallest band, 13 codes, leaves 5 inner codes).

Thresholds: types 0, 1, 2 keep the edge hysteresis H (rising: hi = level, lo = level - H; falling: hi = level + H, lo =
level), so widths are taken at hi (rising) and at lo (falling), H apart: a slow edge makes a pulse measure longer or shorter
by its crossing time of H. H is 24 codes for a channel at 10 mV/div with its bandwidth limit
off, where the noise is largest, else 12 (firmware `edge_hyst`). For types 0 and 1 the source gets another H where its records are
low (max - min, noise included; half of it is less than H or than the noise): half their height, at least the height of the noise
alone, half of it past the level (rising: hi = level + H / 2, lo = hi - H), so that a low signal triggers with the level at its
middle (`Hyst::of_height`). The noise is 29 codes at 10 mV/div and 17 at 20 mV/div, 12 at both with the bandwidth limit on, 8 at
50 mV/div, 6 at 100 mV/div, 5 from 200 mV/div on (`noise_height`); a lower record shows no signal and changes nothing. At 10 and
20 mV/div without the limit the noise carries a signal of 10 mVpp over both thresholds. A height counts for its range only and needs a record of at least one period of the frequency counter; it
follows a change of more than 4 codes, downwards after 4 lower records in a row. Without records (Normal, no trigger) it stays:
a small signal after a tall one does not trigger there until the range changes or the sweep is Auto. Types 3, 4, 5 use a band around the level, hi = level +
half band, lo = level - half band, with the band 0.5 / 1 / 2 / 4 div = 13 / 25 / 50 / 100 codes (25 codes per div, firmware
`band_codes`); the firmware keeps the band inside +-112 codes (a sample is limited to +-127 before the channel
gain, below 1.0 on a calibrated instrument, so a threshold at 127 is never met): the level can be set only as far as the
band around it fits (`clamp_level`), so the level mark is the middle of the band. Two cases move the band inwards and leave
the mark: Coupling AC when the mean moves after the setting, and one channel alone when the trim of its ADC halves ends the
samples below 112 codes (`levels_within`). Relative levels (mean + level) saturate to -128..127 for every type.
Timer: ONE 33-bit down-counter in the 125 MHz core clock, so the resolution is 8 ns at every timebase, also in SINGLE
(two samples per clock; a start and an end inside one clock = elapsed 0). SINGLE widths are therefore +-1 clock: the
time is counted in clocks from the clock of the start sample to the clock of the end sample, whichever slot (4 ns
phase) each one is in. The 32-bit time gives at most 2^32 - 1 clocks
= 34.4 s; the lower limit is 16 ns (">" needs more than one clock; runt mid time >= 2 clocks), and the firmware clamps
every time to at least 2 clocks (`ns_to_clocks`, rounded half up). The menu offers a 28-entry 1-2-5 table 20 ns .. 20 s.
A time shorter than the sample period of the timebase still triggers, but the record shows it only in Peak (judgement).
Holdoff: a second 33-bit down-counter, loaded with H at each real event, so the next one
fires H + 2 clocks after it or later (H = 0: 2 clocks = the shortest re-arm, no holdoff); a qualified event fires only once it is
negative, so an event that qualifies while the holdoff runs is ignored and the next qualifying one after it fires. A write to a trigger
row other than a threshold ends a running holdoff (section 2).
The firmware writes the menu time in clocks as H, so the shortest distance is 2 clocks (16 ns) longer than the menu time.
The holdoff is effective only above the re-arm interval (record + read-out):
Single cycles at 500 us/div measured <= ~26 ms at 4K and <= ~9 ms at 8K (measured on the unit), so a holdoff below
~30 ms changes nothing visible. The auto timeout and the auto tick restart at the qualified event, not at the raw edge
(type 0: the same).
Scan: the recorder's arm excludes scan, so no type and no holdoff acts there. A type change restarts the acquisition
(firmware). Write order: time and holdoff first, type last. The menu is specified in the design notes (not published).

**Level qualifier (type 0 only).** With `qualifier.on` = 1 an edge of the source is an event only while the other channel has the
wanted level: high (`qualifier.low` = 0) or low (1). The level is the hysteresis state of the other channel with its own hi / lo
pair (between the two the last level counts), taken at the beat of the edge: a level that changes in the same beat counts with its
new value. An edge with the wrong level is no event: it starts no holdoff and does not restart the auto timeout. SINGLE beats hold
no sample of the other channel, there the qualifier has no effect. The other types ignore it. `top.py` feeds this
port of the trigger block from `trig_type` [4] (`on`) and [5] (`low`); a write to the row restarts the qualifier like any trigger row.
The app writes one trigger level to the pairs of both channels, each with the edge hysteresis H of its channel. With trigger
coupling DC it is one voltage: the pair of the other channel lies at the position of that channel plus the level converted to its V/div
and probe factor, so high and low mean above and below the voltage of the trigger level, not its line on the screen. An inverted
channel counts as it is shown. With coupling AC (relative) both pairs get the same offset in codes and each lane adds its own mean.
The clock channel of I2C and SPI (§2.2) gets its pair by the same rule.

### 2.2 Serial pattern trigger (type 6)
`fpga/scope/trigser.py` (owner `trigger.py`: its `hit` joins the other types at pipeline stage 5). Type 6 = `trig_type` [2:0] = 6.
One generic bit-pattern engine for UART / LIN / CAN (async), I2C and SPI: a frame starts at a start condition, takes N = 2 .. 64
samples of the data line's hysteresis state (the same state the edge type uses; thresholds from the level rows) and hits
iff `(samples ^ ser_pattern) & ser_mask == 0` at the N-th sample. Bit order: sample i of the frame lands at pattern bit
N - 1 - i (the first bit on the wire = the highest pattern bit, so the pattern reads like the frame). Rows (docs/46): `ser_pattern_0` .. `ser_pattern_3` and `ser_mask_0` .. `ser_mask_3` (low word first), `ser_cfg` ([5:0] N - 1, [7:6] mode,
[8] SPI clock polarity, [12:9] idle count K, [14:13] framing), `trig_time_lo` / `trig_time_hi` = the bit time T.
Modes (ser_cfg [7:6]):
- 0 async: start = the data edge in the slope direction (the falling bit of the slope row, as for the edge type) while no frame runs and the idle rule below holds; sample i at
  (T >> 1) + i x T clocks after the start clock (the middle of bit cell i, the start bit = cell 0), T = the bit period in
  8 ns clocks (16 .. 2^20 - 1). The tolerance is the host's: N x |period rounding error| < 0.25 bit (decode_patterns).
- 1 I2C: start = data falls while the clock channel is high (this clock and the one before; a repeated START restarts the
  frame); samples at the clock's rising edges. DUAL beats only (data = one channel, clock = the other).
- 2 SPI: start = the first clock edge of the selected polarity after a pause of the clock, also inside a frame; that edge
  is sample 0, the next N - 1 edges of that polarity follow. DUAL only. K and T are not used.

Pause of the SPI clock: more than 4 clock periods from one selected edge to the next, or more than 2^20 clocks (8.4 ms)
since the last selected edge or the restart beat of a settings write. The period is measured between two selected edges
after the write; until then only the 8.4 ms count. So the first word after a settings write or a start triggers if the
clock rested for 8.4 ms since the write; a write in the middle of a word opens no frame in that word.
Idle rule (mode 0): the idle count steps on the line's sample grid, (T >> 1) + i x T clocks after its last
change of the data line and saturates at 15; a start needs count >= K, i.e. the line unchanged for
more than (T >> 1) + (K - 1) T clocks = K bit cells seen at their centres = >= K - 0.5 bit periods (not K: UART with K = 1
and back-to-back bytes has its next start bit edge exactly one bit after the last stop-bit change at +-2 % baud error).
A write to any trigger row but the thresholds counts as such a change at the first beat of the new settings, so rest before the write
opens no frame: after a write the line has to rest for K cells again. The same holds after power-up and while the engine
is stopped.
Timing: the hit is a register, valid one clock after pipeline stage 3; the trigger's stage 4 waits for it, so `trig.idx` =
the raw `idx` of the beat of the last sample, lane 0 (no correction by the MCU). From there the event takes the same path
as every other type (arm, holdoff, auto). A write to any trigger row but the thresholds stops the engine until the restart beat
(§2), a last sample in that time included, so a frame started before a write never fires. The time row has 32
bits, the engine 20: a longer time counts as 2^20 - 1.
Leaving type 6 aborts it. SINGLE beats: modes 1 / 2 never run (async runs). The engine's `single`
input is `beat.single` of pipeline stage 0 (the entry b + 2 for beat b), not stage 3; the cycle model matches it, and it
is harmless while `single` is static for a timebase (it only changes with the timebase, which restarts the acquisition).
#### What the firmware writes
Every combination of engine options that `mcu/scope-core/src/serial_rows.rs` (`trigger_rows`) can write; the engine has to
support these and no others. F = bits of one UART frame (start, 7 or 8 data bits, parity if set, stop) = 9, 10 or 11.
T = `trig_time` in 8 ns clocks.

| protocol | mode | framing | N | K | T |
|---|---|---|---|---|---|
| UART one byte, Modbus (1-Wire, NEC with decode off: as UART) | async | plain | F | 1 | 63 .. 104167 (2 Mbit/s .. 1200 bit/s) |
| DMX512 | async | plain | 10 | 1 | 500 (250 kbit/s) |
| UART two bytes | async | UART pair | 2 F | 1 | as UART one byte |
| LIN (sync byte, ID byte) | async | UART pair | 20 | 1 | 1085 .. 104167 (115200 .. 1200 bit/s) |
| CAN 11-bit ID, + data byte | async | CAN | 19, 27 | 6, fixed in the engine | 125 .. 12500 (1 Mbit/s .. 10 kbit/s) |
| CAN 29-bit ID, + data byte | async | CAN | 33, 47 | 6, fixed in the engine | as CAN 11-bit |
| I2C address, + data byte | I2C | plain | 8, 17 | 0 | 0 (not a bit period, not used) |
| SPI | SPI | plain | 8 | 0 | 0 (not a bit period, not used) |

Limits the firmware keeps: N >= 2; mask bits above N - 1 are 0; N even for the UART pair; T >= 16 for async
(checked at compile time against every bit rate of the menus). I2C and SPI use neither T nor K.

Framing (ser_cfg [14:13], async mode only; the other modes use plain):
- 0 plain: N samples, one bit period apart.
- 1 CAN: after 5 equal samples the next one is a stuff bit: it is not taken. A 6th equal sample drops the frame. Every
  start edge inside the frame restarts the bit grid (next sample T >> 1 clocks after the edge, then every T); it adds or
  drops no sample. A sender may be about 5 % off (half a bit over at most 10 bits between two such edges); the vectors
  check +-3 %. A frame starts after 6 idle bits, one more than stuffing allows inside a frame; K of ser_cfg is not used.
- 2 UART pair: two bytes of F = N / 2 bits. After each byte the frame waits, without a time limit, for the next start
  edge, which restarts the bit grid. From the second byte on every byte is compared together with the one before it, so
  the pair matches anywhere in the data, also across a gap or inside a burst. The frame ends only when a trigger row other than
  a threshold is written, or a threshold that changes the line (section 2). Bytes are framed from the first idle gap: a start in the middle of a burst can misframe until then.

The clock of the hit does not depend on mode, framing or N. I2C and SPI take one clock edge of each polarity per 2 beats,
the fastest the hysteresis state can show.

What a match does not say: LIN compares the sync byte 55 and the ID byte, so a data byte 55 followed by a byte equal to the
ID byte matches too; the LIN break is the pulse-width type (section 2.1). SPI compares the first word after a pause of
the clock (more than 4 measured clock periods, or 8.4 ms since its last edge or a settings write). CAN compares the ID and
the first data byte. The I2C / SPI clock channel uses the level rows of its own channel (the one that is not the source).
Verification: type-6 vectors in `ref_model.py` / `tb_trigger_ref.v` (§4); the engine is not ported to the MCU model.

## ETS (equivalent-time sampling, MCU only)

HOR > Acquisition `ETS` (SCPI `:ACQuire:MODe ETS`). No FPGA change: the bus reads of a run equal Sample's.
- Bins: at INTERP timebases (ratio >= 5 columns per sample) each running, non-Single, edge-triggered record whose trigger
  crossing is found (unclamped skip, bracket step >= 8 codes) is placed to a sub-sample column by a 16-tap windowed-sinc
  crossing on the raw samples (`trig_align::ets_place`, ETS reads only; the drawn skip is unchanged). Each source sample
  goes to the bin of its column (1 column, 2 when ratio > 20): first hit = the sample, then mean += (v - mean) / 4.
- Lock: drawn from the bin means once no run of more than 3
  adjacent trigger-lane bins is empty (`ETS_MAX_GAP`) and the 20-entry residue histogram has no excess (no entry above
  4x its share + 2 records nor above the limit on one residue, `Hold::ets_locked`; halved every 256 fed records, so it
  judges the last few hundred); until then the frame equals Sample. An empty bin is drawn on the line of its
  nearest filled neighbours, an outer empty bin on the line of the two nearest filled bins; the trace refines as the
  bins fill (host: lock within 40 records, first locked 50 MHz trace <= 12.5 codes = below Sample's 16.68, settled
  1.9). The histogram entry is the record's bin class. Cleared on a setup change, RUN after STOP and after 256
  records without lock. HOR cell: `ETS` grey filling, white while the trace is
  drawn from the bins (a real-time trace of Single, Math or a slower timebase is grey again), orange `ETS?` timeout. Console `ETS?`
  (debug-cmds): state, bins, fed / rejected, histogram.
- Ratios: ETS runs at 5, 10, 20 and 40 columns per sample, the only ones of a window from 5 on (test
  `ets_ratios_are_5_10_20_40`).
- Rise time of the locked trace (host model: 16 runs; edges of 1.5, 2.5 and 4 samples, 1 code rms noise, random phase;
  rms error over the runs, "single" = `Timing` over one record). Over 64 records from the lock on: 1.6 to 3.3 % of the
  rise (test `locked_ets_rise_time_is_within_10_percent`), single 3.4 to 22 %. At the first locked record: 2.0 to 5.5 %,
  at most half of the single error in 5 of the 9 cases of ratios 5, 10 and 20.
- Why the lock does not wait for full bins: a "ready" state after the lock, every trigger-lane bin hit k times, was
  measured in the same model. Error at most half of the single error in 7, 7 and 9 of the 9 cases for k = 1, 2 and 4,
  but at ratios 10 and 20 it takes 2.5 to 5.3, 5.4 to 7.0 and 6.3 to 12 times the records of the lock (filling every
  residue class is a coupon collection, about n ln n records for n classes). The placement error is 0.0 mean, 0.9 column
  rms; with the true placement 6 of 9 cases at the first locked record instead of 5: a trigger-fraction register in the
  FPGA would gain little there.
- Limits: edge >= 1 sample period (a faster edge never locks), the signal asynchronous to the sample clock (a
  commensurate phase times out), measure and decode stay real-time (byte-equal to Sample). Single, Math / FFT / XY,
  64K and segmented records draw real-time. RAM: 60 B in the Hold buffer (ETS and Hold modes exclude each other).

## 3. Not implemented
- The original design's two-sided trigger configurations with per-side banks and per-side triggered flags, and the sub-sample
  phase register chain: the original firmware does not use them. Its advanced trigger block is replaced by the trigger types
  of §2.1.
- The original trigger latency of 5 clocks: the recorder places the window from `idx`, not from clock time.
- Frequency-counter comparator band: streaming stats (docs/37).

## 4. Verification: `fpga/scope/verify/trigger/verify.sh`
Directed + random testbench on the emitted Verilog (constructor args `tick_bits`, `timeout_bits`, `mean_bits` shrink
the auto / mean counters for the testbench build; the mean over a 50 Hz sine in the scale of its block, a step of the input and a Single after a front-end step are rows of it): ramps and random signals in DUAL and SINGLE, rising / falling,
absolute and relative levels, both sources, one event per arm, idx = beat of the crossing, auto tick + timeout, `cmd_force`, trig_seen, means. `fpga/scope/verify/trigger/ref_model.py` (a sample-level reference model, no amaranth) generates
seeded random vectors for every type x condition in DUAL and SINGLE, and the RTL must equal it (72 vectors).
Two more random sets run on it: 1200 settings writes of the types 0 - 5 while armed, at least 5 clocks apart, at any place
of the signal; and 70 vectors of serial frames of every line and frame type (bit time, N, K and mask at random; wrong bits,
jitter, glitches, slow edges, frames cut off, also by a settings write). `ref_model.py OUT TXT SEED` makes other sets.
The model is independent of the RTL structure (elapsed times as beat differences) but SHARES the RTL's semantics
(per-sample zones, timer restart rules, runt depth and window inside states): its random vectors prove RTL = model,
not RTL = intent; the intent is pinned only by the directed vectors with literal expectations and their damages.
`mcu/fpga-model/src/trigger.rs` is a register-for-register port of the RTL (MCU-side model), no
independent evidence; testbench
phase F holds the holdoff at 0, 1, 2 and 2^20 clocks; one damage per type and one for the holdoff must FAIL. Damage: low compare made inclusive -> must FAIL. Runt depth: directed dither / peak / narrow / saturation vectors for `RUNT_DEPTH` = 4, each with the exact beats of its real events (none for the dither, shallow, narrow and saturated rows; derived by hand from the pulse ends); the damage 'runt: no minimum depth' must FAIL. Boundary vectors (expected clocks hand-derived from this document alone, `bnd_*` in `ref_model.py`): pulse and slope x ">" / "<" x DUAL / SINGLE x T 0..3 (falling for T = 1) with elapsed T-1, T, T+1 and 0 (SINGLE: same clock, slot 1 -> slot 0 of the next clock = elapsed 1, all four start / end slot phases; slope jumps), timeout T 0..2 (48 vectors); pulse T = 65535 / 65536 / 65537 with elapsed T-1, T, T+1 in both conditions, "<" T = 65536 with elapsed 0, and ">" T = 131073 (above 2^17) with elapsed T and T + 1 (8 `bnd_long_*` vectors of 200k to 260k clocks, last in the file; `tb_trigger_ref.v` parameter LONG = 0 skips them).
Window inside state: 8 directed window vectors, minimum firmware band (hi 6, lo -6), +-1-code dither at
hi and at lo, rising (leave) and falling (enter), DUAL and SINGLE, three slow crossings each way per vector: the real
event clocks equal a literal list from the construction (first sample at / past the threshold after the inner band, or
first inner sample after the outside; re-armed every second clock so no qualified beat hides), and the damage
'window: no hysteresis' must FAIL. `sat()` asserts a signed(9) sum,
`RUNT_DEPTH` asserts 0 < d < 128; tb phase E checks relative sums 127 / 128 / -128 / -129 and one threshold saturated
with the other not on pulse width / slope, with the inner thresholds of the runt and window types.
Restart vectors (`restart_rows` in `ref_model.py`): a write next to an edge, the edge at clocks 0 .. 4 after it = two and
one beats before the restart beat, at it, and one and two after it (only the last two count): pulse width, timeout and serial with
the same values written again, and one vector each for slope, level and source; a serial bit time of 2^20; a write while armed on
constant levels (edge, window, pulse width: no event until the signal moves; timeout: one event T after the restart beat when the line
is idle under the new settings, none when it is not, one event per stay) and in a running holdoff.
Threshold vectors (`threshold_rows.py`, the hi and lo row 10 beats apart): in a running holdoff (an edge in its last beat and one
beat after it, and another row that ends it), in a running pulse, slope, runt and timeout time (the exact length over both writes), a
timeout due at the write, constant levels where the write alone changes the state, serial frames; and 1200 random writes.
