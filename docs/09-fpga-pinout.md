# 09 FPGA pinout and clocks (EG4X20BG256)

The board around the FPGA as decoded from the stock bitstream: ball / pad roles, IO standards, PLL and clock
network, every stock output pin. It applies to this firmware as the board fact sheet: the design's pin list
(`fpga/hds307s/pins.py`) and pad electrical settings (docs/43) follow it. Register meanings
in the pin table are those of the stock design (stock word addresses, docs/31).

Tool: the pin decoder of the bitstream tools (ball ↔ pad ↔ IO tile ↔ decoded settings); it is not published.
Derived tables: the pin table (CSV) and the TD constraint file `hds307s.adc`; both are generated and not published.

```sh
pin decoder <TD device database> <decoded stock tiles> --csv <pin table>
```

## Summary

| Item | Result | Status |
|---|---|---|
| Ball map source | `architecture` table in the decrypted TD 5.0.3 chip db, column `bga256x` (= EG4X20BG256) | confirmed |
| Pad name → IO tile | `PL<y>`→(0,y), `PR<y>`→(40,y), `PT<x>`→(x,71), `PB<x>`→(x,0); letter A–D = IOL0–3 | confirmed (all 71 IO tiles match) |
| Pads with settings | 113 used (65 out, 32 in, 16 bidir) + 7 with only tristate-register bits (unused) | likely |
| IO standard | decoder names LVCMOS18 / 4 mA = bits of LVCMOS33 / 8 mA SLOW (96 pads, 'IO standard' below) and LVCMOS33 / 8 mA fast slew (17 DAC/ADC-clock pads) | confirmed (IO matrix + TD oracle, P14b) |
| Clock input | T7 (PT20B, `gclkiot_4`) → only load: PLL3 reference (netlist) | confirmed (routing) |
| PLLs | PLL3 from T7, PLL0 cascaded from PLL3 C3; settings below | confirmed (settings, routing); input frequency open |
| MCU link | EXMC bus: 16 bidir data pads + 11 inputs (8 address + NOE/NWE/NE0), see the MCU-FPGA interface notes | likely (both sides agree) |

### IO standard (corrected after the TD round trip)

The bits store the driver setting, not the standard's name. My first reading ("every pad fits LVCMOS33 8 mA")
was **wrong**: when TD 5.0.3 encodes LVCMOS33 at 8 mA the bits differ from the original. Encoding the decoded
values instead (96 pads **LVCMOS18**, outputs 4 mA; 17 fast-slew pads LVCMOS33 8 mA) reproduces every original
IO bit exactly. So the original pads are bit-identical to TD's LVCMOS18/4 mA (another standard with
identical bits cannot be ruled out). Odd but true: bank 3 then mixes 1.8 V-coded EXMC pads with two 3.3 V DAC
pads. Whatever the designer wrote, the pin table and `hds307s.adc` now carry the bit-exact values.
*(LVCMOS18 / 4 mA is the decoder's name for these bits, not the board standard: see 'IO standard' below.
The round trip set the values as pad parameters from the pin table; TD takes the standard from the pad, not from
the `.adc`, so the `.adc` only mirrors pins.csv.)*

**IO standard:** TD 5.0.3's LVCMOS18 always sets a
slew bit (default SLOW = SLEW_0; vendor-tool IO matrix, 966/966 builds exact): a TD
LVCMOS18/4 mA build of J14 decodes `SLEWRATE=SLOW`, the stock J14 has no slew term (vendor-tool oracle build, decoded).
LVCMOS33 8 mA SLOW has the LVCMOS18/4 mA drive bits and no slew bit (report: "true alias"), so the 96 pads are
**LVCMOS33 8 mA SLOW**, and every VCCIO group (left 1+2, bottom 3+4, right 5+6, top 7+8) has such drivers -> all
banks 3.3 V, inputs LVCMOS33 (TD timing: input 1596 ps, not LVCMOS18's 2292; output 4491 ps = tarc_OBI_LVCMOS33_8_SLOW).
The pin table keeps the decoder's alias names (they encode the same bits).

## Pin groups

Groups come from the IO settings only (IO registers, DDR, drive, slew, config-pin function). Net names are
placeholders, the index is **not** a bit number. Phase 4 (netlist) and phase 5 (MCU) will confirm and name them.

| Group | Pins | Evidence | Status |
|---|---|---|---|
| ADC data | 16 inputs, banks 5/6 (right edge, balls A1–M2 area) | only pads with IO input registers, all in **DDR** mode (IDDRMODE=DDRX1) | likely |
| ADC clock | F1, H3 (bank 5, next to the ADC data) | 3.3 V fast outputs with **DDR output** register (typical clock forwarding) | likely |
| DAC data | 14 outputs: A4 A5 A6 A7 A8 A9 B5 B6 B8 C4 C7 C9 (bank 4) + A10 B10 (bank 3) | exactly 14 fast-slew 3.3 V outputs = DAC904 width | likely |
| DAC clock | E7 (bank 4) | fast output with DDR output register, next to DAC data | likely |
| EXMC data D0–D15 | 16 bidir pads; bit order D0..D15 = C15 C16 E16 F15 C11 A11 B12 A12 C13 A13 B14 C10 E10 B15 A14 B16 | the only bidir pads; all share one tristate control (two copies of one LUT, netlist); the MCU uses EXMC 16-bit | likely |
| EXMC A16–A23, NOE, NWE, NE0 | 11 inputs: A16 E11, A17 D11, A18 D12, A19 G14, A20 F14, A21 F13, A22 E13, A23 H13, NE0 D14, NWE D16, NOE E15 | exactly 8 + 3; per-pin names from the register-decode fit | likely |
| Config SPI (unused) | R11 `cclk`, P10 `d0/din`, T10 `mosi/csi_b`, T3 `cso_b` (banks 7/8) | no load in the design: configuration pins left as inputs after the FPGA has booted from its SPI flash (fits the MCU interface: the MCU floats PB12–PB15) | likely |
| Clock input | T7 | feeds only the PLL3 reference | confirmed (routing) |
| LCD | N16 = pixel clock (PLL3 C2 directly), 20 pads registered on PLL3 C4 (~6.49 MHz): H16 H14 R14 K14 H15 M13 M14 G16 M15 J12 P16 N14 M16 L13 L12 J16 K15 L14 L16 K16 | the MCU has no LCD bus and sends the frame buffer to the FPGA; 20 = RGB565 + HSYNC/VSYNC/DE + 1 | likely (group), pin roles open |
| Control outputs | 27: 13 on PLL0 C1, 6 on PLL3 C0, 8 from register latches / gated logic | relays, gain/offset, backlight PWM, buzzer, … | guess |

ADC note: the MXT2088 is a dual 8-bit ADC, so 16 lines = 2 × 8 bits. Why DDR input registers are used
(both clock edges) is open; possible reasons are phase-shifted capture or the two channels sharing a clock.

## Clocks

### Global clock sources (from the clock mux tiles)

| Mux tile | Inputs selected | Status |
|---|---|---|
| top premux (x19y71) | `GCLKIOT_4` = pad T7 → global clock; 2 fabric clocks (`PIBCLK0/1`) | confirmed (arcs) |
| left premux (x0y37) | left PLL outputs `PLL0CLK0/1/2` | confirmed (arcs) |
| right premux (x40y37) | right PLL outputs `PLL1CLK0/1`, 3 fabric clocks | confirmed (arcs) |
| bottom premux (x19y0) | `PLL0CLK2/3/4`, 2 fabric clocks | confirmed (arcs) |
| centre muxes (x16 y18/19/54/55) | 16 spine clocks in use (`HPSPX0`–`15`) | confirmed (arcs) |

Which side-local "PLL0/PLL1" is which physical PLL, and which global net goes where, needs the netlist (phase 4).
Bottom premux uses an output 4, and only PLL3 has CLKC4 enabled, so bottom `PLL0` = PLL3 (likely).

### Clock chain (from the netlist)

| Net | Path | Status |
|---|---|---|
| PLL3 reference | pad T7 → `gclkiot_4` → top premux → global clock 1 → `clk0` mux at (40,0) → PLL3 `refclk` | confirmed (routing) |
| PLL3 feedback | PLL3 CLKC0 → right premux → global clock 9 → `clk1` mux at (40,0) → PLL3 `fbclk` | confirmed (routing) |
| PLL0 reference | PLL3 CLKC3 → bottom premux → global clock 14 → `clk0` mux at (0,0) → PLL0 `refclk` | confirmed (routing) |
| PLL0 feedback | PLL0 CLKC0 → left premux → `VTK0` → global clock 8 → `clk1` mux at (0,0) → PLL0 `fbclk` | likely (the `HPSPX8 <- VTK0` select has all-zero bits) |
| PLL0 phase shift | `psclk` = PLL3 CLKC3, `psstep`/`psdown` from flip-flops, `reset` from a LUT | confirmed (routing) |

So both PLLs use external feedback through the clock tree from their own CLKC0 (TD `FEEDBK_PATH = "CLKC0_EXT"`, likely),
and PLL0 runs from a PLL3 output.

### PLL settings

Decoded from the PLL memory blocks. Divider fields
read as N−1 (TD parameters are 1–128; likely).

| | PLL0 (x0y0) | PLL3 (x40y0) |
|---|---|---|
| REFCLK_DIV, FBCLK_DIV | 1, 1 | 1, 1 |
| CLKC0..C4 divider | 8, 8, 8, 8, off | 50, 4, 77, 4, 77 |
| f_VCO | 8 × f_ref | 50 × f_T7 |
| outputs | C0–C3 = f_ref | C1 = C3 = 12.5 × f_T7, C0 = f_T7, C2 = C4 = f_T7 × 50/77 |
| C2 coarse phase | – | CPHASE field 18 of 77 (~90° if it counts VCO cycles; guess) |
| dynamic phase shift | `DPHASE_SOURCE = ENABLE`, stepped by logic | off |
| reference | PLL3 CLKC3 = 12.5 × f_T7 | pad T7 |

With PLL0 fed by PLL3 C3: PLL0 VCO = 100 × f_T7 and its four outputs equal PLL3 C3 (12.5 × f_T7), with a
logic-controlled phase. This fits the firmware's "clock phase" calibration item (ADC capture phase, guess).

**Frequencies.** The oscillator on T7 is not known. Two hints: the MCU's DDS scale factor is exactly
2^48 / 125 MHz, and the ADC runs at 125 MSa/s per channel. Both fit
**f_T7 = 10 MHz** → PLL3 VCO 500 MHz, C1 = C3 = **125 MHz**, C2 = C4 ≈ 6.49 MHz; PLL0 VCO 1 GHz, outputs 125 MHz
(likely, not measured). Checking the oscillator marking on the board would confirm it.

## Bank summary

| Bank | Side | Used | Content (likely) |
|---|---|---|---|
| 1 | left, upper | 20 | outputs |
| 2 | left, lower | 22 | EXMC data part, EXMC address/strobes, outputs |
| 3 | bottom, left | 15 | EXMC data part, EXMC address, 2 DAC lines |
| 4 | bottom, right | 16 | DAC data + clock |
| 5 | right, lower | 20 | ADC data (10), ADC clocks, outputs |
| 6 | right, upper | 13 | ADC data (6), outputs |
| 7 | top, right | 4 | clock input T7, config `cso_b`, 2 outputs |
| 8 | top, left | 3 | config SPI pins (unused after boot) |

(Side names follow the die coordinates; actual board orientation unknown.)

## All used pins

### clock_in (1)

| Net | Ball | Pad | Bank | Dir | Notes |
|---|---|---|---|---|---|
| clk_in | T7 | PT20B | 7 | IN |  |

### adc_data (16)

| Net | Ball | Pad | Bank | Dir | Notes |
|---|---|---|---|---|---|
| adc_d0 | A2 | PR11D | 5 | IN | IDDRMODE=DDRX1 INCEMUX=1 INRSTMUX=RST IN_DFFMODE=FF/LATCH SRMODE=ASYNC |
| adc_d1 | A3 | PR2B | 5 | IN | IDDRMODE=DDRX1 INCEMUX=1 INRSTMUX=RST IN_DFFMODE=FF/LATCH SRMODE=ASYNC |
| adc_d2 | B1 | PR17D | 5 | IN | IDDRMODE=DDRX1 INCEMUX=1 INRSTMUX=RST IN_DFFMODE=FF/LATCH SRMODE=ASYNC |
| adc_d3 | B2 | PR11C | 5 | IN | IDDRMODE=DDRX1 INCEMUX=1 INRSTMUX=RST IN_DFFMODE=FF/LATCH SRMODE=ASYNC |
| adc_d4 | C1 | PR17C | 5 | IN | IDDRMODE=DDRX1 INCEMUX=1 INRSTMUX=RST IN_DFFMODE=FF/LATCH SRMODE=ASYNC |
| adc_d5 | C2 | PR14D | 5 | IN | IDDRMODE=DDRX1 INCEMUX=1 INRSTMUX=RST IN_DFFMODE=FF/LATCH SRMODE=ASYNC |
| adc_d6 | D1 | PR20B | 5 | IN | IDDRMODE=DDRX1 INCEMUX=1 INRSTMUX=RST IN_DFFMODE=FF/LATCH SRMODE=ASYNC |
| adc_d7 | E1 | PR23B | 5 | IN | IDDRMODE=DDRX1 INCEMUX=1 INRSTMUX=RST IN_DFFMODE=FF/LATCH SRMODE=ASYNC |
| adc_d8 | H1 | PR32D | 5 | IN | IDDRMODE=DDRX1 INCEMUX=1 INRSTMUX=RST IN_DFFMODE=FF/LATCH SRMODE=ASYNC |
| adc_d9 | H2 | PR32C | 5 | IN | IDDRMODE=DDRX1 INCEMUX=1 INRSTMUX=RST IN_DFFMODE=FF/LATCH SRMODE=ASYNC |
| adc_d10 | J1 | PR44D | 6 | IN | IDDRMODE=DDRX1 INCEMUX=1 INRSTMUX=RST IN_DFFMODE=FF/LATCH SRMODE=ASYNC |
| adc_d11 | J3 | PR44C | 6 | IN | IDDRMODE=DDRX1 INCEMUX=1 INRSTMUX=RST IN_DFFMODE=FF/LATCH SRMODE=ASYNC |
| adc_d12 | K1 | PR47D | 6 | IN | IDDRMODE=DDRX1 INCEMUX=1 INRSTMUX=RST IN_DFFMODE=FF/LATCH SRMODE=ASYNC TO_DFFMODE=LATCH TO_REGSET=SET |
| adc_d13 | K2 | PR47C | 6 | IN | IDDRMODE=DDRX1 INCEMUX=1 INRSTMUX=RST IN_DFFMODE=FF/LATCH SRMODE=ASYNC |
| adc_d14 | L1 | PR53D | 6 | IN | IDDRMODE=DDRX1 INCEMUX=1 INRSTMUX=RST IN_DFFMODE=FF/LATCH SRMODE=ASYNC TO_DFFMODE=LATCH TO_REGSET=SET |
| adc_d15 | M2 | PR53A | 6 | IN | IDDRMODE=DDRX1 INCEMUX=1 INRSTMUX=RST IN_DFFMODE=FF/LATCH SRMODE=ASYNC |

### adc_clk (2)

| Net | Ball | Pad | Bank | Dir | Notes |
|---|---|---|---|---|---|
| adc_clk0 | F1 | PR35D | 5 | OUT | DO_DFFMODE=FF/LATCH ODDRMODE=DDRX1 OUTRSTMUX=RST SLEWRATE=FAST SRMODE=ASYNC |
| adc_clk1 | H3 | PR35B | 5 | OUT | DO_DFFMODE=FF/LATCH ODDRMODE=DDRX1 OUTRSTMUX=RST SLEWRATE=FAST SRMODE=ASYNC |

### dac_data (14)

| Net | Ball | Pad | Bank | Dir | Notes |
|---|---|---|---|---|---|
| dac_d0 | A10 | PB14D | 3 | OUT | SLEWRATE=FAST SRMODE=ASYNC |
| dac_d1 | B10 | PB14C | 3 | OUT | SLEWRATE=FAST SRMODE=ASYNC |
| dac_d2 | A4 | PB36D | 4 | OUT | SLEWRATE=FAST SRMODE=ASYNC |
| dac_d3 | A5 | PB33D | 4 | OUT | SLEWRATE=FAST SRMODE=ASYNC |
| dac_d4 | A6 | PB30B | 4 | OUT | SLEWRATE=FAST SRMODE=ASYNC |
| dac_d5 | A7 | PB22D | 4 | OUT | SLEWRATE=FAST SRMODE=ASYNC |
| dac_d6 | A8 | PB20D | 4 | OUT | SLEWRATE=FAST SRMODE=ASYNC |
| dac_d7 | A9 | PB17B | 4 | OUT | SLEWRATE=FAST SRMODE=ASYNC |
| dac_d8 | B5 | PB33C | 4 | OUT | SLEWRATE=FAST SRMODE=ASYNC |
| dac_d9 | B6 | PB30A | 4 | OUT | SLEWRATE=FAST SRMODE=ASYNC |
| dac_d10 | B8 | PB20C | 4 | OUT | SLEWRATE=FAST SRMODE=ASYNC |
| dac_d11 | C4 | PB36C | 4 | OUT | SLEWRATE=FAST SRMODE=ASYNC |
| dac_d12 | C7 | PB22C | 4 | OUT | SLEWRATE=FAST SRMODE=ASYNC |
| dac_d13 | C9 | PB17A | 4 | OUT | SLEWRATE=FAST SRMODE=ASYNC |

### dac_clk (1)

| Net | Ball | Pad | Bank | Dir | Notes |
|---|---|---|---|---|---|
| dac_clk | E7 | PB17C | 4 | OUT | DO_DFFMODE=FF/LATCH ODDRMODE=DDRX1 OUTRSTMUX=RST SLEWRATE=FAST SRMODE=ASYNC |

### exmc_data (16)

| Net | Ball | Pad | Bank | Dir | Notes |
|---|---|---|---|---|---|
| exmc_d0 | C15 | PL8C | 2 | BI | bit order from carry chains of 16-bit registers |
| exmc_d1 | C16 | PL8D | 2 | BI | bit order from carry chains of 16-bit registers |
| exmc_d2 | E16 | PL14D | 2 | BI | bit order from carry chains of 16-bit registers |
| exmc_d3 | F15 | PL20A | 2 | BI | bit order from carry chains of 16-bit registers |
| exmc_d4 | C11 | PB12A | 3 | BI | bit order from carry chains of 16-bit registers |
| exmc_d5 | A11 | PB12B | 3 | BI | bit order from carry chains of 16-bit registers |
| exmc_d6 | B12 | PB9C | 3 | BI | bit order from carry chains of 16-bit registers |
| exmc_d7 | A12 | PB9D | 3 | BI | bit order from carry chains of 16-bit registers |
| exmc_d8 | C13 | PB4C | 3 | BI | bit order from carry chains of 16-bit registers |
| exmc_d9 | A13 | PB4D | 3 | BI | bit order from carry chains of 16-bit registers |
| exmc_d10 | B14 | PB1C | 3 | BI | bit order from carry chains of 16-bit registers |
| exmc_d11 | C10 | PB14B | 3 | BI | bit order from carry chains of 16-bit registers |
| exmc_d12 | E10 | PB14A | 3 | BI | bit order from carry chains of 16-bit registers |
| exmc_d13 | B15 | PL5C | 2 | BI | bit order from carry chains of 16-bit registers; **carries MCU data bit 14** (confirmed on the unit: the netlist pad names d13 / d14 are swapped against the MCU data bits) |
| exmc_d14 | A14 | PB1D | 3 | BI | bit order from carry chains of 16-bit registers; **carries MCU data bit 13** (see exmc_d13) |
| exmc_d15 | B16 | PL5D | 2 | BI | bit order from carry chains of 16-bit registers |

### exmc_addr_ctrl (11)

| Net | Ball | Pad | Bank | Dir | Notes |
|---|---|---|---|---|---|
| exmc_a16 | E11 | PB6B | 3 | IN | address bit from register-decode fit to MCU register numbers |
| exmc_a17 | D11 | PB6C | 3 | IN | address bit from register-decode fit to MCU register numbers |
| exmc_a18 | D12 | PB6D | 3 | IN | address bit from register-decode fit to MCU register numbers |
| exmc_a19 | G14 | PL26C | 2 | IN | address bit from register-decode fit to MCU register numbers |
| exmc_a20 | F14 | PL20D | 2 | IN | address bit from register-decode fit to MCU register numbers |
| exmc_a21 | F13 | PL20C | 2 | IN | address bit from register-decode fit to MCU register numbers |
| exmc_a22 | E13 | PL11A | 2 | IN | address bit from register-decode fit to MCU register numbers |
| exmc_a23 | H13 | PL29C | 2 | IN | address bit from register-decode fit to MCU register numbers |
| exmc_ne0 | D14 | PL11C | 2 | IN | strobe role from decode logic |
| exmc_noe | E15 | PL14C | 2 | IN | strobe role from decode logic |
| exmc_nwe | D16 | PL11D | 2 | IN | strobe role from decode logic |

### config_spi (4)

| Net | Ball | Pad | Bank | Dir | Notes |
|---|---|---|---|---|---|
| cfg_cclk | R11 | PT12A | 8 | IN | no fanout in the design (config pin left as input) |
| cfg_csi_b | T10 | PT14D | 8 | IN | no fanout in the design (config pin left as input) |
| cfg_cso_b | T3 | PT33D | 7 | IN | no fanout in the design (config pin left as input) |
| cfg_din | P10 | PT14C | 8 | IN | no fanout in the design (config pin left as input) |

### lcd (21)

| Net | Ball | Pad | Bank | Dir | Notes |
|---|---|---|---|---|---|
| lcd_0 | J16 | PL41D | 1 | OUT | SRMODE=ASYNC registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_1 | K15 | PL44C | 1 | OUT | SRMODE=ASYNC TO_DFFMODE=LATCH TO_REGSET=SET registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_2 | K16 | PL44D | 1 | OUT | SRMODE=ASYNC registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_3 | L12 | PL47C | 1 | OUT | SRMODE=ASYNC TO_DFFMODE=LATCH TO_REGSET=SET registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_4 | L13 | PL47D | 1 | OUT | SRMODE=ASYNC TO_DFFMODE=LATCH TO_REGSET=SET registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_5 | L14 | PL44A | 1 | OUT | SRMODE=ASYNC TO_DFFMODE=LATCH TO_REGSET=SET registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_6 | L16 | PL44B | 1 | OUT | SRMODE=ASYNC TO_DFFMODE=LATCH TO_REGSET=SET registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_7 | M13 | PL50C | 1 | OUT | SRMODE=ASYNC registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_8 | M14 | PL50D | 1 | OUT | SRMODE=ASYNC registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_9 | M15 | PL47A | 1 | OUT | SRMODE=ASYNC TO_DFFMODE=LATCH TO_REGSET=SET registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_10 | M16 | PL47B | 1 | OUT | SRMODE=ASYNC TO_DFFMODE=LATCH TO_REGSET=SET registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_11 | N14 | PL50A | 1 | OUT | SRMODE=ASYNC registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_12 | P16 | PL53D | 1 | OUT | SRMODE=ASYNC TO_DFFMODE=LATCH TO_REGSET=SET registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_13 | R14 | PL56A | 1 | OUT | SRMODE=ASYNC registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_14 | G16 | PL26D | 2 | OUT | SRMODE=ASYNC registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_15 | H14 | PL29D | 2 | OUT | SRMODE=ASYNC registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_16 | H15 | PL32C | 2 | OUT | SRMODE=ASYNC registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_17 | H16 | PL32D | 2 | OUT | SRMODE=ASYNC registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_18 | J12 | PL35D | 2 | OUT | SRMODE=ASYNC registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_19 | K14 | PL35B | 2 | OUT | SRMODE=ASYNC registered on PLL3 C4 (pixel domain); R/G/B/sync role open |
| lcd_pclk | N16 | PL50B | 1 | OUT | driven directly by PLL3 C2 |

### ctrl_out (27)

| Net | Ball | Pad | Bank | Dir | Notes |
|---|---|---|---|---|---|
| out0 | J14 | PL41C | 1 | OUT | ser2 (0xFC/0xFD) serial clock, clk_10m domain, idle 1 (FACT, from the recovered netlist, signal `sclk_pin`) |
| out2 | K12 | PL41A | 1 | OUT | ser2 (0xFC/0xFD) serial data, 16 bits MSB first (b15 b13 b14 b12..b0; slot 6 'aux' = b6), idle 1 (FACT, cap_rest_c10m_h.v sdata_pin) |
| out16 | R12 | PL59A | 1 | OUT | buzzer tone (0xAB bit0 enables; high while the free 0..4999 tone counter < 2500: 2 kHz 50 %) (FACT, cap_rest_c10m_h.v buzz_pin) |
| out18 | T13 | PL59D | 1 | OUT | TO_DFFMODE=LATCH TO_REGSET=SET; 0xAA aux_sw bit 0, cleared while aux_sw_en is low (FACT, recovered netlist, register `aux_sw0_q`); aux_sw_en = free 0..2314 counter (clk_cap125_ps) < 1204 (recovered netlist): a 54 kHz gate, F31 |
| out19 | T14 | PL59C | 1 | OUT | SRMODE=ASYNC; 0xAA aux_sw bit 1 (FACT, core_pin_map rf_aux_sw_1[1]) |
| out20 | F16 | PL20B | 2 | OUT | SRMODE=ASYNC; LCD backlight PWM (FACT, disp_backlight_pwm_out) |
| out26 | J13 | PL35A | 2 | OUT | SRMODE=ASYNC; ser2 frame: low while a frame is shifted, one clock late (FACT, cap_rest_c10m_h.v frame_pin) |
| out28 | C5 | PB30D | 4 | OUT | SRMODE=ASYNC; from stock cap_misc x37y11_s3_q_1: PWM, high while counter a (0..12499, period 12500 = 10 kHz) is below register 0x54 (recovered netlist, FACT gates: not cleared at 211, not 0x56[9:6]) |
| out29 | D5 | PB30C | 4 | OUT | SRMODE=ASYNC; from stock cap_misc x37y11_s3_q_0: PWM, counter a (0..12499) below register 0x56 (cap_rest_pwm_h.v, FACT gates) |
| out30 | E6 | PB28D | 4 | OUT | SRMODE=ASYNC; 0xB8 gen_off: generator off, written 1 at boot (FACT, core_pin_map rf_gen_off) |
| out31 | B3 | PR2A | 5 | OUT | 0x29 coupling bit 2 (FACT, rf_coupling_2[2]; CH2 = HYPOTHESIS from bit order, 2 bits per channel) |
| out32 | C3 | PR14C | 5 | OUT | 0x2A atten_relay bit 1 (FACT, rf_atten_relay[1]); CH2 attenuator relay = HYPOTHESIS (bit order) |
| out33 | D3 | PR20A | 5 | OUT | SRMODE=ASYNC; 0x2E bw_limit bit 1 (FACT, rf_bw_limit[1]); CH2 bandwidth limit = HYPOTHESIS (bit order) |
| out34 | E3 | PR23D | 5 | OUT | SRMODE=ASYNC; 0x58 gain_code bit 5 registered (FACT, cap_rest_regs_h.v gain_code_q[5]; CH2 = HYPOTHESIS, bit order) |
| out35 | E4 | PR23C | 5 | OUT | toggle of counter c at count 0 (clk_10m, counter 0..4999: 1 kHz square) (FACT, cap_rest_c10m_h.v tog_pin); role open |
| out36 | F3 | PR26D | 5 | OUT | SRMODE=ASYNC; 0x58 gain_code bit 4 (FACT, cap_rest_regs_h.v gain_code_q[4]; CH2 = HYPOTHESIS) |
| out37 | F4 | PR26C | 5 | OUT | SRMODE=ASYNC; 0x58 gain_code bit 3 (FACT, cap_rest_regs_h.v gain_code_q[3]; CH2 = HYPOTHESIS) |
| out38 | G3 | PR29A | 5 | OUT | 1 in 64K single-channel mode (0x27 bit 2), else core flop x36y29_s0_q_0 (FACT, cap_rest_sample_mem_h.v out38_drive; role of the flop open); project function: ADC input switch, 0 while CH2 is on (board.adc_mux, docs/40) |
| out39 | J4 | PR41B | 6 | OUT | deep-memory 32K raster: channel 2 only (FACT, disp_glue_top_h.v x32_ch2_only); project function: ADC input switch, 0 while CH1 is on (board.adc_mux, docs/40) |
| out40 | K3 | PR41A | 6 | OUT | 0x2A atten_relay bit 0 (FACT, rf_atten_relay[0]); CH1 attenuator relay = HYPOTHESIS (bit order) |
| out41 | L3 | PR53C | 6 | OUT | SRMODE=ASYNC; 0x58 gain_code bit 1 registered (FACT, disp_glue_misc_regs_h.v gain_out[1]; CH1 = HYPOTHESIS, bit order) |
| out42 | L4 | PR56C | 6 | OUT | SRMODE=ASYNC; 0x58 gain_code bit 0 registered (FACT, disp_glue_misc_regs_h.v gain_out[0]; CH1 = HYPOTHESIS) |
| out43 | M3 | PR59D | 6 | OUT | SRMODE=ASYNC; 0x2E bw_limit bit 0 (FACT, rf_bw_limit[0]); CH1 bandwidth limit = HYPOTHESIS (bit order) |
| out44 | M4 | PR59C | 6 | OUT | SRMODE=ASYNC; 0x58 gain_code bit 2 registered (FACT, disp_glue_misc_regs_h.v gain_out[2]; CH1 = HYPOTHESIS) |
| out45 | N1 | PR59B | 6 | OUT | 0x29 coupling bit 0 (FACT, rf_coupling_0[0]; CH1 = HYPOTHESIS, bit order) |
| out46 | N5 | PT30C | 7 | OUT | SRMODE=ASYNC; from stock cap_misc x37y26_s2_q_1: PWM, high while counter b (0..29999, period 30000 = 4.17 kHz) is below register 0x50 (offset DAC ch1; cap_rest_pwm_h.v, FACT gates: not cleared at 1327, not 0x51) |
| out47 | P4 | PT33A | 7 | OUT | SRMODE=ASYNC; from stock cap_misc x37y26_s2_q_0: PWM, counter b (0..29999) below register 0x51 (offset DAC ch2; cap_rest_pwm_h.v, FACT gates) |

### unused (7)

| Net | Ball | Pad | Bank | Dir | Notes |
|---|---|---|---|---|---|
| - | R15 | PL56C | 1 | - | TO_DFFMODE=LATCH TO_REGSET=SET |
| - | T6 | PT22D | 7 | - | TO_DFFMODE=LATCH TO_REGSET=SET |
| - | L10 | PT9C | 8 | - | TO_DFFMODE=LATCH TO_REGSET=SET |
| - | M10 | PT9D | 8 | - | TO_DFFMODE=LATCH TO_REGSET=SET |
| - | N9 | PT12C | 8 | - | TO_DFFMODE=LATCH TO_REGSET=SET |
| - | P9 | PT12D | 8 | - | TO_DFFMODE=LATCH TO_REGSET=SET |
| - | P11 | PT9B | 8 | - | TO_DFFMODE=LATCH TO_REGSET=SET |

## Pull probe of the unused balls (experiment, removed)

An on-device experiment asked which of the user-IO balls that the stock configuration leaves without a setting the board
leaves floating. It ran as part of the unit image; its code is no longer in the tree.

- **Balls.** The 73 user-IO balls without a setting in the decoded stock configuration (no MODE). The dedicated JTAG and
  configuration balls (done, tms, tdo, tdi, tck, init_b, program_b) were left out.
- **Circuit.** Each ball was a chip input port, never driven (the image drives no pad that the stock design leaves
  undriven). Each level went through two synchroniser flip-flops into the unit test bank; a sticky bit per ball recorded
  every edge after power-up settled (2^24 clocks of the 125 MHz `ps` clock, 134 ms).
- **Two pull sets.** Even-indexed balls PULLUP and odd-indexed balls PULLDOWN in the first image, the two swapped in the
  second. A ball whose level follows both pulls floats; the same level in both sets means tied or driven. The pad IO
  standard was the one the stock decode gives its bank most often (bank 4 LVCMOS33, the others LVCMOS18). Ball P14
  (FPGA suspend) stayed PULLDOWN in both sets: a pull-up could suspend the FPGA, and the firmware then waits on
  register 0x49 for ever.
- **Reading.** At least 8 reads per ball and pull set. Any change of a read or any 'changed' bit classes the ball as
  active; otherwise the two sets decide between floating and tied. 'Follows the pull' only means that no source stronger
  than the weak pull was seen: a tri-stated MCU output reads the same, so it never means that a ball is safe to drive.
  Balls with a second purpose (P14, T12, T11, N11, the configuration data pins, the reference voltage and the analog
  channel balls) were expected tied on their straps; weak pulls on analog nodes were not judged.
- **Result.** No measured result of this experiment is recorded in the repository (not in docs/44 and not in the removed
  code). The experiment gives no statement about any ball, and none must be taken
  from this section.
