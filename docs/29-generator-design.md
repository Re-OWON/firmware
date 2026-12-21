# 29 - Generator (AWG) core design

Specifies the generator core in the DAC clock domain: one phase accumulator, the 1024-point table with clean-jump
information, linear interpolation. The outer contract (registers, hand-over, band PWMs, output stage) is docs/42.

- **Code:** `fpga/hds307s/gen_core.py` (`Points`, `Timebase`, `Source`), used by `fpga/hds307s/gen.py` (which also holds the
  atomic phase step hand-over, §3).
- **Verification:** `fpga/verify/gen/verify.sh` (through the generator block); the MCU side of the table (the jump
  rule and the point computation) has host tests in `mcu/fpgamap/src/gen.rs`.
- **Stock behaviour it is modelled on:** the stock generator's register meanings (../docs/10) and output waveforms;
  designed from scratch, not a port: latency and edge details may differ, waveforms and interface timing are kept.

## 1. Contract (inputs of the core, `dac` domain)

| Input | Meaning |
|---|---|
| `phase_inc` (40 bit) | phase step per DAC clock; the MCU writes f x 2^40 / 125 MHz (step 114 uHz); table index = top 13 bits of the phase (`PHASE_BITS`, `ADDR_BITS`) |
| points | 1024 points of 14 bit at the point address (`gen_ptr`, 0..1023), each written with its 4-bit jump info (`gen_jump`: [3] clean jump, [2:0] step position 0..7 in the segment) - docs/46 §4 rows 0x89, 0x8D, 0x8E |
| `clear` (`phase_clear`) | phase to 0 when a changed setting arrives in the dac domain and keep phase (gen_mode [2]) is 0 (docs/42 §2) |
| `stop`, `trigger`, `burst`, `manual`, `count` (16 bit), `period` (32 bit) | the burst gate (§3, docs/42 §3): stop = any changed setting (returns to idle), trigger = a manual start event |
| outputs | the interpolated sample to the output stage of docs/42 |
Before the first complete upload (point 1023 written) the output stage plays the mid code 0x2000. The generator plays
the uploaded table only: the MCU uploads every waveform shape (sine, square, ramp, arbitrary) as points.

## 2. New inside

1. **One phase accumulator** (40 bit, carry chain): index = top 13 bits = point address (10 bit) + interpolation step
   (3 bit, 8 steps per segment).
2. **Table = points + clean-jump info:** 1024 points x 14 bit + 4 bit jump info = 18-bit words in two BRAM9K; even /
   odd banks give both neighbours per clock; linear interpolation between neighbouring points, a clean jump stays a
   sharp edge at its step position; the last segment interpolates to point 0 (the periodic signal). The jump rule that
   decides where a clean jump is (`JUMP_BIG` / `JUMP_QUIET`) runs in the MCU (`mcu/fpgamap/src/gen.rs`).
3. **One interpolation multiplier** (MULT18); the gain stage of docs/42 has its own.
4. **Burst gate on the accumulator** (S4-5, §3): no new multiplier, no new BRAM.

Not kept: stock latencies (index -> RAM 3 / 2 clocks, player 6 / 7 clocks), the stock 8192-sample upload stream of
which the earlier design kept every 8th sample, the stock wave types (square / pulse edge segments, DC, dwell holds)
and the power-up test sawtooth.

## 3. Burst gate and atomic phase step (S4-5)

### 3.1 Burst gate in `gen_core.py` `Timebase`
The gate acts on the phase accumulator only; the table, interpolation, gain and offset stay in the normal path.
- **Idle holds the phase at 0**, so the output plays table point 0 through the normal pipeline (no output mux, no pipeline
  alignment).
- **`phase_zero` register (`zero`)**: 1 = this clock plays index 0 (13-bit mux with a registered select into Source's
  address register) and the phase loads 0 at the edge. `zero` is set by `clear`, by idle (burst on, not starting and not
  running), by `stop`, and by the final carry.
- **Carry-out -> zero D / remaining CE**: the carry-out of the 40-bit add (`cycle_end`, the chain end = one full table cycle
  from phase 0) feeds one LUT into `zero`'s D input and the clock enable of the `remaining` / `last` registers, nothing
  else. There is no reset mux behind the adder in the carry-out clock. In the clock after the final carry `zero` is 1: the
  index is 0 and the phase (which holds the residue for that one clock, unseen) loads 0. So the burst ends on point 0
  exactly, and a new burst starts from phase 0 with no accumulated residue.
- **Cycle counter:** `remaining` (16 bit) loads `count` at the start and decrements per carry-out; `last`
  (= remaining == 1) is registered together with it (loaded from `count == 1` at the start), so the final carry only
  ANDs with a register. `count_nz` / `count_one` are registered from the setting (a changed count is a stop, so they are
  stable for >= 1 clock before any start). Count 0 never starts.
- **Period down-counter** (32 bit): free-running, reloads `period - 1` (from a registered `burst_reload`) on its borrow;
  the borrow is the automatic start (`manual` 0). A changed setting (`stop`, one clock late so the reload register holds
  the new period) reloads it, so the first burst follows one period after the change. In manual mode the start is the
  `trigger` pulse instead.
- **Start while running is ignored** (`start` requires `~running`); `stop` or `burst` = 0 clears `running` and idles.
- Cost expectation (estimate, not a build result): about +250 FF / +200 LUT, 0 new MULT18, 0 new BRAM; the chip run
  numbers are in the PLAN S4 (5) state line. The new critical path is the 40-bit carry-out to `zero` (the dac clock
  already needed seed search, see the notes in `gen_core.py`); fallback if it misses: clear one clock late (one extra sample
  at the burst end).

### 3.2 Atomic 40-bit phase step in `gen.py`
The core -> dac hand-over is word-serial (8 x 16 bit, one refresh about 70 dac clocks, docs/42 §2). The step is 40 bit,
so three words carry it; a plain word-serial copy would play a mixed step (old hi + new mid) for up to one refresh,
visible when the MCU retunes a sweep without a phase clear.
- **`phase_snap` (core, 24 bit):** loaded with `gen_phase[39:16]` in the clock the sender loads word 0 (`taps["first"]`);
  word 0 carries the live `gen_phase[15:0]` of that same clock. Words 1 and 2 send the snapshot, so the three words are
  parts of one value (the COMMIT group makes the live value change in one core clock).
- **`phase_live` (dac, 40 bit):** loaded only the clock after word 2's copy write, from words 0, 1 and 2[7:0]; the
  accumulator's `phase_inc` is `phase_live`. A changed word 0 / 1 sets `phase_dirty`; the settings change counts at the
  load, never at a half-arrived step.
- **Trigger toggle:** gen_mode [3] is masked from the changed-word detect (`change_mask`) and edge-detected on the dac
  side (`toggle_ev`) as a trigger event.
