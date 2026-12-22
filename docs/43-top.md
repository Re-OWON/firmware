# 43 - Chip top: pads, clocks, multiboot

Specifies the chip top: the pad layer (bus bit swap, ADC / DAC / LCD pins, board pins, pad electrical settings), the
PLLs and global clocks, the capture phase stepper, the image ID and the multiboot latch, the BW-2 test outputs.

- **Code:** `fpga/hds307s/chip.py` (module `hds307s_fpga`, one port per chip pin; pin list `pins.py`),
  `fpga/hds307s/clk_io.py` (clock / IO layer around the core `Top`), `fpga/hds307s/eg4_async.v` (clock-free latches).
- **Verification:** `fpga/verify/chip/verify.sh` (`tb_chip.v` on the emitted chip + budget synthesis), place and
  route + bitstream + timing `fpga/verify/chip/pnr.sh` (see `toolchain/README.md`).
- **Stock behaviour it is modelled on:** docs/09 pinout (pin roles), ../docs/14 'ADC input stage' + 'LCD' (pin
  orders), docs/18 + `../tools/patch/imageswitch.S` (multiboot key). Pad / PLL / GCLK instance names follow the stock
  flow's names (the place-and-route flow places by name).
- MCU registers: docs/46 §1 (0x49, 0xBE), §4 (0xA6-0xA8 BW-2, 0xE0/0xE1 capture phase). Register numbers in the table
  are stock word addresses (docs/31).

## 1. Contract
| Item | Rule | Regs / pins | Src |
|---|---|---|---|
| EXMC bus | MCU bit 13 on pad exmc_d14, bit 14 on pad exmc_d13, both directions; everything inside is MCU order | exmc_d* | unit fact visible to the firmware, docs/09 + imageswitch.S |
| image ID | a read of 0xBE drives `clk_io.IMAGE_ID` = 0x53C3 (interface v3, docs/46 §1; in MCU order; stock IDs 0xBE01 / 0x27C1 differ) | R 0xBE | OWN (docs/18) |
| multiboot | a write of 0xD007 (MCU order = 0xB007 at the pads) or 0xD00B to 0xBE sets a clock-free key latch and the matching address latch (DYNAMIC address: key 0xD007 -> offset 0, 0xD00B -> 0x100000), the next 0xBE write of another value releases the key latch: rebootn rises -> reload slot A / slot B; the address is held through the release | W 0xBE | OWN (docs/18, imageswitch.S) |
| ADC data | pad register on the capture clock (rising edge); CH1 (0x4B) bits 0..7 = adc_d8..d15, CH2 (0x4C) = adc_d7 d6 d5 d4 d3 d2 d0 d1 | adc_d* | stock simulation (../docs/14 ADC input stage) |
| BW-2 DAC clock phase | W 0xAF ets_dac_phase (format of 0xD0: bit 8 direction, [7:0] count; the write applies it) = absolute C2 (clk_dac125_ps) target in 125 ps steps from the power-up phase; own position counter per output, the capture (C1) count is never touched; psclksel 1 at rest, 2 only around a DAC step; capture steps first | W 0xAF, PLL0 psclksel | OWN; C2 step = HYPOTHESIS |
| BW-2 out38 toggler | dac domain; W 0x28 fe_toggle_ctl bit 0 run, [15:4] periods (0 = continuous while run); W 0x8F fe_toggle_half [11:0] half period in DAC clocks (0 = 1024); a write of either restarts from an inverted half; off (power-up) = out38 is the fectl 0x27 value | W 0x28, 0x8F, out38 | OWN; solid-state switch = HYPOTHESIS |
| ADC clocks | adc_clk0/1 = 125 MHz forwarded through ODDR (d0 0, d1 1 = inverted, stock values) | adc_clk0/1 | RTL-IF |
| capture phase | 0xD0 = absolute phase value; each 0xD1 write (also bare, = re-apply) moves PLL0 to (0xD0 bit 8 ? -1 : +1) x 0xD0[7:0] steps from the power-up phase: steps = target - position, one psstep pulse per 8 psclk clocks, no PLL0 reset | W 0xD0, 0xD1 | stock firmware |
| DAC | dac_d k = generator code bit k (generator pin order), ODDR with the same word on both edges (stock: falling copy); dac_clk forwarded (d0 0, d1 gen_on) only while gen_on = 1 (stock: clock gate on gen_on) | gen_on | RTL-IF |
| LCD | RGB565 one palette bit per pin: B0..B4 = lcd_3 4 8 7 14, G0..G5 = lcd_15 17 16 0 19 2, R0..R4 = lcd_1 6 10 5 9; hsync lcd_12, vsync lcd_11, de lcd_13; lcd_pclk = PLL3 C2 | lcd_* | stock simulation (../docs/14 LCD ball list) |
| 0xF8 pin | lcd_18 = LCD on flag: low for 1000 pixel clocks after power-up and after each 0xF8 write, then high (registered 'counter at zero') | S 0xF8 | stock simulation (../docs/14: counter preset by the 0xF8 strobe); polarity / length RTL-IF |
| board pins | coupling out45/out31, atten out40/out32, bw out43/out33, gain bits 0..5 out42 41 44 37 36 34, aux_sw out18/19, offset PWM out46/47, backlight out20, buzzer out16, ser2 out0 clk / out2 data / out26 frame, band PWM out28/29, gen_off out30 | out* | docs/09 (FACT rows) |
| unowned pins | out35 = 0; out38/out39 = board.adc_mux (docs/40; power-up 1/1 until the firmware writes the channel enables: HYPOTHESIS, stock power-up value open) | - | OWN |
| pad electrical | per pad IOTYPE / DRIVE / PULLMODE / SLEWRATE (+ SRMODE where ours writes none) = the board's values from our own pad table (`fpga/hds307s/pins.py` `pad_table()`; `pins_elec.py` writes the pin-file keys + `pads.json`, `eg4_bitgen.py --pads`; gate `pad_table_check.py`); MODE / TSMUX / IO registers are ours; PULLMODE / SLEWRATE of driven pads stay HYPOTHESIS (no unit scenario sees them) | all pads | RTL-IF (board fact: bank VCCIO, load; `toolchain/data/pins.csv` iotype / drive match the vendor tool TD 5.0.3 bit-exact) |

## 2. New inside
- Clocks: clk_in pad -> PLL3 refclk directly (no GCLK) (C0 10 MHz feedback = `fe`, C1 adc pads, C2 lcd_pclk, C3
  125 MHz -> PLL0 ref + psclk, C4 6.49 MHz = `lcd`); PLL0 (C0 feedback, C1 = `core` capture, C2 = `dac`), stock
  parameters; one GCLK per clock.
- `Top` exposes three extra outputs for this layer: `cmd`, `top_settings`, `gen_on`. Its domain resets are tied 0
  (power-up values only).
- Pad-side domains are local: `ps` (stepper: toggle-synchronised start, count + direction sampled then), `lcdpad`
  (0xF8 pulse), `dacpad` (gen_on 2-FF synchroniser for the forwarded clock).
- 0xB9 sleep (NI10-F1, caps bit 1): clock-free `eg4_latch` cells on the bus write (clk_io.py SleepLatch, like the
  0xBE multiboot enable); bit 0 holds the ADC clock pads low, bit 1 the DAC clock pad low, a write of 0 restores both.
  Core clock stop is not built (no global-buffer CE timing / sim model in the toolchain).
- Every used primitive input is driven: the chip reads an open input as 1 (OPEN-1 rule, `clk_io.py` header).
- The reduced unit-test image (`HDS_REDUCED=1`) keeps this layer and adds the test bank and pull probe (docs/44).

## 3. Not kept
- Stock CSB clock gate of the DAC clock and the capture-clock gate: the DAC pad clock is gated by ODDR data (and
  held low by 0xB9 bit 1), the internal `dac` domain runs on (the generator's gen_on logic decides the code).
- 3 derived global clocks of the stock core (bus strobes, display time base): this core has no LUT clocks.
- Stock 0xBE image IDs.

## 4. Verification: `fpga/verify/chip/verify.sh`
`tb_chip.v` on the emitted chip (PLL model clocks, GD32 bus timing at the pads, writes by v3 name via `mk_map_vh.py`):
0x49 reads 1, 0xBE reads the image ID (bits 13/14 differ at the pads: the swap is visible), 0xD007 + release -> one
MBOOT request, offset PWM on out46, lcd_pclk / adc_clk toggle, capture phase sequences -> psstep pulses = |target -
position| (re-apply 0, sign flips, sweep). Signal path (product image): pseudo-random codes at the 16 ADC pins, one
record, 64 words per channel read over the bus = the codes at the pins, both channels with the same latency; the pin
order is also checked in the emitted Verilog (`adc_pins_check.py`). Damages: `damages.tsv`. Known limits: the ODDR d0/d1 edge order of the
model vs the chip (forwarded clocks inverted = stock values kept); the PLL model's phase step (one VCO eighth) is not
the chip's (unit).
