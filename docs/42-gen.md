# 42 - Generator outer contract

Specifies the generator block around the core of docs/29-generator-design: settings hand-over into the DAC domain,
table upload events, phase clear / keep phase, the atomic phase step, the burst gate, output stage (gain, offset, on /
mid code), band PWMs and the output relay pin. Sweep, AM and FM are MCU work on top of it (§5).

- **Code:** `fpga/hds307s/gen.py` (block) + `fpga/hds307s/gen_core.py` (core).
- **Verification:** `fpga/verify/gen/verify.sh`.
- **Stock behaviour it is modelled on:** the stock generator register meanings (../docs/10); RTL-IF only for
  pin-visible values: docs/09 out28/29/30 (`../fpga/rtl/human/cap_rest_pwm_h.v`).
- MCU registers: docs/46 §4 window 0x80-0x8F. Register numbers in the table are stock word addresses (docs/31) unless
  marked v3.
- The burst / keep-phase rows 0x87, 0x8A-0x8C exist only with caps bit 6 `gen_mod` (S4-5; product caps 0x0070, test
  image 0x9C70). Without the bit they read 0 and ignore writes, and the logic behaves as before (power-up 0 = plain
  playback).

## 1. Contract
| Item | Behaviour | Registers | Src |
|---|---|---|---|
| waveform | the core of docs/29-generator-design: 40-bit phase step, table of 1024 points + jump info | v3 0x84-0x86, 0x89, 0x8D, 0x8E | OWN |
| upload | v3 gen_ptr sets the point address; each gen_data write stores the point (14 bit) with the pending gen_jump info at that address, then the address + 1; gen_jump applies to the next gen_data write only | v3 0x89, 0x8D, 0x8E | OWN; events by toggle to dac (docs/31 §6) |
| output stage | code = clamp(((wave - 8192) x gain) >> 16 + 8192 + offset, 0..16383): gain 65536 = 1.0, offset in signed DAC codes, saturating (stock: wave x gain >> 16 + (~gain >> 3) with 14-bit wrap); gen_on 0 -> mid code 0x2000; mid code until the first complete upload (point 1023 written since power-up, sticky, internal: no status bit since map_rev 7, no MCU reader) | v3 0x80, 0x88, 0x8F | OWN |
| phase clear | phase to 0 when a changed setting arrives in dac (gen_mode [2] = 0), §2 | settings above | stock: any generator access -> OWN: rewriting an equal value does not clear (HYPOTHESIS) |
| keep phase | gen_mode [2] = 1: a changed setting does not restart the phase (the frequency / gain can move under a running wave), §2 | v3 0x87 [2] | OWN (S4-5) |
| burst gate | gen_mode [0] = 1: exactly gen_burst_count table cycles from phase 0, then idle (§3) | v3 0x87, 0x8A-0x8C | OWN (S4-5) |
| band PWMs | period 12500 core clocks (10 kHz), high while counter < 0x54 / 0x56 | v3 0x82 / 0x83 | RTL-IF docs/09 out28/29 |
| output relay | pin = 1 - gen_output (v3 0x81: 1 = connected, power-up 0 = off) | v3 0x81 | RTL-IF docs/09 out30 |
| DAC | code in pin order (`PIN_OF_BIT`), registered on the rising dac edge; the falling-edge copy (DDR pad) = top | (pads) | OWN |

## 2. Settings hand-over, phase clear, atomic phase step
- core -> dac: the settings go word-serial through one toggle hand-over (`handover_words`), 8 words of 16 bit: 0-2 phase
  step (word 2 = phase [39:32] + gen_mode [3:0] + gen_on), 3 gain, 4 offset, 5 burst count, 6 / 7 burst period lo / hi.
  One refresh = 8 round trips, about 70 dac clocks.
- **Atomic 40-bit phase step.** The phase registers 0x84-0x86 are one COMMIT group, so core never holds a half-written
  step, but the word-serial transfer used to expose a mixed step (old hi + new mid) for up to one refresh. Now core
  takes a snapshot of phase [39:16] in the clock the sender loads word 0 (live phase [15:0] in that same clock); words 1
  and 2 send the snapshot; the dac side loads its live step (`phase_live`) only after word 2 arrived. The step the
  accumulator uses is therefore always one complete core value, also while the MCU sweeps across a hi-word boundary
  (every 488 kHz).
- **Phase clear.** A changed word (gain, offset, count, period, or gen_on / gen_mode / phase hi in word 2) or a changed
  phase step (counted at its load) is a settings change. Phase clear = settings change and gen_mode [2] = 0, registered
  one clock; so with keep phase 0 every changed setting restarts the phase (as before S4-5), with keep phase 1 none does.
  gen_mode [3] (trigger toggle) is masked out of the change detect: its change is a trigger event, not a changed word.
  A toggle with [1] = 0 (no manual) counts as a settings change.
- The same settings change returns the burst gate to idle (`stop`, §3).
- Upload events: core event -> toggle -> 2 FF -> edge pulse in dac; the data word is latched in core and stable until
  the next write (>= 16 core clocks).
- Interfaces: `GenPins` (iface.py: band_pwm 2, gen_off), top port `gen_pins`.

## 3. Burst gate (gen_mode, caps gen_mod)
| Bit of 0x87 | Meaning |
|---|---|
| [0] burst | 1 = burst gate on; 0 = plain playback (power-up) |
| [1] manual | 0 = a burst starts every gen_burst_period; 1 = a burst starts on a change of bit [3] |
| [2] keep phase | §2 |
| [3] trigger toggle | with [1] = 1 every change of this bit fires one burst |

- `gen_burst_count` 1..65535 cycles (0 = the gate never starts). `gen_burst_period` (0x8B lo, 0x8C hi, plain rows, no
  COMMIT group) = 32-bit repeat time in DAC clocks (8 ns .. 34 s). The MCU writes count and period first, gen_mode last.
- **Idle = table point 0**: the gate holds the phase accumulator at 0, so idle plays point 0 through the normal pipeline
  (interpolation, gain, offset). No output mux, no pipeline alignment; the idle level is the table's point-0 level.
- **A burst** = exactly `count` carry-outs of the 40-bit phase add (= full table cycles from phase 0), then the phase is 0
  again and the gate idle. The phase residue after the last carry is dropped, so each burst starts at phase 0 exactly.
  Start and end fall within one DAC clock of the true cycle boundary.
- **Start while running is ignored** (period or trigger). The period counter is a free-running down-counter that
  reloads on its borrow; a changed setting restarts it, so the first automatic burst follows about one period after a
  settings change. The MCU clamps period >= N cycles + 1 clock (`fpgamap::gen::burst_min_clocks`), so a start is never
  lost to a still-running burst.
- **Any changed setting returns the gate to idle** (stop): a retune in Burst mode interrupts a running burst and the
  period counter restarts.
- No external trigger (no pin), no gated mode.
- Timing (docs/29 §3): the carry-out feeds one LUT level into the `zero` register and the burst counter's clock enable;
  there is no reset mux behind the adder.

## 4. Verification: `fpga/verify/gen/verify.sh`
Block testbench on the emitted `gen` (settings as the native record): power-up mid code, table upload through the
write stream (constant table -> constant code), the 1024-point upload with gen_jump, gain / gen_on through the settings
hand-over, band PWM duty, output relay pin, the output gate (mid code until point 1023 is written, still open after a
gen_ptr restart); S4-5: burst rows on a ramp table (N = 1, 3, 65535 cycles exact at 4 and >= 1000 samples per cycle,
idle code = point 0, period exact to the clock, manual toggle = one burst), keep phase (a frequency change mid-cycle
and across a hi-word boundary shows no phase jump and no intermediate step). Damage: band PWM period end 12499 ->
12498; burst count off by one; keep phase ignored; phase step loaded at every word (not atomic); burst period one
clock short; a start while running restarts; the trigger toggle counted as a changed word - each must FAIL. The DAC
clock phase is swept over the core period. Status: local sim 33/0 and 6 python damages (V2684); the gf verify run and the
place-and-route numbers (dac slack, MULT18 7/32, LUT / FF / BRAM deltas) are measured by main and recorded in
the PLAN S4 (5) state line, not here.

## 5. MCU modulation on top (sweep, slow AM, FM)
Not FPGA logic. The MCU rewrites the phase step and / or the gain from its own clock while the generator runs with
keep phase set; pure integer maths in `mcu/scope-core/src/gen.rs` (`mod_step`, `mod_pos`, `burst_regs`; re-exported as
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
- **Burst:** `burst_regs` computes count, period (us -> DAC clocks) and the gen_mode word: Burst = [0] (+ [1] manual) with
  the toggle bit [3] flipped per manual trigger, keep phase 0 (a burst starts at phase 0); Sweep / AM / FM = keep phase only;
  Off = 0.
- Limits are the pass rate: modulating frequency <= 10 Hz, sweep time >= 100 ms; the UI / SCPI clamp and say so. The
  firmware runner (`gen::modulate`: GEN_GAIN and / or the phase commit only, `gen_live` untouched, skipped when
  Off / output off / arb load running / no caps bit; `ModRun` 8 B in `acquire::Fw`) landed in V2691 (S4-5 D6 / D7);
  the ui / SCPI / console (docs in the UX design "GEN Mod") set `GenMod`.

## 6. Known risks
- Phase clear only on a changed value: firmware that rewrites the same frequency to restart the phase would not
  restart it (HYPOTHESIS, see §1).
- **Passes stall:** save, MSC and arb-load passes are exempt from the pass-time targets. A running sweep / AM / FM stalls
  in them and resyncs afterwards, because the position is computed from elapsed time (a stall skips part of the sweep,
  it does not shift it). Update rate in between is the pass rate (about 0.3-1 kHz typical, 100 Hz at p99).
- **AM gain resolution:** the gain word is 16 bit; at small amplitudes (low band, small gain) the modulated gain has few
  steps and the envelope looks stepped. Near gain 0xFFFF the result clips at 0xFFFF (peak = set amplitude is the upper
  limit); the output stage saturates at 0 / 16383.
- **Burst edges:** the output filter rings at the edges of a square or pulse burst. Physical, not a defect; the edge
  itself is expected to be at most one carrier sample step (D11 observable, not yet measured).
- **Sweep measurement smear:** a measured frequency (`:MEASurement`, record of many periods) during a sweep is smeared
  over the record; the generator frequency is only as exact as the position at the last write.
- **Older images:** firmware with modulation support on an image without caps bit 6 refuses cleanly: the Mod row shows
  "Needs image", SCPI answers -241 (except `:FUNCtion:MODulation OFF`), no modulation register is written. The firmware
  accepts exactly one map_rev (7); S4-5 added the rows by caps bit only.
- **Timing:** the dac-domain 40-bit add with the carry-out into `zero` is the critical path on this clock (docs/29 §3);
  the seed / slack result is main's chip run, not recorded here. If it ever misses, the fallback is clearing one clock
  late (one extra sample at the burst end), documented then.
