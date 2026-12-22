# 42 - Generator outer contract

Specifies the generator block around the core of docs/29-generator-design: settings and their apply command,
table upload events, phase restart, the burst gate, output stage (gain, offset, on /
mid code), band PWMs and the output relay pin. Sweep, AM and FM are MCU work on top of it (§5).

- **Code:** `fpga/hds307s/gen.py` (block) + `fpga/hds307s/gen_core.py` (core).
- **Verification:** `fpga/verify/gen/verify.sh`.
- **Stock behaviour it is modelled on:** the stock generator register meanings; RTL-IF only for
  pin-visible values: docs/09 out28/29/30 (recovered RTL of the PWM block).
- MCU registers: docs/46 §4 window 0x80-0x8F, commands 0xA8 and 0xA9. Register numbers in the table are stock word addresses (docs/31) unless
  marked v3.
- The burst rows 0x87, 0x8A-0x8C are in every image (power-up 0 = plain playback).

## 1. Contract
| Item | Behaviour | Registers | Src |
|---|---|---|---|
| waveform | the core of docs/29-generator-design: 40-bit phase step, table of 1024 points + jump info | v3 0x84-0x86, 0x89, 0x8D, 0x8E | OWN |
| upload | v3 gen_ptr sets the point address; each gen_data write stores the point (14 bit) with the pending gen_jump info at that address, then the address + 1; gen_jump applies to the next gen_data write only | v3 0x89, 0x8D, 0x8E | OWN; events by `cdc.pulse_to` to dac (§2) |
| output stage | code = clamp(((wave - 8192) x gain) >> 16 + 8192 + offset, 0..16383): gain 65536 = 1.0, offset in signed DAC codes, saturating (stock: wave x gain >> 16 + (~gain >> 3) with 14-bit wrap); gen_on 0 -> mid code 0x2000; mid code until the first complete upload (point 1023 written since power-up, sticky, internal: no status bit since map_rev 7, no MCU reader) | v3 0x80, 0x88, 0x8F | OWN |
| apply | `cmd_gen_apply` (0xA8): every generator row of the dac domain (gen_on, phase step, mode, gain, offset, burst count and period) takes effect in one DAC clock; without the command a written row has no effect, §2 | v3 0xA8 | OWN |
| phase restart | an apply with bit 0 of the command word = 1 restarts the phase, whether a value changed or not, §2 | v3 0xA8 [0] | stock: any generator access restarts it |
| phase runs on | an apply with bit 0 of the command word = 0 does not restart the phase (the frequency / gain can move under a running wave), §2 | v3 0xA8 [0] | OWN |
| burst gate | gen_mode [0] = 1: exactly gen_burst_count table cycles from phase 0, then idle (§3) | v3 0x87, 0x8A-0x8C, 0xA9 | OWN |
| band PWMs | period 12500 core clocks (10 kHz), high while counter < 0x54 / 0x56 | v3 0x82 / 0x83 | RTL-IF docs/09 out28/29 |
| output relay | pin = 1 - gen_output (v3 0x81: 1 = connected, power-up 0 = off) | v3 0x81 | RTL-IF docs/09 out30 |
| DAC | code in pin order (`PIN_OF_BIT`), registered on the rising dac edge; the falling-edge copy (DDR pad) = top | (pads) | OWN |

## 2. Settings: rows and one apply command
- **Apply.** The MCU writes the rows, then the command 0xA8. The command crosses as one pulse (`cdc.pulse_to`: toggle, two
  flip-flops, edge); in `dac` the registered pulse `load` takes all rows into the `live_*` registers in one clock. The
  rows themselves cross without a synchronizer: they stand still while the pulse crosses. So the generator never works
  with a mix of old and new words, also when a sweep moves the 40-bit phase step across a 16-bit word boundary.
- **Apply rule: no write of a generator row from the apply command until the load is done.** By design the load is done at
  most 6 core clocks after the command (`PULSE_LOGIC_CLOCKS` + 1) at every phase between the two clocks. On the routed
  design it is at most 8 (`PULSE_CLOCKS` + 1), because a crossing path may use 2 `dac` periods. Two bus writes are at least 10 core clocks apart
  (`WRITE_GAP_MIN`), so the MCU keeps the rule without a wait; a row written right after the command
  belongs to the next apply. `gen.py` asserts the two numbers, a bench row tests the shortest distance, and
  `fpga/verify/chip/cross_bound.py` bounds the paths on the routed design.
- **Phase.** An apply restarts the phase if bit 0 of the command word is 1. The hardware does not compare old and new
  values. The facade holds the command word until the next bus write, so the bit crosses like the rows.
- **An apply returns the burst gate to idle** (`stop`, §3), with and without a restart.
- **Without the command:** gen_output and the two band PWM rows act at once (they stay in the core clock).
- **What the MCU does** (`mcu/fpgamap/src/gen.rs`, `Applied`): it remembers the applied gain, phase step, mode and burst
  rows and sends no apply when a setting changes none of them. So a new output offset (it moves the band reference PWM
  only) disturbs neither the waveform nor a running burst. A new amplitude, frequency or waveform restarts the phase. A new
  noise level in plain playback is one write of gen_mode and one apply without a restart. While sweep, AM or FM runs, no
  apply restarts the phase.
- **Burst command** 0xA9 crosses by the same kind of pulse (§3).
- Upload events: gen_ptr and gen_data cross by the same kind of pulse; the data word is latched in core and stable until
  the next write.
- Interfaces: `GenPins` (iface.py: band_pwm 2, gen_off), top port `gen_pins`.

## 3. Burst gate (gen_mode)
| Bit of 0x87 | Meaning |
|---|---|
| [0] burst | 1 = burst gate on; 0 = plain playback (power-up) |
| [1] manual | 0 = a burst starts every gen_burst_period; 1 = each burst command 0xA9 starts one burst |
| [2] reserved | no function, write 0 |
| [5:3] noise level | 0 = off; the noise is added in the output stage (docs/46 row 0x87) |

- `gen_burst_count` 1..65535 cycles (0 = the gate never starts). `gen_burst_period` (0x8B lo, 0x8C hi, plain rows, no
  COMMIT group) = 32-bit repeat time in DAC clocks (8 ns .. 34 s). The MCU writes count, period and gen_mode, then
  the apply command.
- **Idle = table point 0**: the gate holds the phase accumulator at 0, so idle plays point 0 through the normal pipeline
  (interpolation, gain, offset). No output mux, no pipeline alignment; the idle level is the table's point-0 level.
- **A burst** = exactly `count` carry-outs of the 40-bit phase add (= full table cycles from phase 0), then the phase is 0
  again and the gate idle. The phase residue after the last carry is dropped, so each burst starts at phase 0 exactly.
  Start and end fall within one DAC clock of the true cycle boundary.
- **A trigger during a running burst is ignored**, a burst command as well as the automatic start; it is not kept for later.
  Two commands with an idle gate between them give two bursts. A command outside [1:0] = 3 has no effect.
- The period counter is a free-running down-counter that
  reloads on its borrow; an apply restarts it, so the first automatic burst follows about one period after the
  apply. The MCU clamps period >= N cycles + 1 clock (`fpgamap::gen::burst_min_clocks`), so a start is never
  lost to a still-running burst.
- **An apply returns the gate to idle** (stop): a new frequency or amplitude in Burst mode interrupts a running burst and
  the period counter restarts; a new offset does not (no apply, §2).
- No external trigger (no pin), no gated mode.
- Timing (docs/29 §3): the carry-out feeds one LUT level into the `zero` register and the burst counter's clock enable;
  there is no reset mux behind the adder.

## 4. Verification: `fpga/verify/gen/verify.sh`
Block testbench on the emitted `gen` (settings as the native record): power-up mid code, table upload through the
write stream (constant table -> constant code), the 1024-point upload with gen_jump, gain / gen_on through the apply
command, band PWM duty, output relay pin, the output gate (mid code until point 1023 is written, still open after a
gen_ptr restart), a row without the command, a row written the shortest write distance after it; burst rows on a ramp table (N = 1, 3, 65535 cycles exact at 4 and >= 1000 samples per cycle,
idle code = point 0, period exact to the clock, burst command = one burst, two commands = two bursts, a command
during a running burst ignored, an apply stops a burst), an apply with and without the restart bit (a frequency change mid-cycle
and across a hi-word boundary shows no phase jump and no intermediate step). `damages.tsv` lists the
damages; each must FAIL. The DAC clock phase is swept over the core period.

## 5. MCU modulation on top (sweep, slow AM, FM)
Not FPGA logic. The MCU rewrites the phase step and / or the gain from its own clock while the generator runs;
its applies do not restart the phase; pure integer maths in `mcu/scope-core/src/gen.rs` (`mod_step`, `mod_pos`, `burst_regs`; re-exported as
`fpgamap::gen::*`, the bus writes `modulate` / `mod_hw` / `mod_trigger` stay in `mcu/fpgamap/src/gen.rs`), limits in
`mcu/scope-core/src/gen_settings.rs` (`GenMod`, 16 B, volatile like all generator settings, not part of the saved record).
- **Time based.** There is no 1 kHz tick: time is the DWT counter polled once per pass. The step is a pure function of the
  position `(now_ms - t0_ms) mod T` (wrap-safe on u32 ms), never of a step count. One update per pass at the most.
- **Sweep:** Lin or Log between the carrier frequency (start) and the stop frequency (1 Hz..30 MHz, clamped to the
  shape's range); sweep time >= 100 ms (up to 100 s). Log uses a 16-entry 2^x table with linear interpolation (error
  < 0.1 %). The gain follows the flatness line at the instantaneous frequency. The sweep restarts at t0 and repeats.
- **AM (slow):** gain = carrier gain x (1 + d x s) / (1 + d), s = sine of the modulating wave, d = depth 0..100 % (0.1 %
  steps). Peak-preserving: the maximum is the set amplitude, so the output band (relay) never changes. Modulating
  rate 0.1..10.0 Hz.
- **FM:** phase step = carrier + deviation x s, deviation limited so fc +- dev stays inside the shape's range
  (`GenMod::dev_limit_hz`); gain follows the flatness line. Modulating rate 0.1..10.0 Hz.
- **Burst:** `burst_regs` computes count, period (us -> DAC clocks) and the gen_mode word: Burst = [0] (+ [1] manual),
  a manual trigger = the burst command 0xA9; every other mode = 0 plus the noise level. A burst starts at phase 0; Sweep /
  AM / FM apply without a restart.
- Limits are the pass rate: modulating frequency <= 10 Hz, sweep time >= 100 ms; the UI / SCPI clamp and say so. The
  firmware runner is `ModRun` in `acquire::Fw` (`gen::modulate`: GEN_GAIN and / or the phase commit, then the apply command;
  `gen_live` untouched; skipped when Off / output off / arb load running);
  the ui / SCPI / console (docs in the UX design "GEN Mod") set `GenMod`.

## 6. Known risks
- The MCU sends no apply for an unchanged setting (§2): writing the same frequency again does not restart the phase.
- **Raw console writes:** the firmware (`Applied`) does not see a generator row written over the raw console. The row takes
  effect with the next 0xA8, and the firmware sends none for a setting that it believes unchanged.
- **Passes stall:** save, MSC and arb-load passes are exempt from the pass-time targets. A running sweep / AM / FM stalls
  in them and resyncs afterwards, because the position is computed from elapsed time (a stall skips part of the sweep,
  it does not shift it). Update rate in between is the pass rate (about 0.3-1 kHz typical, 100 Hz at p99).
- **AM gain resolution:** the gain word is 16 bit; at small amplitudes (low band, small gain) the modulated gain has few
  steps and the envelope looks stepped. Near gain 0xFFFF the result clips at 0xFFFF (peak = set amplitude is the upper
  limit); the output stage saturates at 0 / 16383.
- **Burst edges:** the output filter rings at the edges of a square or pulse burst. Physical, not a defect; the edge
  itself is expected to be at most one carrier sample step (not yet measured).
- **Sweep measurement smear:** a measured frequency (`:MEASurement`, record of many periods) during a sweep is smeared
  over the record; the generator frequency is only as exact as the position at the last write.
- **Timing:** the dac-domain 40-bit add with the carry-out into `zero` is the critical path on this clock (docs/29 §3);
  the seed / slack result is main's chip run, not recorded here. If it ever misses, the fallback is clearing one clock
  late (one extra sample at the burst end), documented then.
