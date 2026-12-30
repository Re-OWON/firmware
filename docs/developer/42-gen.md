# 42 - Generator outer contract

Specifies the generator block around the core of docs/developer/29-generator-design: settings and their apply command,
table upload events, phase restart, the burst gate, output stage (gain, offset, on /
mid code), band PWMs and the output relay pin. Sweep, AM and FM are a slope table that the MCU
writes and the generator plays (Ramp, §5).

- **Code:** `fpga/scope/gen.py` (block) + `fpga/scope/gen_core.py` (core).
- **Verification:** `fpga/scope/verify/gen/verify.sh`.
- **Behaviour it is modelled on:** the original generator's register meanings; pin-visible values (band PWM, output relay)
  from the pin table of docs/09 (out28 / out29 / out30).
- **Rows** (docs/46 §4 names, addresses there): `gen_on`, `gen_output`, `gen_band_word`, `gen_band_ref`, `gen_phase_lo` /
  `gen_phase_mid` / `gen_phase_hi`, `gen_mode`, `gen_gain`, `gen_jump`, `gen_burst_count`, `gen_burst_period_lo` /
  `gen_burst_period_hi`, `cmd_gen_restart`, `gen_data`, `gen_offset`, the ramp's `gen_slope`,
  `gen_ramp_clocks`, `gen_ramp_ticks`, `gen_ramp_last`, and the commands `cmd_gen_apply`, `cmd_gen_burst`.
  The settings of the block are the struct `GenSettings`.
- Clock domain: `core` for the whole block and the core of docs/29 (no separate DAC domain); the pad layer forwards the clock
  to the DAC.
- The burst rows are in every image (power-up 0 = plain playback).

## 1. Contract
| Item | Behaviour | Rows |
|---|---|---|
| waveform | the core of docs/developer/29-generator-design: 40-bit phase step, table of 1024 points + jump info | `gen_phase_*`, `gen_data`, `gen_jump` |
| upload | `cmd_gen_restart` sets the point address to 0; each `gen_data` write stores the point (14 bit) with the pending `gen_jump` info at that address, then the address + 1; `gen_jump` applies to the next `gen_data` write only | `cmd_gen_restart`, `gen_data`, `gen_jump` |
| output stage | code = clamp(((wave - 8192) x gain) >> 16 + 8192 + offset + noise, 0..16383): gain 16 bit unsigned, 65536 = 1.0 (largest row value 65535 = 0.99998), offset in signed DAC codes, saturating; `gen_on` 0 -> mid code 0x2000; mid code until the first complete upload (point 1023 written since power-up, sticky, internal: no status bit, no MCU reader) | `gen_on`, `gen_gain`, `gen_offset` |
| apply | `cmd_gen_apply`: every row of the waveform (`gen_on`, phase step, `gen_mode`, `gen_gain`, `gen_offset`, burst count and period) is loaded in one clock; without the command a written row has no effect, §2. Gain and offset (with the noise) reach the code in the same clock, 3 register stages after the loaded registers (no code with the one new and the other old). The wave reaches the DAC register `GEN_ON_DELAY` = 12 clocks after the load (1 clock to the first table address, 8 through the table pipeline, 3 for the gain multiplier and its result register). `gen_on` 0 gives the mid code at once; `gen_on` 1 gives the mid code until `GEN_ON_DELAY` clocks after the load, so the first code of the wave already has every setting of the same apply | `cmd_gen_apply` |
| phase restart | an apply with bit 0 of the command word = 1 restarts the phase, whether a value changed or not, §2 | `cmd_gen_apply` [0] |
| phase runs on | an apply with bit 0 of the command word = 0 does not restart the phase (the frequency / gain can move under a running wave), §2 | `cmd_gen_apply` [0] |
| burst gate | `gen_mode` [0] = 1: exactly `gen_burst_count` table cycles from phase 0, then idle (§3) | `gen_mode`, `gen_burst_count`, `gen_burst_period_*`, `cmd_gen_burst` |
| band PWMs | period 12500 core clocks (10 kHz), high while the counter < `gen_band_word` / `gen_band_ref`; act at once, without an apply | `gen_band_word`, `gen_band_ref` |
| output relay | pin = 1 - `gen_output` (1 = connected, power-up 0 = off); acts at once | `gen_output` |
| DAC | code in pin order (`PIN_OF_BIT`), registered in `core`; the pad clock rises in the middle of a code (`pads.py`). `dac_clk_on` switches the pad clock: on with the applied `gen_on`, off after the DAC has taken the mid code 6 times (`DAC_CLK_HOLD` = 7), so the DAC holds no old code while the generator is off, also not during an upload. After power-up it takes the mid code in the same way as soon as the core is released (both PLLs locked). Exception: `sleep_dac` (field of the `sleep` row, docs/46) stops the pad clock at once, so the DAC keeps the code it took last | (pads) |

## 2. Settings: rows and one apply command
- **Apply.** The MCU writes the rows, then `cmd_gen_apply`. One clock after the command the register `load` takes all
  rows into the `live_*` registers in one clock. So the generator never works with a mix of old and new words, also when
  a sweep moves the 40-bit phase step across a 16-bit word boundary. A row written after the command belongs to the next
  apply.
- **Phase.** An apply restarts the phase if bit 0 of the command word is 1. The hardware does not compare old and new
  values. The facade holds the command word until the next bus write, and the register `load` takes the bit from it together with the rows.
- **An apply returns the burst gate to idle** (`stop`, §3), with and without a restart.
- **Without the command:** `gen_output` and the two band PWM rows act at once. The live settings registers have no reset except `gen_on`; they load only under the apply, so they hold their old value until the first apply.
- **What the MCU does** (`mcu/fpgamap/src/gen.rs`, `Applied`): it remembers the applied gain, phase step, mode and burst
  rows and sends no apply when a setting changes none of them. So a new output offset (it moves the band reference PWM
  only) disturbs neither the waveform nor a running burst. A new amplitude, frequency or waveform restarts the phase. A new
  noise level in plain playback is one write of gen_mode and one apply without a restart. While sweep, AM or FM runs, no
  apply restarts the phase; every edit then ends the ramp and starts it over.
- **Burst command** `cmd_gen_burst` is a pulse of one core clock, like the apply (§3).
- Upload events: cmd_gen_restart, gen_data and gen_jump are pulses of one core clock; the data word stands until the next
  write. All of this block runs on one clock, `core`.
- Interfaces: `GenPins` (iface.py: band_pwm 2, gen_off), top port `gen_pins`.

## 3. Burst gate (gen_mode)
| Bit of `gen_mode` | Meaning |
|---|---|
| [0] burst | 1 = burst gate on; 0 = plain playback (power-up) |
| [1] manual | 0 = a burst starts every gen_burst_period; 1 = each burst command `cmd_gen_burst` starts one burst |
| [4:2] noise level | 0 = off; the noise is added in the output stage (docs/46 row `gen_mode`) |

- `gen_burst_count` 1..65535 cycles (0 = the gate never starts). `gen_burst_period` (`gen_burst_period_lo` / `gen_burst_period_hi`) = 32-bit reload value = repeat time in DAC clocks - 1 (a burst starts every value + 1 clocks, 8 ns .. 34 s; 0 = every clock). The MCU writes count, period and gen_mode, then
  the apply command.
- **Idle = table point 0**: the gate holds the phase accumulator at 0, so idle plays point 0 through the normal pipeline
  (interpolation, gain, offset). No output mux, no pipeline alignment; the idle level is the table's point-0 level.
- **A burst** = exactly `count` carry-outs of the 40-bit phase add (= full table cycles from phase 0), then the phase is 0
  again and the gate idle. The phase residue after the last carry is dropped, so each burst starts at phase 0 exactly.
  Start and end fall within one DAC clock of the true cycle boundary.
- **A trigger during a running burst is ignored**, a burst command as well as the automatic start; it is not kept for later.
  Two commands with an idle gate between them give two bursts. A burst command has no effect unless `gen_mode` [1:0] = 3.
- The period counter is a free-running down-counter that
  reloads on its borrow; an apply restarts it, so the first automatic burst follows about one period after the
  apply. The MCU clamps period >= N cycles + 1 clock (`fpgamap::gen::burst_min_clocks`), so a start is never
  lost to a still-running burst.
- **An apply returns the gate to idle** (stop): a new frequency or amplitude in Burst mode interrupts a running burst and
  the period counter restarts; a new offset does not (no apply, §2).
- No external trigger (no pin), no gated mode.
- Timing (docs/developer/29-generator-design.md, section Burst gate and phase step): the carry-out feeds one LUT level into the `zero` register and the burst counter's clock enable;
  there is no reset mux behind the adder.

## Ramp (gen_mode bit 5)

`Ramp` in `fpga/scope/gen_core.py` moves the phase step and the gain by a slope table, without the MCU. Rows: `docs/developer/46-register-map.md`,
0x87 bit 5, 0xAA to 0xAC, 0xAE.

- Table: up to 128 segments of 4 words (`gen_slope`), address 0 after `cmd_gen_restart`. The words are step slope [15:0], [31:16],
  {gain slope [7:0], step slope [39:32]}, gain slope [23:8]. Both slopes are signed and per tick: 1/256 of a `gen_phase` unit, 1/4096 of a
  gain unit. The table is written with the applied ramp bit 0.
- Time: one tick = `gen_ramp_clocks` + 1 DAC clocks (at least 8), one segment = `gen_ramp_ticks` + 1 ticks, `gen_ramp_last` = number of the
  last segment. All three load with the apply command.
- At a tick the step and the gain change in the same clock. The tick that ends the last segment gives `gen_phase` and `gen_gain` again, so
  no rounding error stays; the phase runs on.
- An apply starts the table over with the new values, or with the ramp bit 0 holds them. The sums do not saturate: the
  table keeps the step and the gain in range.

Rows of `tb_gen.v`: "ramp off", "ramp", "ramp wrap", "ramp + burst" (gen_mode 0x21: the ramp runs through bursts and idle time), "ramp table" (tables of `mod_step`, `mcu/testdata/gen_ramp.txt`), every DAC code against
a model of the ramp.

## 4. Verification: `fpga/scope/verify/gen/verify.sh`
Block testbench `fpga/scope/verify/gen/tb_gen.v` on the emitted `gen` (settings as the native record): power-up mid code, table
upload through the write stream (constant table -> constant code), the 1024-point upload with gen_jump, gain / gen_on
through the apply command, band PWM duty, output relay pin, the output gate (mid code until point 1023 is written, still
open after a cmd_gen_restart), the first code after the mid code made with every setting of the same apply, the DAC clock
switch (a few mid codes after power-up, off until the first gen_on, on after a switch-off until the DAC has taken the
mid code), interpolation (random points with a random jump word each; every one of the 8192 table addresses against the
exact rule), noise (every code against a model of the bit sequence from `Noise.SEED`), a row without the command, a row
written the shortest write distance after it. Burst rows on a ramp table: N = 1 and 3 at 4 and 1024 samples per cycle
(automatic, period exact to the DAC clock over 3 bursts), N = 65535 at 4 samples per cycle (manual), idle code = point 0,
each burst command = one burst, a command during a running burst ignored, count 0 = no burst, a burst command starts
nothing in an automatic burst mode or in plain playback, an apply stops a burst, an apply in the clock in which the period
count runs out leaves no burst of the old period. An apply with and without the restart bit: a frequency change mid-cycle
and across a phase hi-word boundary plays every clock with the old or the new step only. `fpga/scope/verify/gen/damages.tsv`
lists the damages; each must FAIL. `fpga/scope/verify/gen/arith_check.py` proves the interpolation arithmetic, the period of the
noise sequence and the rms per noise level.

## 5. Modulation: what the MCU computes (sweep, AM, FM, burst)
The generator plays sweep, AM and FM by itself (Ramp); the MCU writes the slope table once per edit. Pure integer maths in
`mcu/scope-core/src/gen_mod.rs` (`mod_step`, `burst_regs`, `burst_min_clocks`, `GenMod` with `dev_limit_hz`) and
`mcu/scope-core/src/gen_mod/ramp.rs` (`RampTable`, `RampTiming`), re-exported as `fpgamap::gen::*`; the bus writes (`ModRun`, `mod_hw`,
`mod_trigger`) are in `mcu/fpgamap/src/gen.rs`. `GenMod` is a field of `GenSettings` in `mcu/scope-core/src/gen_settings.rs` (volatile
like all generator settings, not part of the saved record).
- **Slope table.** One modulation period is cut into 64 to 128 segments; `mod_step` gives phase step and gain at each segment
  end, as a pure function of the position in the period. The rounding error of a segment goes into the next slope, so each
  end is within 0.1 % of the span; between two ends the piece is a straight line, so a sine (AM, FM) meets its chord within 0.13 % at 64 segments
  (`ramp.rs` `SEGMENTS`). `RampTiming` picks segments, ticks and clocks for the period closest to the setting (a tick is at least 8 clocks, a period at least 500 ticks).
- **Unit check:** sweep 1 ms Lin and Log, AM and FM at 1 kHz played to CH1; the held record is read and
  its frequency (crossings) and envelope (extremes) per 1/8 period are compared with `mod_step`.
- **Upload** (`ModRun`, one part per pass): the rows of the mode with the ramp bit 0; the start values, the time rows and
  `cmd_gen_restart`; 4 segments (16 words) per pass; the ramp bit with an apply. That is at most 35 passes, in which the output plays
  the start values. A running ramp needs no bus access.
- **One write address reset.** `cmd_gen_restart` clears the write address of the waveform table and of the slope table. The slope
  table therefore waits while a waveform table is written (`TableFeed`) and then starts over.
- **Edits.** A retune and the end of a waveform upload write the carrier gain. The slopes belong to the start gain of their
  table (AM starts below the carrier), so both clear the ramp bit with the same apply.
- **Sweep:** Lin or Log between the carrier frequency (start) and the stop frequency (1 Hz..30 MHz, clamped to the
  shape's range); sweep time 1 ms to 100 s. Log uses a 2^x table of 16 segments (17 points, `POW2_Q16`) with linear interpolation (error
  < 0.1 %). The gain follows the flatness line at the instantaneous frequency. The sweep repeats.
- **AM:** gain = carrier gain x (1 + d x s) / (1 + d), s = sine of the modulating wave, d = depth 0..100 % (0.1 %
  steps). Peak-preserving: the maximum is the set amplitude, so the output band (relay) never changes. Modulating
  rate 0.1 Hz..20 kHz.
- **FM:** phase step = carrier + deviation x s, deviation limited so fc +- dev stays inside the shape's range
  (`GenMod::dev_limit_hz`); gain follows the flatness line. Modulating rate 0.1 Hz..20 kHz.
- **Burst:** `burst_regs` computes count, period (us -> DAC clocks) and the gen_mode word: Burst = [0] (+ [1] manual),
  a manual trigger = `cmd_gen_burst`; every other mode = 0 plus the noise level. A burst starts at phase 0; Sweep /
  AM / FM apply without a restart.
- `ModRun` is a field of `Generator` in `mcu/fw/src/acquire/generator.rs`. The ui, SCPI and the console set `GenMod`.

## 6. Known risks
- The MCU sends no apply for an unchanged setting (§2): writing the same frequency again does not restart the phase.
- **Raw console writes:** the firmware (`Applied`) does not see a generator row written over the raw console. The row takes
  effect with the next `cmd_gen_apply`, and the firmware sends none for a setting that it believes unchanged.
- **Passes stall** (save, MSC, file load): a running ramp goes on; only the upload of a new slope table waits.
- **AM gain resolution:** the gain word is 16 bit; at small amplitudes (low band, small gain) the modulated gain has few
  steps and the envelope looks stepped. Near gain 0xFFFF the result clips at 0xFFFF (peak = set amplitude is the upper
  limit); the output stage saturates at 0 / 16383.
- **Burst edges:** the output filter rings at the edges of a square or pulse burst. Physical, not a defect; the edge
  itself is expected to be at most one carrier sample step (not yet measured).
- **Sweep measurement smear:** a measured frequency (`:MEASurement`, record of many periods) during a sweep is smeared
  over the record.
- **Timing:** the 40-bit phase add with the carry-out into `zero` is the critical path on this clock (docs/developer/29-generator-design.md, section Burst gate and phase step);
  the seed / slack result is main's chip run, not recorded here. If it ever misses, the fallback is clearing one clock
  late (one extra sample at the burst end), documented then.
