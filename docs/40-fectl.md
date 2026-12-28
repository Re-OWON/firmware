# 40 - Front-end control + board outputs

Specifies the front-end control and board outputs: relay / gain pins, ADC input switch, offset DAC PWMs, backlight,
buzzer, auxiliary outputs and the idle pins of the serial settings bus (ser2).

- **Code:** `fpga/hds307s/fectl.py`, clock domain `core` (every output is registered in it).
- **Verification:** `fpga/verify/fectl/verify.sh`.
- **Behaviour it is modelled on:** the original firmware's channel / vertical / front-end settings and the pin behaviour of the
  original design's control blocks (pin table of docs/09; `outN` below are the pin names of that table).
- **Rows** (docs/46 §4 names, addresses there): `ch_enable`, `fe_ch1`, `fe_ch2`, `offset_ch1`, `offset_ch2`, `dmm_aux`,
  `buzzer`, `backlight`. The settings of the block are the struct `FectlSettings`. Rows read by other blocks only (the
  trigger's `ch_enable` use, compose's `progress`) have no pin here.

## 1. Contract
| Item | Behaviour | Rows |
|---|---|---|
| relays + gain | pins = register bits, registered once: coupling = bit 0 of each channel's `fe_chN` (the row field is 2 bits wide), attenuator, bandwidth limit and gain (3 bits per channel, CH1 = the low bits of the 6-bit pin) from `fe_chN`; aux switch bit 1 = `dmm_aux` pattern. Which relay belongs to which channel: HYPOTHESIS except coupling, measured on CH1 (docs/09) | `fe_ch1`, `fe_ch2`, `dmm_aux` |
| ADC input switch | `ch_enable` (bit 0 CH1, bit 1 CH2): out38 = 0 while CH2 is on, out39 = 0 while CH1 is on; the clock polarity of the first ADC (`adc_clk0_inv`) is inverted unless both channels are on (synchronised into the ADC pad clock, `pads.py`). With both pins 0 the second ADC samples CH2 in the 250 MSa/s merge. The firmware writes `ch_enable` = 1 for CH1 only; the value 0 (pins 1 / 1) is HYPOTHESIS: its effect on the board is not traced | `ch_enable` |
| offset DACs | one PWM per channel, period 30000 core clocks (4.17 kHz), high while the counter is below `offset_ch1` / `offset_ch2` (0 = always low, >= 30000 = always high) | `offset_ch1`, `offset_ch2` |
| backlight | PWM, period 1001 ticks (10.4 kHz; a tick = 12 core clocks = 96 ns), high while the counter (0 .. 1000) is below `backlight`: 0 off, >= 1001 always on (the firmware writes at most 1000) | `backlight` |
| buzzer | `buzzer` bit 0 = tone: period 5208 ticks, high the first 2604 (2000.1 Hz) | `buzzer` |
| out35 | free 1 kHz square: toggles at tone counter 0 of 0 .. 5207 (the tone counter runs free), power-up 0; its role is open (HYPOTHESIS) | - |
| aux gate | out18 = `dmm_aux` power bit only while a free core counter 0 .. 2314 is below 1204 (54 kHz, 52 %); out19 = the pattern bit, static | `dmm_aux` |
| ser2 pins | idle: clock = data = latch = 1 (out0 / out2 / out26), constants of the pad layer (`pads.py` `HIGH_PINS`), no port of this block. No interface v3 row sends a frame. In the original FPGA image the pins send each 16-bit word written to register 0xFC or 0xFD; the original firmware writes 48 words at every start (0x0803F250). Format and all 47 registers fit the LCD driver Sitronix ST7272A (HYPOTHESIS: the three lines lead to the display; not followed on the board). Register 0xFE does not reach these pins: it sets the ADC of other models | - |

## 2. New inside
- One 15-bit PWM counter for the two offset PWMs, two compares on carry chains (counter - register, sign bit), pins registered.
- The slow outputs count ticks of 12 core clocks (10.417 MHz); the tone and out35 share one counter; the backlight has its own.
- The settings registers of the facade have no reset except those that would act before the first write: `buzzer`, `backlight` and `dmm_aux` among them (docs/41 §2); the counters and pins power up at 0.
- Interface `Board` (`iface.py`): coupling / atten / bw_limit 2 bits, gain 6, aux_sw 2, ofs_pwm 2, backlight, buzzer, adc_mux 2,
  adc_clk0_inv, toggle_1k.

## 3. Not here
out28 / out29 / out30 are the generator's (docs/42). Pad order and pad power-up values are the top's (docs/43).

## 4. Verification: `fpga/verify/fectl/verify.sh`
Testbench on the emitted block: static pins (two setting sets), offset PWM duty over one period (1000, 29999, 0), backlight
duty (300, 1200 -> always on, 0), buzzer duty (off, on = 2604 of 5208 ticks), aux gate (1204 of 2315 core clocks). The ser2
pins belong to the chip testbench. Damage: PWM period end 29999 -> 29998 must FAIL.

## 5. Known risks
- The channel order of the attenuator, bandwidth and gain pins is HYPOTHESIS (coupling is measured on CH1): a swapped channel shows as a wrong amplitude once the two channels have different ranges. The unit rows of `fe_unit` (107/107) set
  the same range, coupling and position on both channels in every take (only the display on / off differs), so they do not tell the two channels' relays apart; the pad map
  (docs/43) is the single place to fix it.
- ser2 frames: if a unit shows a display fault that the original boot does not, a row and the frame logic
  (git history of `fectl.py`) come back.
