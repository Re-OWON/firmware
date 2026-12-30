# 43 - Chip top: pads, clocks, multiboot

Specifies the chip top: the pad layer (bus bit swap, ADC / DAC / LCD pins, board pins, pad electrical settings), the
PLLs and global clocks, the reset generator, the capture phase stepper, the image ID, the ready and lock-lost rows and the
reload trigger.

- **Code:** `fpga/scope/chip.py` (module `hds307s_fpga`, one port per chip pin; pin list `pins.py`) with its parts side
  by side: `clocks.py` (`u_clocks`: PLLs, clock buffers, phase stepper; parameters in `fpga/boards/hds307s/clock_params.py`, frequencies in `clock_table.py`),
  `pads.py` (`u_pads`; reload trigger and sleep bits in `multiboot.py`), `top.py` (`u_core`), `testbank.py`
  (`u_testbank`, test and unit images, docs/44).
- **Verification:** `fpga/scope/verify/chip/verify.sh` (`tb_chip.v` on the emitted chip + budget synthesis), place and
  route + bitstream + timing `fpga/common/flow/pnr.sh`.
- **Sources of the pin facts:** docs/09 (pinout, pin roles and orders), docs/18 (multiboot key). Pad / PLL / GCLK instance
  names follow the vendor flow's names (place and route places by name).
- MCU rows (docs/46 names, addresses there): `image_id` (image ID and reload), `fpga_ready`, `pll_lock_lost` (§1),
  `cap_phase` and `cmd_cap_phase` (§4), `sleep`.

## 1. Contract
| Item | Rule | Rows / pins |
|---|---|---|
| EXMC bus | MCU bit 13 on pad exmc_d14, bit 14 on pad exmc_d13, both directions; everything inside is MCU order | exmc_d* |
| image ID | a read of `image_id` drives `regmap_v3.IMAGE_ID_V3` (interface v3, docs/46 §1; in MCU order) | `image_id` (R) |
| multiboot | two flip-flops clocked by the write strobe (domain `nwe`): slot (DYNAMIC address: A = offset 0, B = 0x100000) and rebootn. Keys (MCU order): `RELOAD_KEY` 0xD007 = A, `RELOAD_KEY_B` 0xD00B = B. A write of the key of the other slot, while rebootn is high, selects that slot; of the key of the selected slot takes rebootn low (reload); of the key of the other slot, while rebootn is low, takes it high and keeps the slot; of any other value takes it high. The firmware writes key, key, 0 | `image_id` (W) |
| ready, lock lost | `fpga_ready` bit 0 = 1 when the core has left its reset and both PLL locks are high; 0 at once when a lock is lost. `pll_lock_lost` bit 0 = a lock was lost since the release from reset, sticky until the next FPGA load, answered without the core clock; bits 1 to 4 = PLL3 lock, PLL0 lock, core released, reference clock has run (§2). Both are read by the pad layer, so they answer while a PLL is down; an image without `pll_lock_lost` reads 0 there (docs/46 §1) | `fpga_ready`, `pll_lock_lost` (R) |
| ADC data | pad register on the capture clock (rising edge); CH1 = adc_d8..d15 (bits 0..7), CH2 = adc_d7 d6 d5 d4 d3 d2 d0 d1 | adc_d* |
| ADC clocks | adc_clk0/1 = the 125 MHz PLL3 output C3 (`ps` domain) forwarded through ODDR (d0 0, d1 1); adc_clk0 is inverted (d0 1, d1 0) when `board.adc_clk0_inv` is 1, which `fectl` sets unless both channels are on | adc_clk0/1 |
| capture phase | `cap_phase` = absolute phase value (bit 8 = direction, bits 7:0 = steps); each `cmd_cap_phase` write (also bare, = re-apply) moves PLL0 to (bit 8 ? -1 : +1) x steps from the power-up phase: steps = target - position, one psstep pulse at a time, the next one after the PLL has answered with psdone or, without an answer, `PS_TIMEOUT` = 64 `ps` clocks (512 ns) later; no PLL0 reset. A new `cmd_cap_phase` write replaces the target also during a move. The position is not cleared by a lock loss | `cap_phase` (W), `cmd_cap_phase` (S) |
| DAC | dac_d k = generator code bit k (generator pin order), ODDR with the same word on both edges; dac_clk forwarded (d0 0, d1 on) while the generator's `dac_clk_on` = 1 (docs/42 §1), low until the core is released and while the `sleep` setting holds it (pads.py) | `gen_on` |
| LCD | RGB565 one palette bit per pin: B0..B4 = lcd_3 4 8 7 14, G0..G5 = lcd_15 17 16 0 19 2, R0..R4 = lcd_1 6 10 5 9; hsync lcd_12, vsync lcd_11, de lcd_13; lcd_pclk = PLL3 C2 | lcd_* |
| lcd_18 pin | lcd_18 = LCD on flag: low for `LCD_ON_DELAY` = 1000 pixel clocks after power-up, then high (registered 'counter at zero'); no register restarts it | lcd_18 |
| board pins | coupling out45/out31, atten out40/out32, bw out43/out33, gain bits 0..5 out42 41 44 37 36 34, aux_sw out18/19, offset PWM out46/47, backlight out20, buzzer out16, display setup bus out0 clock / out2 data / out26 select (row 0xFC `display_word`, 1 at rest, docs/40), band PWM out28/29, gen_off out30 | out* |
| generator pin | gen_off (out30) = 1 disconnects the generator output and powers up 1: the core clock, and with it the first settings, comes only after the PLL lock | out30 |
| other pins | out35 = `board.toggle_1k`, a 1 kHz square wave from the front-end control counter (docs/40, role open: HYPOTHESIS); out38/out39 = `board.adc_mux` (docs/40; follows the channel enables; 1/1 at power-up until the firmware writes them) | out35, out38, out39 |
| pad electrical | per pad IOTYPE / DRIVE / PULLMODE / SLEWRATE (+ SRMODE: ASYNC on the 33 pads with an IO register, the converter pads and the ADC data inputs; none elsewhere) = the board's values from our own pad table (`fpga/boards/hds307s/pins.py` `pad_table()`; `pins_elec.py` writes the pin-file keys + `pads.json`, the bitstream generator's `--pads`; gate `pad_table_check.py`); MODE / TSMUX / IO registers are ours; PULLMODE / SLEWRATE of driven pads stay HYPOTHESIS (no unit scenario sees them) | all pads |

**Which clean window to use.** One turn of the phase has 64 steps and two stretches where a lane of the ADC bus is sampled on its
edge, one per channel, about half a turn apart. The two clean windows between them are not equal: in the window after CH1's bad
stretch both channels of a word are from the same ADC sample, in the other one CH2 is one sample (8 ns) ahead of CH1. Measured
with one sine on both inputs: 0.0 ns at steps 13 and 16, 8.0 ns at step 46. The firmware scan takes the centre of the window after
CH1's bad stretch, not the longer one (`mcu/fpgamap/src/phase.rs`).

## 2. New inside
- Clocks: clk_in pad (10 MHz, T7) -> global buffer `gclk_clk_in` -> PLL3 reference input REFCLK_10 at site X40Y71 (the buffer
  also clocks the reset generator). PLL3: C0 10 MHz = its feedback, C1 off, C2 6.49 MHz
  = lcd_pclk pad (lags C4 by about 38.5 ns, a quarter of the 154 ns pixel period: the whole setup and hold argument of the LCD data, which leaves fabric registers in `lcd`; `PLL3_LCD_SHIFT_NS` in `clock_params.py`; the sampling edge depends on the display kind, see "LCD sampling edge" below), C3 125 MHz -> PLL0 reference, `ps` and the ADC clock pads, C4 6.49 MHz = `lcd`.
  PLL0: C0 feedback, C1 125 MHz = `core` (capture clock, also the clock of the generator and the DAC), C2 .. C4 off; one GCLK per
  clock (`clock_table.py`). The core clock has three periods (`clock_table.py`): 8 ns true; 7.875 ns in the timing analysis of the
  finished bitstream (sign-off), because a phase step of the capture clock moves its edge by one eighth of the 1 GHz
  oscillator period of PLL0 (0.125 ns) and so shortens one core period by that much; the sign-off has no jitter allowance
  (a path at slack 0 has no margin for the jitter of the two cascaded PLLs, so the achieved slack is that margin: at
  7.875 ns the worst `core` path has 1.26 ns in the product image, 1.49 ns in the debug image, 1.30 ns in the unit image;
  0.93, 1.16 and 0.97 ns with the capturing clock at its earliest and no credit for the shared clock path). The allowance for that
  jitter is 0.3 ns of that conservative slack (a setup path); a hold check on the same clock edge contains no jitter of the two PLLs;
  7.75 ns for place and route, one more step, a margin for the differences between the delay model of the router and
  the analysis (chosen, not measured). A phase step moves the generator output with the capture clock, by the
  same 0.125 ns. The domains `core`, `lcd` and the phase
  stepper's `ps` are held in reset until both PLLs are stable. A fourth clock is not from a PLL: the write strobe pad
  `exmc_nwe` (domain `nwe`, shortest period 91.7 ns = 11 clocks of 120 MHz, `BUS_CLOCKS` in `clock_params.py`) clocks the two flip-flops of the
  reload trigger, so the reload works while every PLL is down. Its hold is checked on the routed design by
  `fpga/common/flow/nwe_hold.py` (called by `pnr.sh`): the bus keeps data, address and NE0 at least that long after the rise
  of NWE: the bus figure is 8.3 ns (one 120 MHz bus clock) and the check needs the clock path plus hold time minus the
  data path to stay below 4.0 ns by default, about half of it, as a stricter gate for the pad and delay model of the analysis
  (chosen, HYPOTHESIS).
- LCD sampling edge: a setting of the display controller (ST7272A data sheet V0.5, register 0x19 bit 0; at least 12 ns setup and
  12 ns hold). Times are nominal, pad delays not counted.

  | Display | Edge of lcd_pclk | Setup / hold |
  |---|---|---|
  | types 1 and 2, after the firmware sent the word 0x19E0 (docs/40, section Display setup bus) | rising | 38.5 / 115.5 ns |
  | default, no such word: kinds U and Z, unknown kind, an image with `map_rev` 4.1 or 4.2, the bootloader, the RAM loader | falling | 115.5 / 38.5 ns |

  HYPOTHESIS: bit 0 = 0 means the rising edge and the lag of C2 has the sign given above; a margin measured at the panel pins would prove it.
  Whether the controller of kinds U and Z has this register is UNKNOWN. The picture does not depend on it: either edge has at least 38.5 ns.

- Reset generator (clocks.py), domain `ref` = the 10 MHz pad through its own global buffer, which runs without any PLL.
  PLL0 leaves its reset after 2048 clocks in a row with the PLL3 lock (0.2 ms), the domains leave theirs after 2048 more
  with both locks. A gap in a lock starts the count again; there is no timeout, because without both locks `fpga_ready` never
  reads 1 and the firmware writes nothing. The release happens once. Two flip-flops per domain carry it into the clock
  of the domain; `core` adds one kept register per block, because one register for all its flip-flops would have too
  slow a net and the router offers no global buffer for a set / reset pin.
- Which core registers have a reset. The reset is the default. A register of a block may be `reset_less` only in one of two
  classes:
    - It holds: its enable is 0 for any pad input while the registers with a reset are at their reset values. It then keeps
      its power-up value, also on an irregular clock edge during the release.
    - It is read only under a valid bit that has a reset. Its value during the reset does not matter.

    In doubt: reset, because a forgotten counter without a reset fails silently. The registers that pads.py and clocks.py
    clock with `core` have no reset, because the domain itself has none. They hold because their inputs come from registers
    that are held: the toggle that carries the phase command to the phase stepper (`pulse_to` in clocks.py) sees no command,
    and the switch of the DAC clock pad (pads.py) waits for the release.
- Ready and lock lost: `fpga_ready` = 1 needs the released core and both locks. After the release, `ref` sets the sticky flag
  behind `pll_lock_lost` when a lock is low; locks are sampled every 100 ns, so a shorter low pulse can be missed. A loss resets
  nothing: the firmware would not know that its settings are gone. The firmware waits for `fpga_ready` = 1 before it writes any
  setting.
- Which clock failed: bits 1 to 4 of `pll_lock_lost`, read when `fpga_ready` stays 0. The two locks go from the PLLs to the
  bus pads without a register: a synchroniser in `ref` would keep the old level when the reference clock stops, and only the lock
  that is low now while bit 0 is still 0 shows that fault. `ref_ran` is one flip-flop that the first edge of `ref` sets.

  | Fault | `fpga_ready` | bits 4 3 2 1 0 (ran, released, PLL0, PLL3, lost) |
  |---|---|---|
  | none | 1 | 1 1 1 1 0 |
  | from the FPGA load on: no reference clock | 0 | 0 0 0 0 0 |
  | from the FPGA load on: PLL3 does not lock (PLL0 stays in its reset) | 0 | 1 0 0 0 0 |
  | from the FPGA load on: PLL0 does not lock | 0 | 1 0 0 1 0 |
  | from the FPGA load on: no core clock, or a lock that is never high for 2048 clocks in a row | 0 | 1 0 1 1 0 (an unsteady lock can also read 0) |
  | later: PLL3 loses its lock | 0 | 1 1 x 0 1 (x: PLL0 runs on an output of PLL3 and can lose its lock too) |
  | later: PLL0 loses its lock | 0 | 1 1 0 1 1 |
  | later: the reference clock stops | 0 | 1 1 x 0 0 |
  | a lock was lost and is back | 1 | 1 1 1 1 1 |

  HYPOTHESIS: the lock output of a PLL goes low when its reference stops (not measured). If it stays high, `fpga_ready` stays 1 and
  no bit shows the fault. Two cases stay open. A reference clock that stops after bit 0 was set reads as a lost PLL3 lock. One
  that stops between its first edge and the release reads as a PLL that does not lock.
- `Top` exposes three extra outputs for this layer: `cmd`, `top_settings`, `gen_on`. In the chip it has the input
  `released` and no clock input (the parent defines the domains). The core emitted alone (`emit.py top`: the co-simulation model,
  testbenches, block synthesis) has the clock inputs `clk` instead and starts from its power-up values.
- The four parts of the chip (`Clocks`, `Pads`, `Top`, `UnitTestBank`) have a signature each and know nothing of each other;
  `chip.py` alone connects them. The emit fails on an input without a connection and on an output pin that nothing drives (`port_check.py`; the three pins tied high by design excepted) and on a clock net that is not in
  `clock_table.py`.
- `ps` (the stepper; the `cmd_cap_phase` pulse crosses from `core` through a
  pulse synchroniser, `cap_phase` is static by then) also clocks the ADC
  clock pads, `lcd` the lcd_18 counter; every control bit of these pads crosses into its domain through a 2-flip-flop
  synchroniser, `FFSynchronizer`. The DAC pads are clocked by `core`, so their control bits do not cross.
- `sleep`: a settings register of the facade, power-up 0 = awake (`top_settings.sleep`; pads.py synchronises
  the ADC bit into `ps`); bit 0 holds the ADC clock pads low, bit 1 the DAC clock pad low, a write of 0 restores
  both. The internal clocks keep running, `core` included, so the write that wakes is taken like any other write (none is while a PLL is unlocked). Core clock stop is not built (no global-buffer CE timing /
  sim model in the toolchain).
- Bus read: the output enable of the data pads is set in every read cycle (NE0 and NOE low), whichever part answers
  (image ID, ready, lock lost, the facade, the test bank).
- Clock crossings that hold a bus while the receiver samples it (`cdc.pulse_to`: ps, `cdc.handover_words`: lcd) must
  arrive within 2 periods of the receiving clock after the event or request; `fpga/common/flow/cross_bound.py` checks that on the routed design.
- Every used primitive input is driven: the chip reads an open input as 1 (the OPEN-1 rule: docs/GLOSSARY.md, headers of `clocks.py` and `pads.py`).
- The unit image (`HDS_IMAGE=unit`) is the product image plus the test bank (docs/44).

## Restore image: `fpga/restore/chip.py`

`fpga/restore/emit.py` emits a second, small chip with the same module name and pins
(`fpga/common/flow/pnr.sh` builds it with `HDS_IMAGE=restore`). It has no
oscilloscope core, no PLL0 and no register facade, and shows its picture without any bus access.
Its place is FPGA flash slot B: the FPGA loads it when slot A is broken (docs/18). On a scope it has
run by the console command `RELOAD B`; the FPGA going to it by itself has not been tried yet.

- Clocks: PLL3 with the parameters of the product image; its 125 MHz outputs have no load. `lcd`
  leaves its reset 2048 reference clocks after the lock. `clock_table.py` has its own clock list
  (`RESTORE`: the outputs of PLL3 and the bus clocks that this image uses), written to `clocks.sdc`.
- Reads (docs/46 section Base ABI): 0xBE = image ID, 0x04 = `RESTORE_MAP_REV` = 0x0001 (major 0 =
  no facade rows), 0x06 = build word,
  0x49 = 1 while PLL3 is locked, every other address 0. The data pads are driven only while NE0 and
  NOE are low. No clock takes part in a read.
- Writes: only the reload trigger 0xBE (`multiboot.py`, as in the product image).
- LCD: the scan timing of `lcd_timing.py`, shared with `compose.py`; lcd_18 rises after `LCD_ON_DELAY` pixel clocks, the backlight pin
  goes high for good at the first frame start after that.
- Picture: RESTORE MODE and FPGA IMAGE BROKEN, centred, white on black, capitals 20 pixels high.
  `fpga/restore/gen_restore_text.py` draws both lines with the device font `mcu/ui/faces/H1_M.txt`
  into the bitmap `fpga/restore/text.py`; LUTs hold it, one bit = 2 x 2 pixels. After a change
  of the font or the text run the script again; the bench compares the pins with the font.
- Every other output pin has a fixed level from the table `LEVELS`. `fpga/restore/emit.py` refuses an emitted
  chip whose constant output pins are not exactly the pins of that table.

## 3. Verification: `fpga/scope/verify/chip/verify.sh`
`tb_chip.v` on the emitted chip (PLL model clocks, GD32 bus timing at the pads, writes by v3 name via `mk_map_vh.py`):
`fpga_ready` reads 1, `image_id` reads the image ID (bits 13/14 differ at the pads: the swap is visible), `RELOAD_KEY` twice + release -> one
MBOOT request, offset PWM on out46, lcd_pclk / adc_clk toggle, capture phase sequences -> psstep pulses = |target -
position| (re-apply 0, sign flips, sweep). Signal path (product image): pseudo-random codes at the 16 ADC pins, one
record, 64 words per channel read over the bus = the codes at the pins, both channels with the same latency; the pin
order is also checked in the emitted Verilog (`adc_pins_check.py`). Damages: `damages.tsv`. Known limits: the ODDR d0/d1 edge order of the
model vs the chip (forwarded clocks inverted; the order is stated once, in `pads.py`); the PLL model's phase step (one VCO eighth) is not
the chip's (unit).
