# Keys and menus

To learn the scope, start with [a first signal](first-signal.md). This page is for looking things up.

## Limits

- The firmware runs on the HDS307S only. It has been installed on one scope so far.
- The menus are in English only.
- Channel 1 and 2 go from 10 mV to 10 V per division at the input, the time base from 5 ns to 1000 s per division.

To install or update the firmware, or to go back to the original one, see the
[installation page](https://github.com/Re-OWON/installer/blob/HEAD/INSTALL.md).

## Keys

| key | does |
|---|---|
| Mode | oscilloscope, multimeter, generator, and back |
| CH1/CH2 | the menu of the channel used last; again: the other channel |
| HOR, Measure, Trigger, Save, System | opens that menu; again: closes it |
| F1 to F4, menu open | the four fields at the bottom; F4 goes to the next page where a menu has more than one |
| F1 to F4, no menu | the box above the key, for the arrow keys; again: its menu |
| Return | goes back |
| Auto | sets ranges, time base and trigger; again after "No signal": searches longer |
| Run/Stop | stops and starts the oscilloscope; on the generator screen: output on and off |

A field shows its options for 1.5 s after a press. In that time Up and Down step through them.

Default, Factory, Self-cal, Unsafe drive and Restore ask first: press the same key again.

An open menu closes by itself after System > Display > Menu time.

## Arrow keys

The arrow keys act on what you opened or chose last. Held keys repeat; for position and level the steps then become larger.

| chosen | Up / Down | Left / Right | both together |
|---|---|---|---|
| a channel | vertical position | volts per division | Up + Down: position to the centre |
| HOR | time per division | trigger position | |
| Trigger | trigger level | trigger position | Up + Down: level to the middle of the signal |
| Measure > Cursor | the chosen line | the chosen line | Up + Down: line to the centre |
| Measure > FFT | reference level | start frequency | Up + Down: level to its default; Left + Right: start at 0 Hz |

Left + Right together put the trigger position to the centre, except in the FFT.

## The oscilloscope screen

- **Top line:** the trigger state, the sample rate, the record length, the place of the screen in the record, the trigger position, the battery.
- **Marks at the edge:** left, the zero line of each channel; right, the trigger level; top, the trigger point.
- **Boxes at the bottom:** volts per division of channel 1 and 2, time per division (H) with the acquisition mode, and the trigger level.

The texts of the trigger state are explained in [a steady picture](trigger.md#what-the-box-at-the-top-left-says).

## Menus

A field that does not apply is hidden, and the fields after it move up. The numbers are the pages of the menu.

### CH1/CH2

| page | field | options |
|---|---|---|
| 1 | Switch | On, Off |
| 1 | Coupling | DC, AC, Ground |
| 1 | Probe | 1X, 10X; for current probes 1mV/A, 10mV/A, 100mV/A, 1V/A (the channel then reads in amperes) |
| 2 | Bandwidth | Full, 20MHz |
| 2 | Math | Off, A+B, A-B, AxB, LPF1, LPF2 (low-pass of channel 1 or 2) |
| 2 | Invert | Off, On |
| 3 | LPF cutoff | Fs/22, Fs/47, Fs/97, Fs/198, Fs/399 (for LPF1 and LPF2; Fs is the sample rate) |

### HOR

| page | field | options |
|---|---|---|
| 1 | Acquisition | Sample, Peak, HiRes, ETS |
| 1 | Length | 4K, 8K, 32K, 64K |
| 1 | XY mode | Off, On (channel 1 against channel 2) |
| 2 | Hor | Center: trigger position to the centre |
| 2 | On fail | Count, Stop (in the place of Hor while Hold is Mask) |
| 2 | Counter | Off, On (frequency counter) |
| 2 | Hold | Normal, Average, Envelope, Persist, Mask |
| 3 | Segments | Off, 2, 4, 8, 16 |
| 3 | Segment | the next capture, when stopped |
| 3 | Low-pass | Off, 45MHz, 20MHz, 10MHz, 5MHz; with both channels on Off, 22MHz, 10MHz, 5MHz, 2.5MHz |

### Trigger

| page | field | options |
|---|---|---|
| 1 | Source | CH1, CH2 |
| 1 | Coupling | DC, AC |
| 1 | Type | Auto, Normal, Single |
| 2 | Slope | Rising, Falling |
| 2 | Trigger | Center: level to the middle of the signal |
| 2 | Force | triggers now |
| 3 | Mode | Edge, Pulse, Timeout, Runt, Slope, Window, Serial |
| 3 | Cond | Longer, Shorter (Pulse, Slope) |
| 3 | Time | 20 ns to 20 s (Pulse, Timeout, Slope) |
| 4 | Band | 0.5div, 1div, 2div, 4div (Runt, Slope, Window) |
| 4 | Holdoff | Off, 20 ns to 20 s |
| 4 | Qualifier | Off, or the other channel high or low (Edge) |
| 5 | Serial | the value to trigger on: Protocol, ID or R/W, Data and its digits (Mode Serial) |

### Measure

| page | field | leads to |
|---|---|---|
| 1 | Auto | Show (Off, On, Stats, All), Source (CH1, CH2, Math), Type, Trend (Off, On) |
| 1 | Cursor | Type (None, CH1 V, CH2 V, Time), then A, B or AB: the line that the arrow keys move |
| 1 | FFT | the table below |
| 2 | Decode | the table below |
| 2 | Bode | Start, Stop, Points (50, 100, 150, 300); page 2: Go, Export |

Type has Freq, Period, Ampl, Min, Max, Pk-pk, Mean, RMS, Rise, Fall, +PW, -PW, Gain, Phase, Delay, Duty, VA, PF and "Clear all".

| Measure > FFT, page | field | options |
|---|---|---|
| 1 | FFT | Off, On |
| 1 | Source | CH1, CH2, Math, CH1+CH2 |
| 1 | Window | Hann, Rect, Flat top |
| 2 | Mode | Normal, Average, Max hold |
| 2 | Zoom | x1, x2, x4, x8 |
| 2 | Unit | dB, Linear, dBV |
| 3 | Peaks | Off, On |
| 3 | Export | CSV |

| Measure > Decode, page | field | options |
|---|---|---|
| 1 | Decode | Off, or the protocol |
| 1 | Input, Inputs | the channel; for I2C and SPI which channel is clock and which is data |
| 1 | Setup | what the protocol needs, such as Baud, Parity, Clock edge or Bit rate |
| 2 | Format | Hex, ASCII, Dec (on page 1 while Decode is Off) |
| 2 | List | Off, On |
| 2 | Export | CSV |

### Save

| field | leads to |
|---|---|
| Setting | Target (S1 to S8), Save, Call |
| Reference | Source, Target (R1 to R4), Display, Save |
| File | Type (Wave csv, Image bmp, Log csv), File no. (1 to 8), Source, Save |

With Log csv, Interval (1s, 10s, 60s) takes the place of Source, and Start or Stop that of Save.
Files and remote control over USB (SCPI) are in [saving and the PC](saving.md).

### System

| page | field | options |
|---|---|---|
| 1 | Display > Brightness | 10% to 100% |
| 1 | Display > Backlight | 30s, 60s, 120s, Unlimited: the time until the light goes off |
| 1 | Display > Menu time | 5s, 10s, 20s, 30s, 60s |
| 1 | Display > Auto dim (page 2) | Off, 15s, 30s, 60s: a darker light on battery |
| 1 | Display > Turned on (page 2) | the time since the scope was switched on |
| 1 | System > Shutdown | 10min, 30min, 60min, Unlimited: the scope switches itself off |
| 1 | System > About | the versions |
| 1 | System > Unsafe drive | see [saving and the PC](saving.md) |
| 1 | Default setting | the settings of the first start |
| 2 | Factory | the settings of the first start, and S1 to S8 are erased |
| 2 | Self-cal | sets the zero lines; disconnect both inputs first. Any key cancels it and keeps the old calibration |
| 2 | Restore | only shown when TABLE.BIN on the drive is changed or missing: writes it again |
