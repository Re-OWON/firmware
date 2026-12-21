# 40 - Front-end control + board outputs

Specifies the front-end control and board outputs: relay / gain pins, ADC input switch, offset DAC PWMs, backlight,
buzzer, auxiliary outputs and the idle serial front-end pins (ser2).

- **Code:** `fpga/hds307s/fectl.py`.
- **Verification:** `fpga/verify/fectl/verify.sh`.
- **Stock behaviour it is modelled on:** ../docs/10 "Channels, vertical, front end" + "Other GPIO" (stock firmware
  writers), ../docs/14 (0xFC/0xFD one register); RTL-IF only for pin-visible values the others leave open: the
  ctrl_out table of docs/09 (from `../fpga/rtl/human/cap_rest_c10m_h.v`, `cap_rest_pwm_h.v`, `disp_lcd_ctl_h.v`).
- MCU registers: docs/46 §4 window 0x40-0x4F (ch_enable, fe_ch1/2, offset_ch1/2, dmm_aux, buzzer) and 0xAD backlight.
  Register numbers below are stock word addresses (docs/31).

## 1. Contract
| Item | Behaviour | Registers | Src |
|---|---|---|---|
| relays + gain | pins = register bits, registered once: coupling {0x29 b2, b0}, attenuator 0x2A[1:0], bandwidth 0x2E[1:0], gain 0x58[5:0], aux switch 0xAA[1:0]; bit 0 / bits 2:0 = CH1 | 0x29, 0x2A, 0x2E, 0x58, 0xAA | stock firmware (bits per channel); pin per bit RTL-IF docs/09; CH order HYPOTHESIS (docs/09) |
| ADC input switch | 0x27 (read, owner front end): out38 = 0 while CH2 on, out39 = 0 while CH1 on, 0x27 bit 2 (64K single-channel mode) = CH1-only values; adc_clk0 DDR data inverted vs adc_clk1 unless both on (synchronised into clk_adc125, top) | 0x27 | stock simulation (../docs/14 'What 0x27 does on the ADC side', 0x27 = 3/1/2/7) + unit (pins 0: the second ADC samples CH2 in the 250 MSa/s merge); other values HYPOTHESIS |
| offset DACs | PWM per channel, period 30000 core clocks (4.17 kHz), high while counter < 0x50 / 0x51 | 0x50, 0x51 | stock firmware (values); PWM RTL-IF docs/09 out46/47 |
| backlight | PWM, period 1001 fe clocks (~10 kHz), high while 0xAD > counter (0 off, >= 1000 on) | 0xAD | stock firmware (min(1000, ...)) docs/09 out20; period RTL-IF |
| buzzer | 0xAB bit 0 = tone: 5000 fe clocks period, high the first 2500 (2 kHz) | 0xAB | RTL-IF docs/09 out16 |
| out35 | free 1 kHz square: toggles at fe counter 0 of 0..4999 (shared with the tone counter), power-up 0 | - | RTL-IF docs/09 out35; role HYPOTHESIS |
| aux gate | out18 = 0xAA bit 0 only while a free core counter 0..2314 is < 1204 (54 kHz, 52 %); out19 = bit 1 static | 0xAA | RTL-IF docs/09 out18 |
| ser2 pins | idle: clock = data = latch = 1 (out0 / out2 / out26). No interface v3 row sends a frame (the stock firmware sent 0xFC/0xFD frames (reg << 8) \| val at boot only, HYPOTHESIS panel init; the step-8 firmware sends none); stock frame format for a later row: latch low while shifting, 16 bits MSB first in slot order b15 b13 b14 b12..b0, data changes on the falling clock edge, 312.5 kHz | - | stock idle levels RTL-IF docs/09 out0/2/26; frame logic removed with the stock map (UT-D14 D20) |
| no pin | 0x7F/0xAE (settle, read by the trigger), 0xA6 (progress, read by compose), 0xF9/0xFA (stock display only), 0xFE (the stock FPGA has no decode) | | owner rows only |

## 2. New inside
- core: one 15-bit PWM counter, two compares on carry chains (counter - register, sign bit), pins registered.
- ser2: pins driven constant 1 (idle); no frame logic, no write-stream input.
- buzzer / backlight settings by the toggle hand-over (docs/31 §6, `compose.handover`), free counters in fe.
- Interfaces: `Board` (iface.py: coupling/atten/bw_limit 2, gain 6, aux_sw 2, ofs_pwm 2, backlight, buzzer, adc_mux 2,
  adc_clk0_inv; the progress bar is compose's); `FeSerial` ser pins (idle).

## 3. Not here
Every stock output has an owner: out35 / out18 gate here (§1), out38/out39 = the 0x27 ADC input switch (§1), out28/29
+ out30 = generator (docs/42). Pad order + pad power-up values = top (docs/43).

## 4. Verification: `fpga/verify/fectl/verify.sh`
Testbench on the emitted block: static pins (two setting sets), offset PWM duty over one period (1000, 29999, 0),
backlight duty (300, 1200 -> 1001, 0), buzzer duty (off, on = 2048 / 4096), ser2 pins 1 at every fe clock of the run.
Damage: PWM period end 29999 -> 29998 must FAIL.

## 5. Known risks
- The CH bit order of the relay pins is HYPOTHESIS: a swapped channel shows as wrong coupling on the unit; the pad map
  (docs/43) is the single place to fix it.
- ser2 frames: the stock firmware sent them at boot only (HYPOTHESIS panel init). If a unit shows a display or
  front-end fault that a stock boot does not, a v3 row + the frame logic (git history of fectl.py) come back.
