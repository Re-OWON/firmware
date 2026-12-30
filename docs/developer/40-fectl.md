# 40 - Front-end control + board outputs

Specifies the front-end control and board outputs: relay / gain pins, ADC input switch, offset DAC PWMs, backlight,
buzzer, auxiliary outputs and the display setup bus, the serial bus on which the display controller gets its settings.

- **Code:** `fpga/scope/fectl.py`, clock domain `core` (every output is registered in it).
- **Verification:** `fpga/scope/verify/fectl/verify.sh`.
- **Behaviour it is modelled on:** the original firmware's channel / vertical / front-end settings and the pin behaviour of the
  original design's control blocks (pin table of docs/09; `outN` below are the pin names of that table).
- **Rows** (docs/46 §4 names, addresses there): `ch_enable`, `fe_ch1`, `fe_ch2`, `offset_ch1`, `offset_ch2`, `dmm_aux`,
  `buzzer`, `backlight`, `display_word`. The settings of the block are the struct `FectlSettings`. Rows read by other blocks only (the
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
| display setup bus | a write to `display_word` (0xFC) sends the word as one frame, bit 15 first: a 0 for "write", 7 address bits, 8 value bits. Pins: out0 clock, out2 data, out26 select; all three are 1 at rest and at power-up. Details in §3 | `display_word` |

## 2. New inside
- One 15-bit PWM counter for the two offset PWMs, two compares on carry chains (counter - register, sign bit), pins registered.
- The slow outputs count ticks of 12 core clocks (10.417 MHz); the tone and out35 share one counter; the backlight has its own.
- The settings registers of the facade have no reset except those that would act before the first write: `buzzer`, `backlight` and `dmm_aux` among them (docs/41 §2); the counters and pins power up at 0.
- Interface `Board` (`iface.py`): coupling / atten / bw_limit 2 bits, gain 6, aux_sw 2, ofs_pwm 2, backlight, buzzer, adc_mux 2,
  adc_clk0_inv, toggle_1k.

## 3. Display setup bus
READ = stated by the data sheet or read in the original firmware; MEASURED = seen on a scope; INFERRED = concluded; UNKNOWN = open.

**The chip.** The bus follows the serial interface of the display controller Sitronix ST7272A (READ, data sheet V0.5, page 37). On the
one scope tried, display type 1, words with the addresses of its contrast and brightness settings changed the picture, so the three
lines reach the controller and it is an ST7272A or one with the same registers (MEASURED, with the original FPGA image). The
controller of the other display kinds: UNKNOWN.

**The frame** (`DisplaySender`).

| Item | Value | The controller needs (READ) |
|---|---|---|
| select (out26) | low from 3.2 us before the first rising clock edge to 1.6 us after the 16th | exactly 16 clocks while it is low |
| clock (out0) | 312.5 kHz, 16 rising edges, a register of the core clock (no clock domain of its own) | takes a bit at the rising edge |
| data (out2) | changes at the falling edge: 1.6 us setup, 1.6 us hold | 50 ns each |
| pause | select high for at least 1.6 us before the next frame | 400 ns |
| length | 34 half clocks of 200 core clocks = 54.4 us | - |

**Not sent.** For these words the three pins stay at 1:
- an address 0x60 to 0x7F: the one-time memory of the controller. A fault there could never be repaired;
- bit 15 = 1: a read. The controller would drive the data line against out2, which is an output only. So nothing can be read back;
- a word written while a frame runs: it is lost, and the running frame stays whole. There is no busy row; the writer keeps the distance.

**What the firmware sends.** At every start and after every image load of the running firmware, at least 100 ms after the FPGA is ready
and before the first page is drawn, with at least 5 ms from one word to the next. The backlight comes on after the first page is whole. A new image holds the LCD-on pin low for a moment
(docs/43); whether that resets the controller is UNKNOWN, so the words are sent again. After a restart of the main chip alone the backlight
is still on from before: there they are sent under the light, with the values the controller already has. The kind comes from the identity area of the internal flash (`mcu/scope-core/src/display_id.rs`); the
first mark that is there counts, in the order of this table.

| Kind | The original firmware (READ) | This firmware |
|---|---|---|
| type 1 | 48 words, 5 ms apart (the unit ms: INFERRED) | the first 46 of them, same order; not 0x6044 and 0x6500 (one-time memory) |
| type 2 | the same 48, but 0x1160, 0x1520, 0x1630 for contrast, red and blue brightness | the same 46 as type 1 with these three |
| U | one word, 0x3A00 + the voltage byte stored in the scope | the same word, once |
| Z | nothing | nothing |
| unknown (no mark that is known) | 24-bit messages, each as two 16-bit writes to 0xFC and 0xFD; what leaves its pins is UNKNOWN | nothing |

One function of the firmware is the only writer of 0xFC. It refuses an address of 0x60 or more by itself, and writes nothing on an
FPGA image with a `map_rev` below 4.3, which has no such row. No console command sends a frame; `STAT?` tells the kind and the number of
frames written after the last image load.

Limits of this:
- An older image loaded after a new one sends nothing: the controller keeps its last setup until power-off (whether lcd_18 resets it is UNKNOWN).
- The bootloader and the RAM loader send no setup and draw nothing; in rescue mode at power-on the lamp is off.
- Kinds U, Z and none of these have less than 250 ms between the first picture signals and the backlight, the minimum of the data sheet.

The syncs fit the word 0x19E0 of the list, which sets both to active high (READ): docs/39, row "LCD pins".

**State.** The frames are checked in simulation, at the pads of the whole chip. Since December 2026 the firmware sends the
46 words of type 1 at every start of the authors' scope; nobody has judged the picture by eye yet.

**Backlight.** The duty is not part of this bus. A scope with the letter U gets a stronger lamp, whatever its display type: step x
(step / 10) + 190, at most 1000, for step = 10 to 100; any other scope gets step x 10 (`mcu/app/src/timers.rs`, `Lamp::duty`).
The original firmware there: 7, 10, 15, 22, 31, 42, 55, 70, 87, 100 % (READ).

## 4. Not here
out28 / out29 / out30 are the generator's (docs/42). Pad order and pad power-up values are the top's (docs/43).

## 5. Verification: `fpga/scope/verify/fectl/verify.sh`
Testbench on the emitted block: static pins (two setting sets), offset PWM duty over one period (1000, 29999, 0), backlight
duty (300, 1200 -> always on, 0), buzzer duty (off, on = 2604 of 5208 ticks), aux gate (1204 of 2315 core clocks). The display
setup bus is judged at the pads by the chip testbench (`fpga/scope/verify/chip/tb_chip.v`): a receiver after the data sheet decodes the
frames; refused words and a write inside a frame are tried. Damage: PWM period end 29999 -> 29998 must FAIL.

## 6. Known risks
- The channel order of the attenuator, bandwidth and gain pins is HYPOTHESIS (coupling is measured on CH1): a swapped channel shows as a wrong amplitude once the two channels have different ranges. The unit rows of `fe_unit` (107/107) set
  the same range, coupling and position on both channels in every take (only the display on / off differs), so they do not tell the two channels' relays apart; the pad map
  (docs/43) is the single place to fix it.
- Display setup bus: only a scope of type 1 can be tried by the authors. On the other kinds a wrong tint, flicker or no picture is possible
  (INFERRED: nothing lasting, because the one-time memory is out of reach and the controller loses its registers with its supply).
