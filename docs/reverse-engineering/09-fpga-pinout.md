# 09 FPGA pinout and clocks (EG4X20BG256)

The board around the FPGA: ball and pad roles, pad settings, the clock input, the PLL chain and what each pin does on
the board. The board facts were found by studying the original device. The design's pin list is
`fpga/boards/hds307s/pins.py` (port names and directions), the balls are in the tables below, and the pad
electrical settings are in `pins.py` (`pad_table()`, docs/43). This document is the board fact sheet behind those
files: a pin is found here by the net name used in the design (`adc_d3`, `exmc_a19`, `out20`, ...). Statements
marked HYPOTHESIS are not measured on the board.
The balls and pads (T7, PT20B, ...) of every net are also in `fpga/boards/hds307s/pins.csv`, the pin table the chip build
reads; `fpga/boards/hds307s/pins.py` carries the net names and directions.

## Summary

| Item | Fact |
|---|---|
| Package | EG4X20BG256; 113 pads are used (65 outputs, 32 inputs, 16 bidirectional) and 7 more balls carry only a tri-state setting (unused) |
| Pad name to IO tile | `PL<y>` is at (0, y), `PR<y>` at (40, y), `PT<x>` at (x, 71), `PB<x>` at (x, 0); the letter A-D selects IOL0-3 |
| Pad settings | 96 pads LVCMOS18, 4 mA drive on outputs and bidir pads (see Pad settings); 17 converter pads LVCMOS33, 8 mA, fast slew |
| Clock input | T7 (pad PT20B, `gclkiot_4`), a 10 MHz oscillator (HYPOTHESIS: not measured, fixed by the PLL dividers and the 125 MSa/s rate); its loads are the reference of PLL3 and the reset generator (`clocks.py`) |
| PLLs | PLL3 from T7 (500 MHz VCO), PLL0 from the 125 MHz output C3 of PLL3 (1 GHz VCO) |
| MCU link | EXMC bus: 16 bidirectional data pads, 8 address inputs and the strobes NE0, NOE, NWE |

## Pad settings

The settings of every pad come from the pad table in `pins.py`. Five groups:

| Group | Pads | IO standard | Drive | Slew | Pull | Pad register |
|---|---|---|---|---|---|---|
| Converter | `adc_clk0`, `adc_clk1`, `dac_clk`, `dac_d0`..`dac_d13` (17) | LVCMOS33 | 8 mA | fast | none | DDR output (clocks) or plain output; asynchronous-reset mode |
| ADC data | `adc_d0`..`adc_d15` (16) | LVCMOS18 | - | not set | pull-up | DDR input registers; asynchronous-reset mode |
| Other outputs | LCD bus, control outputs (48) | LVCMOS18 | 4 mA | not set (HYPOTHESIS: bits clear = slowest edge, not measured) | none | none |
| Inputs | EXMC address and strobes, config pins, `clk_in` (16) | LVCMOS18 | - | not set | pull-up | none |
| EXMC data | `exmc_d0`..`exmc_d15` (16) | LVCMOS18 | 4 mA | not set | pull-up | none |

The pull-up on the inputs and on the bus keeps the active-low EXMC strobes high (no access) while the MCU has not yet
initialised its bus (reset, bootloader, debugger halt). The pad bits of the 96 LVCMOS18 pads are identical to those of
LVCMOS33 with 8 mA drive and slow slew: the bits do not tell the standard apart. The 17 converter pads are coded
LVCMOS33 and two of them (`dac_d0`, `dac_d1`) sit in bank 3, next to EXMC pads, so bank 3 must be at 3.3 V; the other banks
are most likely at 3.3 V as well (HYPOTHESIS: the supply voltage of the banks is not measured, and the standard name
LVCMOS18 for the other pads is only the name `pins.py` gives the bit pattern).

## Pin groups

| Group | Pins | What they connect |
|---|---|---|
| ADC data | 16 inputs, banks 5 and 6 (right edge) | the two 8-bit channels of the ADC; DDR input registers (both clock edges) |
| ADC clock | F1, H3 (bank 5) | clock outputs to the ADC, DDR output registers |
| DAC data | 14 outputs, banks 3 and 4 | the 14-bit DAC |
| DAC clock | E7 (bank 4) | DAC clock, DDR output register |
| EXMC | 16 bidirectional data pads, 8 address inputs, NE0, NOE, NWE | the MCU bus |
| Config | R11 `cclk`, P10 `din`, T10 `csi_b`, T3 `cso_b` | configuration pins, inputs without any load after boot |
| Clock input | T7 | the oscillator, feeds the PLL3 reference only |
| LCD | N16 pixel clock, 20 data and sync pads | the display; the MCU has no LCD bus, the FPGA drives the panel from a frame buffer it receives |
| Control outputs | 27 | relays, gain and offset, backlight, buzzer, generator control |

## Clocks

The EG4X20 has four PLLs (PLL0..PLL3) and global clock nets (GCLK). The design uses PLL3 and PLL0.

### Global clock sources

| Mux tile | Inputs selected |
|---|---|
| top premux (x19y71) | `GCLKIOT_4` = pad T7 as a global clock; 2 fabric clocks (`PIBCLK0/1`) |
| left premux (x0y37) | left PLL outputs `PLL0CLK0/1/2` |
| right premux (x40y37) | right PLL outputs `PLL1CLK0/1`, 3 fabric clocks |
| bottom premux (x19y0) | `PLL0CLK2/3/4`, 2 fabric clocks |
| centre muxes (x16 y18/19/54/55) | 16 spine clocks (`HPSPX0`..`15`) |

The side-local names `PLL0` / `PLL1` of these tiles are not the physical PLL numbers: the bottom premux uses an output 4,
and only PLL3 has output C4 enabled, so the bottom `PLL0` is PLL3 (HYPOTHESIS).

### Clock chain

| Net | Path |
|---|---|
| PLL3 reference | pad T7, `gclkiot_4`, top premux, global clock 1, `clk0` mux at (40,0), PLL3 `refclk` |
| PLL3 feedback | PLL3 C0, right premux, global clock 9, `clk1` mux at (40,0), PLL3 `fbclk` |
| PLL0 reference | PLL3 C3, bottom premux, global clock 14, `clk0` mux at (0,0), PLL0 `refclk` |
| PLL0 feedback | PLL0 C0, left premux, `VTK0`, global clock 8, `clk1` mux at (0,0), PLL0 `fbclk` |
| PLL0 phase shift | `psclk` = PLL3 C3, `psstep` / `psdown` from flip-flops, `reset` from a LUT |

Both PLLs use external feedback through the clock tree from their own output C0 (`FEEDBK_PATH = "CLKC0_EXT"`), so
output C0 runs at the reference frequency and the VCO at the C0 divider times that. PLL0 runs from a PLL3 output. The
global clock buffers and the nets they carry are listed in `fpga/boards/hds307s/clock_params.py` (`GCLKS`).

### PLL settings

The dividers (`PLL3_PARAMS`, `PLL0_PARAMS` in `clock_params.py`) follow from the clocks the design needs: a 125 MHz
core, capture, DAC and ADC clock from the 10 MHz oscillator, and a 6.49 MHz pixel clock. `REFCLK_DIV` and `FBCLK_DIV`
are 1 on both PLLs.

| | PLL3 (x40y0) | PLL0 (x0y0) |
|---|---|---|
| Reference | pad T7, 10 MHz | PLL3 C3, 125 MHz |
| VCO | 500 MHz (C0 divider 50) | 1 GHz (C0 divider 8) |
| C0 | 10 MHz, its own feedback | 125 MHz, its own feedback |
| C1 | off | 125 MHz: capture, generator and DAC clock (the `core` domain), moved in phase steps |
| C2 | 6.49 MHz (divider 77, coarse phase 18): LCD pixel clock to the pad `lcd_pclk` | off |
| C3 | 125 MHz (divider 4): PLL0 reference, phase-stepper clock and ADC clock pads (the `ps` domain) | off |
| C4 | 6.49 MHz (divider 77): pixel clock of the LCD registers (the `lcd` domain) | off |
| Dynamic phase shift | off | on, stepped by logic (`DPHASE_SOURCE = ENABLE`): the capture phase calibration |

The 125 MHz of C3 is 12.5 times the oscillator. C2 has the coarse phase value 18 of 77 (a quarter period if the field counts VCO cycles, HYPOTHESIS). One phase step of PLL0 moves its C1
edge by one eighth of the 1 GHz VCO period.

## Bank summary

| Bank | Side | Used | Content |
|---|---|---|---|
| 1 | left, upper | 20 | LCD data and pixel clock, serial bus, buzzer, auxiliary switch |
| 2 | left, lower | 22 | EXMC data part, EXMC address and strobes, LCD data, backlight, serial frame |
| 3 | bottom, left | 15 | EXMC data part, EXMC address, 2 DAC data lines |
| 4 | bottom, right | 16 | DAC data and clock, generator control |
| 5 | right, lower | 20 | ADC data (10), ADC clocks, front-end control |
| 6 | right, upper | 13 | ADC data (6), front-end control |
| 7 | top, right | 4 | clock input T7, config `cso_b`, 2 offset PWM outputs |
| 8 | top, left | 3 | config pins (unused after boot) |

(Side names follow the die coordinates; the orientation on the board is not known.)

## All used pins

### clock input (1)

| Net | Ball | Pad | Bank | Dir | Role |
|---|---|---|---|---|---|
| clk_in | T7 | PT20B | 7 | in | 10 MHz oscillator, PLL3 reference |

### ADC data (16)

| Net | Ball | Pad | Bank | Dir | Role |
|---|---|---|---|---|---|
| adc_d0 | A2 | PR11D | 5 | in | ADC data bit 0, DDR input |
| adc_d1 | A3 | PR2B | 5 | in | ADC data bit 1, DDR input |
| adc_d2 | B1 | PR17D | 5 | in | ADC data bit 2, DDR input |
| adc_d3 | B2 | PR11C | 5 | in | ADC data bit 3, DDR input |
| adc_d4 | C1 | PR17C | 5 | in | ADC data bit 4, DDR input |
| adc_d5 | C2 | PR14D | 5 | in | ADC data bit 5, DDR input |
| adc_d6 | D1 | PR20B | 5 | in | ADC data bit 6, DDR input |
| adc_d7 | E1 | PR23B | 5 | in | ADC data bit 7, DDR input |
| adc_d8 | H1 | PR32D | 5 | in | ADC data bit 8, DDR input |
| adc_d9 | H2 | PR32C | 5 | in | ADC data bit 9, DDR input |
| adc_d10 | J1 | PR44D | 6 | in | ADC data bit 10, DDR input |
| adc_d11 | J3 | PR44C | 6 | in | ADC data bit 11, DDR input |
| adc_d12 | K1 | PR47D | 6 | in | ADC data bit 12, DDR input |
| adc_d13 | K2 | PR47C | 6 | in | ADC data bit 13, DDR input |
| adc_d14 | L1 | PR53D | 6 | in | ADC data bit 14, DDR input |
| adc_d15 | M2 | PR53A | 6 | in | ADC data bit 15, DDR input |

### ADC clock (2)

| Net | Ball | Pad | Bank | Dir | Role |
|---|---|---|---|---|---|
| adc_clk0 | F1 | PR35D | 5 | out | ADC clock 0, DDR output on the 125 MHz `ps` clock; `adc_clk0` has a logic-controlled polarity (docs/40) |
| adc_clk1 | H3 | PR35B | 5 | out | ADC clock 1, DDR output on the 125 MHz `ps` clock; `adc_clk0` has a logic-controlled polarity (docs/40) |

### DAC data (14)

| Net | Ball | Pad | Bank | Dir | Role |
|---|---|---|---|---|---|
| dac_d0 | A10 | PB14D | 3 | out | DAC data bit 0 (the order of the code bits on the pads is in `fpga/scope/verify/chip/tb_chip.v`) |
| dac_d1 | B10 | PB14C | 3 | out | DAC data bit 1 (the order of the code bits on the pads is in `fpga/scope/verify/chip/tb_chip.v`) |
| dac_d2 | A4 | PB36D | 4 | out | DAC data bit 2 (the order of the code bits on the pads is in `fpga/scope/verify/chip/tb_chip.v`) |
| dac_d3 | A5 | PB33D | 4 | out | DAC data bit 3 (the order of the code bits on the pads is in `fpga/scope/verify/chip/tb_chip.v`) |
| dac_d4 | A6 | PB30B | 4 | out | DAC data bit 4 (the order of the code bits on the pads is in `fpga/scope/verify/chip/tb_chip.v`) |
| dac_d5 | A7 | PB22D | 4 | out | DAC data bit 5 (the order of the code bits on the pads is in `fpga/scope/verify/chip/tb_chip.v`) |
| dac_d6 | A8 | PB20D | 4 | out | DAC data bit 6 (the order of the code bits on the pads is in `fpga/scope/verify/chip/tb_chip.v`) |
| dac_d7 | A9 | PB17B | 4 | out | DAC data bit 7 (the order of the code bits on the pads is in `fpga/scope/verify/chip/tb_chip.v`) |
| dac_d8 | B5 | PB33C | 4 | out | DAC data bit 8 (the order of the code bits on the pads is in `fpga/scope/verify/chip/tb_chip.v`) |
| dac_d9 | B6 | PB30A | 4 | out | DAC data bit 9 (the order of the code bits on the pads is in `fpga/scope/verify/chip/tb_chip.v`) |
| dac_d10 | B8 | PB20C | 4 | out | DAC data bit 10 (the order of the code bits on the pads is in `fpga/scope/verify/chip/tb_chip.v`) |
| dac_d11 | C4 | PB36C | 4 | out | DAC data bit 11 (the order of the code bits on the pads is in `fpga/scope/verify/chip/tb_chip.v`) |
| dac_d12 | C7 | PB22C | 4 | out | DAC data bit 12 (the order of the code bits on the pads is in `fpga/scope/verify/chip/tb_chip.v`) |
| dac_d13 | C9 | PB17A | 4 | out | DAC data bit 13 (the order of the code bits on the pads is in `fpga/scope/verify/chip/tb_chip.v`) |

### DAC clock (1)

| Net | Ball | Pad | Bank | Dir | Role |
|---|---|---|---|---|---|
| dac_clk | E7 | PB17C | 4 | out | DAC clock, DDR output on the 125 MHz `core` clock |

### EXMC data (16)

| Net | Ball | Pad | Bank | Dir | Role |
|---|---|---|---|---|---|
| exmc_d0 | C15 | PL8C | 2 | bidir | MCU data bit 0 |
| exmc_d1 | C16 | PL8D | 2 | bidir | MCU data bit 1 |
| exmc_d2 | E16 | PL14D | 2 | bidir | MCU data bit 2 |
| exmc_d3 | F15 | PL20A | 2 | bidir | MCU data bit 3 |
| exmc_d4 | C11 | PB12A | 3 | bidir | MCU data bit 4 |
| exmc_d5 | A11 | PB12B | 3 | bidir | MCU data bit 5 |
| exmc_d6 | B12 | PB9C | 3 | bidir | MCU data bit 6 |
| exmc_d7 | A12 | PB9D | 3 | bidir | MCU data bit 7 |
| exmc_d8 | C13 | PB4C | 3 | bidir | MCU data bit 8 |
| exmc_d9 | A13 | PB4D | 3 | bidir | MCU data bit 9 |
| exmc_d10 | B14 | PB1C | 3 | bidir | MCU data bit 10 |
| exmc_d11 | C10 | PB14B | 3 | bidir | MCU data bit 11 |
| exmc_d12 | E10 | PB14A | 3 | bidir | MCU data bit 12 |
| exmc_d13 | B15 | PL5C | 2 | bidir | MCU data **bit 14** (pads 13 and 14 are swapped against the MCU bus) |
| exmc_d14 | A14 | PB1D | 3 | bidir | MCU data **bit 13** (see `exmc_d13`) |
| exmc_d15 | B16 | PL5D | 2 | bidir | MCU data bit 15 |

### EXMC address and strobes (11)

| Net | Ball | Pad | Bank | Dir | Role |
|---|---|---|---|---|---|
| exmc_a16 | E11 | PB6B | 3 | in | EXMC address line 16 |
| exmc_a17 | D11 | PB6C | 3 | in | EXMC address line 17 |
| exmc_a18 | D12 | PB6D | 3 | in | EXMC address line 18 |
| exmc_a19 | G14 | PL26C | 2 | in | EXMC address line 19 |
| exmc_a20 | F14 | PL20D | 2 | in | EXMC address line 20 |
| exmc_a21 | F13 | PL20C | 2 | in | EXMC address line 21 |
| exmc_a22 | E13 | PL11A | 2 | in | EXMC address line 22 |
| exmc_a23 | H13 | PL29C | 2 | in | EXMC address line 23 |
| exmc_ne0 | D14 | PL11C | 2 | in | chip select NE0, active low |
| exmc_noe | E15 | PL14C | 2 | in | output enable NOE, active low (read) |
| exmc_nwe | D16 | PL11D | 2 | in | write enable NWE, active low; also the clock of the reload trigger |

### Configuration pins (4)

| Net | Ball | Pad | Bank | Dir | Role |
|---|---|---|---|---|---|
| cfg_cclk | R11 | PT12A | 8 | in | configuration pin (cclk), no load: left as an input after the FPGA has booted |
| cfg_csi_b | T10 | PT14D | 8 | in | configuration pin (csi_b), no load: left as an input after the FPGA has booted |
| cfg_cso_b | T3 | PT33D | 7 | in | configuration pin (cso_b), no load: left as an input after the FPGA has booted |
| cfg_din | P10 | PT14C | 8 | in | configuration pin (din), no load: left as an input after the FPGA has booted |

### LCD (21)

| Net | Ball | Pad | Bank | Dir | Role |
|---|---|---|---|---|---|
| lcd_0 | J16 | PL41D | 1 | out | green bit 3 of the RGB565 pixel, registered on the pixel clock |
| lcd_1 | K15 | PL44C | 1 | out | red bit 0 of the RGB565 pixel, registered on the pixel clock |
| lcd_2 | K16 | PL44D | 1 | out | green bit 5 of the RGB565 pixel, registered on the pixel clock |
| lcd_3 | L12 | PL47C | 1 | out | blue bit 0 of the RGB565 pixel, registered on the pixel clock |
| lcd_4 | L13 | PL47D | 1 | out | blue bit 1 of the RGB565 pixel, registered on the pixel clock |
| lcd_5 | L14 | PL44A | 1 | out | red bit 3 of the RGB565 pixel, registered on the pixel clock |
| lcd_6 | L16 | PL44B | 1 | out | red bit 1 of the RGB565 pixel, registered on the pixel clock |
| lcd_7 | M13 | PL50C | 1 | out | blue bit 3 of the RGB565 pixel, registered on the pixel clock |
| lcd_8 | M14 | PL50D | 1 | out | blue bit 2 of the RGB565 pixel, registered on the pixel clock |
| lcd_9 | M15 | PL47A | 1 | out | red bit 4 of the RGB565 pixel, registered on the pixel clock |
| lcd_10 | M16 | PL47B | 1 | out | red bit 2 of the RGB565 pixel, registered on the pixel clock |
| lcd_11 | N14 | PL50A | 1 | out | VSYNC, active high, registered on the pixel clock |
| lcd_12 | P16 | PL53D | 1 | out | HSYNC, active high, registered on the pixel clock |
| lcd_13 | R14 | PL56A | 1 | out | DE, registered on the pixel clock |
| lcd_14 | G16 | PL26D | 2 | out | blue bit 4 of the RGB565 pixel, registered on the pixel clock |
| lcd_15 | H14 | PL29D | 2 | out | green bit 0 of the RGB565 pixel, registered on the pixel clock |
| lcd_16 | H15 | PL32C | 2 | out | green bit 2 of the RGB565 pixel, registered on the pixel clock |
| lcd_17 | H16 | PL32D | 2 | out | green bit 1 of the RGB565 pixel, registered on the pixel clock |
| lcd_18 | J12 | PL35D | 2 | out | LCD-on pin: low for 1000 pixel clocks after every image load (`LCD_ON_DELAY` in `fpga/boards/hds307s/lcd_timing.py`), then high; which pin of the controller: UNKNOWN |
| lcd_19 | K14 | PL35B | 2 | out | green bit 4 of the RGB565 pixel, registered on the pixel clock |
| lcd_pclk | N16 | PL50B | 1 | out | pixel clock, driven directly by PLL3 output C2 |

The LCD pad order is the one used by `LCD_RGB` and the sync constants in `fpga/boards/hds307s/board_pins.py`: bits 0..4 blue, 5..10 green,
11..15 red of the RGB565 pixel, then HSYNC, VSYNC and DE. All data pads are registered on the pixel clock.

### Control outputs (27)

| Net | Ball | Pad | Bank | Dir | Role |
|---|---|---|---|---|---|
| out0 | J14 | PL41C | 1 | out | display setup bus, clock (row 0xFC `display_word`, docs/40); 1 at rest |
| out2 | K12 | PL41A | 1 | out | display setup bus, data; 1 at rest |
| out16 | R12 | PL59A | 1 | out | buzzer: 2 kHz square (50 %) while the buzzer bit is set |
| out18 | T13 | PL59D | 1 | out | auxiliary switch bit 0: the DMM auxiliary power bit, passed only while a 54 kHz gate (1204 of 2315 core clocks) is high |
| out19 | T14 | PL59C | 1 | out | auxiliary switch bit 1: the DMM auxiliary pattern bit |
| out20 | F16 | PL20B | 2 | out | LCD backlight, PWM at 10.4 kHz |
| out26 | J13 | PL35A | 2 | out | display setup bus, select: low during a frame, 1 at rest |
| out28 | C5 | PB30D | 4 | out | generator band select, PWM 10 kHz (`gen_band_word`) |
| out29 | D5 | PB30C | 4 | out | generator band select, PWM 10 kHz (`gen_band_ref`) |
| out30 | E6 | PB28D | 4 | out | generator output relay, 1 = generator disconnected (`gen_off`) |
| out31 | B3 | PR2A | 5 | out | coupling bit 1 (CH2; the other coupling pin, CH1 is measured) |
| out32 | C3 | PR14C | 5 | out | attenuator relay, CH2 (HYPOTHESIS, bit order) |
| out33 | D3 | PR20A | 5 | out | bandwidth limit, CH2 (HYPOTHESIS, bit order) |
| out34 | E3 | PR23D | 5 | out | gain code bit 5 (CH2 bit 2; HYPOTHESIS, bit order) |
| out35 | E4 | PR23C | 5 | out | free-running 1 kHz square; role open |
| out36 | F3 | PR26D | 5 | out | gain code bit 4 (CH2 bit 1; HYPOTHESIS, bit order) |
| out37 | F4 | PR26C | 5 | out | gain code bit 3 (CH2 bit 0; HYPOTHESIS, bit order) |
| out38 | G3 | PR29A | 5 | out | ADC input switch, 0 while CH2 is on (docs/40) |
| out39 | J4 | PR41B | 6 | out | ADC input switch, 0 while CH1 is on (docs/40) |
| out40 | K3 | PR41A | 6 | out | attenuator relay, CH1 (HYPOTHESIS, bit order) |
| out41 | L3 | PR53C | 6 | out | gain code bit 1 (CH1; HYPOTHESIS, bit order) |
| out42 | L4 | PR56C | 6 | out | gain code bit 0 (CH1; HYPOTHESIS, bit order) |
| out43 | M3 | PR59D | 6 | out | bandwidth limit, CH1 (HYPOTHESIS, bit order) |
| out44 | M4 | PR59C | 6 | out | gain code bit 2 (CH1; HYPOTHESIS, bit order) |
| out45 | N1 | PR59B | 6 | out | coupling bit 0 (CH1; measured on the unit: AC on CH1 centres the CH1 trace) |
| out46 | N5 | PT30C | 7 | out | channel 1 offset DAC, PWM 4.17 kHz (period 30000 core clocks, high while the counter is below `offset_ch1`) |
| out47 | P4 | PT33A | 7 | out | channel 2 offset DAC, PWM 4.17 kHz (same period, `offset_ch2`) |

Front-end bits are numbered with bit 0 = CH1 and bit 1 = CH2 in a two-channel field; the gain code has 3 bits per
channel (CH1 bits 2:0, CH2 bits 5:3). Of these pins only the coupling of CH1 was checked on the board
(HYPOTHESIS: the bit order of the others). `out0`, `out2` and `out26` are the display setup bus: clock, data (16-bit
frames, MSB first) and select. A write to row 0xFC sends one frame to the display controller; the firmware does it at each start and image load (docs/40,
section Display setup bus). That the lines lead to the display is measured on one scope, display type 1.

### Unused balls (7)

These balls carry a tri-state setting but no signal of the design.

| Ball | Pad | Bank |
|---|---|---|
| R15 | PL56C | 1 |
| T6 | PT22D | 7 |
| L10 | PT9C | 8 |
| M10 | PT9D | 8 |
| N9 | PT12C | 8 |
| P9 | PT12D | 8 |
| P11 | PT9B | 8 |
