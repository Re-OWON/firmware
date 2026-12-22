# 43 - Chip top: pads, clocks, multiboot

Specifies the chip top: the pad layer (bus bit swap, ADC / DAC / LCD pins, board pins, pad electrical settings), the
PLLs and global clocks, the capture phase stepper, the image ID and the multiboot latch.

- **Code:** `fpga/hds307s/chip.py` (module `hds307s_fpga`, one port per chip pin; pin list `pins.py`) with its parts side
  by side: `clocks.py` (`u_clocks`: PLLs, clock buffers, phase stepper; parameters and frequencies in `clock_table.py`),
  `pads.py` (`u_pads`; reload trigger and sleep latches in `multiboot.py`), `top.py` (`u_core`), `testbank.py`
  (`u_testbank`, test and unit images, docs/44).
- **Verification:** `fpga/verify/chip/verify.sh` (`tb_chip.v` on the emitted chip + budget synthesis), place and
  route + bitstream + timing `fpga/verify/chip/pnr.sh` (see `toolchain/README.md`).
- **Stock behaviour it is modelled on:** docs/09 pinout (pin roles), ../docs/14 'ADC input stage' + 'LCD' (pin
  orders), docs/18 + `../tools/patch/imageswitch.S` (multiboot key). Pad / PLL / GCLK instance names follow the stock
  flow's names (the place-and-route flow places by name).
- MCU registers: docs/46 §1 (0x49, 0xBE), §4 (0xE0/0xE1 capture phase). Register numbers in the table
  are stock word addresses (docs/31).

## 1. Contract
| Item | Rule | Regs / pins | Src |
|---|---|---|---|
| EXMC bus | MCU bit 13 on pad exmc_d14, bit 14 on pad exmc_d13, both directions; everything inside is MCU order | exmc_d* | unit fact visible to the firmware, docs/09 + imageswitch.S |
| image ID | a read of 0xBE drives `regmap_v3.IMAGE_ID_V3` = 0x53C3 (interface v3, docs/46 §1; in MCU order; stock IDs 0xBE01 / 0x27C1 differ) | R 0xBE | OWN (docs/18) |
| multiboot | a write of 0xD007 (MCU order = 0xB007 at the pads) or 0xD00B to 0xBE sets a clock-free key latch and the matching address latch (DYNAMIC address: key 0xD007 -> offset 0, 0xD00B -> 0x100000), the next 0xBE write of another value releases the key latch: rebootn rises -> reload slot A / slot B; the address is held through the release | W 0xBE | OWN (docs/18, imageswitch.S) |
| ADC data | pad register on the capture clock (rising edge); CH1 (0x4B) bits 0..7 = adc_d8..d15, CH2 (0x4C) = adc_d7 d6 d5 d4 d3 d2 d0 d1 | adc_d* | stock simulation (../docs/14 ADC input stage) |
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
- PLL0 start (clocks.py): PLL0 is held in reset by one flip-flop in the 125 MHz PLL3 domain. It is released after 2^16
  clocks in a row with the PLL3 lock (0.52 ms), or 2^20 clocks after configuration (8.4 ms) if that never happens. It is
  released once and never set again, so a lock output that toggles or stays low cannot stop or shorten the core clock.
- `Top` exposes three extra outputs for this layer: `cmd`, `top_settings`, `gen_on`. Its domain resets are tied 0
  (power-up values only).
- Pad-side domains are local: `ps` (stepper: toggle-synchronised start, count + direction sampled then), `lcdpad`
  (0xF8 pulse), `dacpad` (gen_on 2-FF synchroniser for the forwarded clock).
- 0xB9 sleep (NI10-F1, caps bit 1): flip-flops clocked by the write strobe NWE (multiboot.py SleepBits, like the
  0xBE reload trigger); bit 0 holds the ADC clock pads low, bit 1 the DAC clock pad low, a write of 0 restores both.
  Core clock stop is not built (no global-buffer CE timing / sim model in the toolchain).
- Every used primitive input is driven: the chip reads an open input as 1 (OPEN-1 rule, headers of `clocks.py` and `pads.py`).
- The unit image (`HDS_REDUCED=1`) is the product image plus the test bank and the pull probe (docs/44).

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
