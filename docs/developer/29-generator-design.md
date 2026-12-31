# 29 - Generator (AWG) core design

Specifies the generator core (125 MHz, the `core` clock): one phase accumulator, the 1024-point table with clean-jump
information, linear interpolation. The outer contract (registers, apply command, band PWMs, output stage) is docs/42.

- **Code:** `fpga/scope/gen_core.py` (`Points`, `Timebase`, `Source`), used by `fpga/scope/gen.py` (settings, output
  stage).
- **Verification:** `fpga/scope/verify/gen/verify.sh` (through the generator block); the MCU side of the table (the jump
  rule and the point computation) has host tests in `mcu/scope-core/src/gen/points.rs`.
- **Stock behaviour it is modelled on:** the stock generator's register meanings and output waveforms;
  designed from scratch, not a port: latency and edge details may differ, waveforms and interface timing are kept.

## 1. Contract (inputs of the generator core)

| Input | Meaning |
|---|---|
| `phase_inc` (40 bit) | phase step per DAC clock; the MCU writes f x 2^40 / 125 MHz (step 114 uHz); table index = top 13 bits of the phase (`PHASE_BITS`, `ADDR_BITS`) |
| points | 1024 points of 14 bit at the point address (0..1023, `cmd_gen_restart` sets it to 0), each written with its 4-bit jump info (`gen_jump`: [3] clean jump, [2:0] step position 0..7 in the segment) - docs/46 §4 rows 0x89, 0x8D, 0x8E |
| `clear` (`phase_clear`) | phase to 0 at an apply command whose word has bit 0 set (docs/42 §2) |
| `stop`, `trigger`, `burst`, `manual`, `count` (16 bit), `period` (32 bit) | the burst gate (§3, docs/42 §3): stop = an apply command (returns to idle), trigger = a burst command |
| outputs | the interpolated sample to the output stage of docs/42 |

Before the first complete upload (point 1023 written) the output stage plays the mid code 0x2000. The generator plays
the uploaded table only: the MCU uploads every waveform shape (sine, square, ramp, arbitrary) as points.

## 2. New inside

1. **One phase accumulator** (40 bit, carry chain): index = top 13 bits = point address (10 bit) + interpolation step
   (3 bit, 8 steps per segment).
2. **Table = points + clean-jump info:** 1024 points x 14 bit + 4 bit jump info = 18-bit words in two BRAM9K; even /
   odd banks give both neighbours per clock; linear interpolation between neighbouring points, a clean jump stays a
   sharp edge at its step position; the last segment interpolates to point 0 (the periodic signal). The jump rule that
   decides where a clean jump is (`JUMP_BIG` / `JUMP_QUIET`) runs in the MCU (`mcu/scope-core/src/gen/points.rs`).
3. **Interpolation in one MULT18:** the weight has 9 values, 0 .. 8 eighths (8 = the full step after a clean jump). The
   signed difference of the two points (15 bit) times the weight (4 bit) gives the step; out = lower point +
   ((product + 4) >> 3), so a half always rounds up, on rising and falling segments. The gain stage of docs/42 has the
   other MULT18.
4. **Burst gate on the accumulator** (§3): no new multiplier, no new BRAM.

Not kept: stock latencies (index -> RAM 3 / 2 clocks, player 6 / 7 clocks), the stock 8192-sample upload stream of
which the earlier design kept every 8th sample, the stock wave types (square / pulse edge segments, DC, dwell holds)
and the power-up test sawtooth.

## 3. Burst gate and phase step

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
  ANDs with a register. `count_nz` / `count_one` are registered from the setting (a new count comes with a stop, so they are
  stable for >= 1 clock before any start). Count 0 never starts.
- **Period down-counter** (32 bit): free-running, reloads the `reload` value (the MCU writes period - 1) on its borrow;
  the borrow is the automatic start (`manual` 0). An apply (`stop`, one clock late so the live reload value is
  the new one) reloads it, so the first burst follows one period after the apply. In manual mode the start is the
  `trigger` pulse instead.
- **Start while running is ignored** (`start` requires `~running`); `stop` or `burst` = 0 clears `running` and idles.
- Cost expectation (estimate, not a build result): about +250 FF / +200 LUT, 0 new MULT18, 0 new BRAM. The critical path is the 40-bit carry-out to `zero` (the core clock
  already needed seed search, see the notes in `gen_core.py`); fallback if it misses: clear one clock late (one extra sample
  at the burst end).

### 3.2 Phase step
All 40 bits reach `phase_inc` in one DAC clock, together with every other setting, by the apply command (docs/42 §2). So
the accumulator always adds one complete value, also while a sweep retunes a running wave.
