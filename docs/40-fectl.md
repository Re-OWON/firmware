# 40 - Front-end control + board outputs

Specifies the front-end control and board outputs: relay / gain pins, ADC input switch, offset DAC PWMs, backlight,
buzzer, auxiliary outputs and the idle serial front-end pins (ser2).

- **Code:** `fpga/hds307s/fectl.py`.
- **Verification:** `fpga/verify/fectl/verify.sh`.
- **Stock behaviour it is modelled on:** the stock channel / vertical / front-end registers and other GPIO (stock firmware
  writers) and the stock simulation (0xFC/0xFD one register); RTL-IF only for pin-visible values the others leave open: the
  ctrl_out table of docs/09 (from the recovered RTL of the 10 MHz serial block, the PWM block and the LCD control block).
- MCU registers (docs/46 §4): window 0xA0-0xAF (ch_enable 0xA0, fe_ch1 0xA1, fe_ch2 0xA2, offset_ch1 0xA3, offset_ch2
  0xA4, dmm_aux 0xA5, buzzer 0xA6) and backlight 0xAD. The tables below give the v3 names; the stock word addresses the
  sources quote are history (docs/31).

## 1. Contract
| Item | Behaviour | Registers | Src |
|---|---|---|---|
| relays + gain | pins = register bits, registered once: coupling = bit 0 of each channel's fe_chN, attenuator, bandwidth limit and gain (3 bits per channel) from fe_chN, aux switch bit 0 / bit 1 = dmm_aux power / pattern; CH1 = low pin bit | fe_ch1, fe_ch2, dmm_aux | stock firmware (bits per channel); pin per bit RTL-IF docs/09; CH order HYPOTHESIS (docs/09) |
| ADC input switch | ch_enable (bit 0 CH1, bit 1 CH2): out38 = 0 while CH2 on, out39 = 0 while CH1 on; adc_clk0 DDR data inverted vs adc_clk1 unless both on (synchronised into the ADC pad clock, pads.py). The stock 0x27 bit 2 (64K single-channel mode) has no register bit; the firmware writes ch_enable = 1 for CH1 only | ch_enable | stock simulation (what 0x27 does on the ADC side, 0x27 = 3/1/2/7) + unit (pins 0: the second ADC samples CH2 in the 250 MSa/s merge); other values HYPOTHESIS |
| offset DACs | PWM per channel, period 30000 core clocks (4.17 kHz), high while counter < offset_ch1 / offset_ch2 | offset_ch1, offset_ch2 | stock firmware (values); PWM RTL-IF docs/09 out46/47 |
| backlight | PWM, period 1001 ticks (10.4 kHz; a tick = 12 core clocks = 96 ns), high while backlight > counter (0 off, >= 1000 on) | 0xAD | stock firmware (min(1000, ...)) docs/09 out20; period RTL-IF |
| buzzer | buzzer bit 0 = tone: period 5208 ticks, high the first 2604 (2000.1 Hz) | buzzer | RTL-IF docs/09 out16 |
| out35 | free 1 kHz square: toggles at tone counter 0 of 0..5207 (shared with the tone counter), power-up 0 | - | RTL-IF docs/09 out35; role HYPOTHESIS |
| aux gate | out18 = dmm_aux bit 0 only while a free core counter 0..2314 is < 1204 (54 kHz, 52 %); out19 = bit 1 static | dmm_aux | RTL-IF docs/09 out18 |
| ser2 pins | idle: clock = data = latch = 1 (out0 / out2 / out26). No interface v3 row sends a frame (the stock firmware sent 0xFC/0xFD frames (reg << 8) \| val at boot only, HYPOTHESIS panel init; the step-8 firmware sends none); stock frame format for a later row: latch low while shifting, 16 bits MSB first in slot order b15 b13 b14 b12..b0, data changes on the falling clock edge, 312.5 kHz | - | stock idle levels RTL-IF docs/09 out0/2/26; frame logic removed with the stock map |
| no pin | 0x7F/0xAE (settle, read by the trigger), 0xA6 (progress, read by compose), 0xF9/0xFA (stock display only), 0xFE (the stock FPGA has no decode) | | owner rows only |

## 2. New inside
- core: one 15-bit PWM counter, two compares on carry chains (counter - register, sign bit), pins registered.
- ser2: pins driven constant 1 (idle); no frame logic, no write-stream input.
- Everything runs in `core`; the slow outputs count ticks of 12 core clocks (10.417 MHz), the tone and the out35 toggle
  share one counter.
- Interfaces: `Board` (iface.py: coupling/atten/bw_limit 2, gain 6, aux_sw 2, ofs_pwm 2, backlight, buzzer, adc_mux 2,
  adc_clk0_inv; the progress bar is compose's); `FeSerial` ser pins (idle).

## 3. Not here
Every stock output has an owner: out35 / out18 gate here (§1), out38/out39 = the ADC input switch (§1), out28/29
+ out30 = generator (docs/42). Pad order + pad power-up values = top (docs/43).

## 4. Verification: `fpga/verify/fectl/verify.sh`
Testbench on the emitted block: static pins (two setting sets), offset PWM duty over one period (1000, 29999, 0),
backlight duty (300, 1200 -> 1001, 0), buzzer duty (off, on = 2604 of 5208 ticks), ser2 pins 1 at every clock of the run.
Damage: PWM period end 29999 -> 29998 must FAIL.

## 5. Known risks
- The CH bit order of the relay pins is HYPOTHESIS: a swapped channel shows as wrong coupling on the unit; the pad map
  (docs/43) is the single place to fix it.
- ser2 frames: the stock firmware sent them at boot only (HYPOTHESIS panel init). If a unit shows a display or
  front-end fault that a stock boot does not, a v3 row + the frame logic (git history of fectl.py) come back.
