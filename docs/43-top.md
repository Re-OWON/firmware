# 43 - Chip top: pads, clocks, multiboot

Specifies the chip top: the pad layer (bus bit swap, ADC / DAC / LCD pins, board pins, pad electrical settings), the
PLLs and global clocks, the reset generator, the capture phase stepper, the image ID, the ready and lock-lost rows and the
reload trigger.

- **Code:** `fpga/hds307s/chip.py` (module `hds307s_fpga`, one port per chip pin; pin list `pins.py`) with its parts side
  by side: `clocks.py` (`u_clocks`: PLLs, clock buffers, phase stepper; parameters and frequencies in `clock_table.py`),
  `pads.py` (`u_pads`; reload trigger and sleep bits in `multiboot.py`), `top.py` (`u_core`), `testbank.py`
  (`u_testbank`, test and unit images, docs/44).
- **Verification:** `fpga/verify/chip/verify.sh` (`tb_chip.v` on the emitted chip + budget synthesis), place and
  route + bitstream + timing `fpga/verify/chip/pnr.sh`.
- **Stock behaviour it is modelled on:** docs/09 pinout (pin roles), the stock simulation of the ADC input stage and the LCD (pin
  orders), docs/18 (multiboot key). Pad / PLL / GCLK instance names follow the stock
  flow's names (the place-and-route flow places by name).
- MCU registers: docs/46 §1 (0x49 ready, 0x4A lock lost, 0xBE image ID and reload), §4 (0xB0/0xB1 capture phase), 0xB9
  sleep. Register numbers in the tables are the v3 addresses of docs/46.

## 1. Contract
| Item | Rule | Regs / pins | Src |
|---|---|---|---|
| EXMC bus | MCU bit 13 on pad exmc_d14, bit 14 on pad exmc_d13, both directions; everything inside is MCU order | exmc_d* | unit fact visible to the firmware, docs/09 + imageswitch.S |
| image ID | a read of 0xBE drives `regmap_v3.IMAGE_ID_V3` = 0x53C3 (interface v3, docs/46 §1; in MCU order; stock IDs 0xBE01 / 0x27C1 differ) | R 0xBE | OWN (docs/18) |
| multiboot | two flip-flops clocked by the write strobe: slot (DYNAMIC address: A = offset 0, B = 0x100000) and rebootn. Keys (MCU order): 0xD007 = A, 0xD00B = B. A write to 0xBE of the key of the other slot, while rebootn is high, selects that slot; of the key of the selected slot takes rebootn low (reload); of the key of the other slot, while rebootn is low, takes it high and keeps the slot; of any other value takes it high. The firmware writes key, key, 0 | W 0xBE | OWN (docs/18, imageswitch.S) |
| ready, lock lost | 0x49 bit 0 = 1 when the core has left its reset and both PLL locks are high; 0 at once when a lock is lost. 0x4A bit 0 = a lock was lost since the release from reset, sticky until the next FPGA load, answered without the core clock. Both are read by the pad layer, so they answer while a PLL is down; an image without 0x4A reads 0 there (`map_rev` unchanged, docs/46 §1) | R 0x49, 0x4A | OWN (docs/46) |
| ADC data | pad register on the capture clock (rising edge); CH1 (0x4B) bits 0..7 = adc_d8..d15, CH2 (0x4C) = adc_d7 d6 d5 d4 d3 d2 d0 d1 | adc_d* | stock simulation (ADC input stage) |
| ADC clocks | adc_clk0/1 = the 125 MHz PLL3 output C3 forwarded through ODDR (d0 0, d1 1 = inverted, stock values) | adc_clk0/1 | RTL-IF |
| capture phase | 0xB0 = absolute phase value; each 0xB1 write (also bare, = re-apply) moves PLL0 to (0xB0 bit 8 ? -1 : +1) x 0xB0[7:0] steps from the power-up phase: steps = target - position, one psstep pulse at a time, the next one after the PLL has answered with psdone or, without an answer, 64 `ps` clocks (512 ns) later; no PLL0 reset. A new 0xB1 write replaces the target also during a move. The position is not cleared by a lock loss | W 0xB0, 0xB1 | stock firmware |
| DAC | dac_d k = generator code bit k (generator pin order), ODDR with the same word on both edges (stock: falling copy); dac_clk forwarded (d0 0, d1 on) while the generator's `dac_clk_on` = 1 (docs/42 §1), low until the core is released (pads.py; stock: clock gate on gen_on) | gen_on | RTL-IF |
| LCD | RGB565 one palette bit per pin: B0..B4 = lcd_3 4 8 7 14, G0..G5 = lcd_15 17 16 0 19 2, R0..R4 = lcd_1 6 10 5 9; hsync lcd_12, vsync lcd_11, de lcd_13; lcd_pclk = PLL3 C2 | lcd_* | stock simulation (LCD ball list) |
| lcd_18 pin | lcd_18 = LCD on flag: low for 1000 pixel clocks after power-up, then high (registered 'counter at zero'); no register restarts it | lcd_18 | stock simulation (counter); polarity / length RTL-IF |
| board pins | coupling out45/out31, atten out40/out32, bw out43/out33, gain bits 0..5 out42 41 44 37 36 34, aux_sw out18/19, offset PWM out46/47, backlight out20, buzzer out16, ser2 out0 clk / out2 data / out26 frame (constant 1, docs/40), band PWM out28/29, gen_off out30 | out* | docs/09 (FACT rows) |
| generator pin | gen_off (out30) = 1 disconnects the generator output and powers up 1: the core clock, and with it the first settings, comes only after the PLL lock | out30 | OWN |
| unowned pins | out35 = 0; out38/out39 = board.adc_mux (docs/40; power-up 1/1 until the firmware writes the channel enables: HYPOTHESIS, stock power-up value open) | - | OWN |
| pad electrical | per pad IOTYPE / DRIVE / PULLMODE / SLEWRATE (+ SRMODE: ASYNC on the 33 pads with an IO register, the converter pads and the ADC data inputs; none elsewhere) = the board's values from our own pad table (`fpga/hds307s/pins.py` `pad_table()`; `pins_elec.py` writes the pin-file keys + `pads.json`, the bitstream generator's `--pads`; gate `pad_table_check.py`); MODE / TSMUX / IO registers are ours; PULLMODE / SLEWRATE of driven pads stay HYPOTHESIS (no unit scenario sees them) | all pads | RTL-IF (board fact: bank VCCIO, load; the pin table's iotype / drive match the vendor tool TD 5.0.3 bit-exact) |

## 2. New inside
- Clocks: clk_in pad (10 MHz) -> PLL3 refclk directly (no GCLK). PLL3: C0 10 MHz = its feedback, C1 off, C2 6.49 MHz
  = lcd_pclk pad (phase-shifted), C3 125 MHz -> PLL0 reference, `ps` and the ADC clock pads, C4 6.49 MHz = `lcd`.
  PLL0: C0 feedback, C1 125 MHz = `core` (capture clock, also the clock of the generator and the DAC), C2 .. C4 off; stock parameters for the outputs in use, one GCLK per
  clock (`clock_table.py`). The core clock has three periods (`clock_table.py`): 8 ns true; 7.875 ns in the timing analysis of the
  finished bitstream (sign-off), because a phase step of the capture clock moves its edge by one eighth of the 1 GHz
  oscillator period of PLL0 (0.125 ns) and so shortens one core period by that much; 7.75 ns for place and route, one
  more step, a margin for the jitter of the two cascaded PLLs and for the differences between the delay model of the
  router and the analysis (chosen, not measured). A phase step moves the generator output with the capture clock, by the
  same 0.125 ns. The domains `core`, `lcd` and the phase
  stepper's `ps` are held in reset until both PLLs are stable.
- Reset generator (clocks.py), domain `ref` = the 10 MHz pad through its own global buffer, which runs without any PLL.
  PLL0 leaves its reset after 2048 clocks in a row with the PLL3 lock (0.2 ms), the domains leave theirs after 2048 more
  with both locks. A gap in a lock starts the count again; there is no timeout, because without both locks 0x49 never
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
- Ready and lock lost: 0x49 = 1 needs the released core and both locks. After the release, `ref` sets the sticky flag
  behind 0x4A when a lock is low; locks are sampled every 100 ns, so a shorter low pulse can be missed. A loss resets
  nothing: the firmware would not know that its settings are gone. The firmware waits for 0x49 = 1 before it writes any
  setting.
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
- 0xB9 sleep: a settings register of the facade, power-up 0 = awake (`top_settings.sleep`; pads.py synchronises
  the ADC bit into `ps`); bit 0 holds the ADC clock pads low, bit 1 the DAC clock pad low, a write of 0 restores
  both. The internal clocks keep running, `core` included, so the write that wakes is taken like any other write (none is while a PLL is unlocked). Core clock stop is not built (no global-buffer CE timing /
  sim model in the toolchain).
- Bus read: the output enable of the data pads is set in every read cycle (NE0 and NOE low), whichever part answers
  (image ID, ready, lock lost, the facade, the test bank).
- Clock crossings that hold a bus while the receiver samples it (`cdc.pulse_to`: ps, `cdc.handover_words`: lcd) must
  arrive within 2 periods of the receiving clock after the event or request; `fpga/verify/chip/cross_bound.py` checks that on the routed design.
- Every used primitive input is driven: the chip reads an open input as 1 (OPEN-1 rule, headers of `clocks.py` and `pads.py`).
- The unit image (`HDS_IMAGE=unit`) is the product image plus the test bank (docs/44).

## 3. Not kept
- Stock CSB clock gate of the DAC clock and the capture-clock gate: the DAC pad clock is gated by ODDR data (and
  held low by 0xB9 bit 1), the clock inside the chip runs on (the generator's gen_on logic decides the code).
- 3 derived global clocks of the stock core (bus strobes, display time base): this core has no LUT clocks.
- Stock 0xBE image IDs.

## 4. Verification: `fpga/verify/chip/verify.sh`
`tb_chip.v` on the emitted chip (PLL model clocks, GD32 bus timing at the pads, writes by v3 name via `mk_map_vh.py`):
0x49 reads 1, 0xBE reads the image ID (bits 13/14 differ at the pads: the swap is visible), key 0xD007 twice + release -> one
MBOOT request, offset PWM on out46, lcd_pclk / adc_clk toggle, capture phase sequences -> psstep pulses = |target -
position| (re-apply 0, sign flips, sweep). Signal path (product image): pseudo-random codes at the 16 ADC pins, one
record, 64 words per channel read over the bus = the codes at the pins, both channels with the same latency; the pin
order is also checked in the emitted Verilog (`adc_pins_check.py`). Damages: `damages.tsv`. Known limits: the ODDR d0/d1 edge order of the
model vs the chip (forwarded clocks inverted = stock values kept); the PLL model's phase step (one VCO eighth) is not
the chip's (unit).
