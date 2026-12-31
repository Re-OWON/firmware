# Keys and menus

To learn the scope, start with [a first signal](first-signal.md).

## Limits

- The firmware is made for the HDS307S, HDS272(S), HDS242(S), HDS2102(S), HDS310S, HDS2202(S) and HDS3202S. Tried on an HDS307S only.
- The menus are in English only.
- Channel 1 and 2 go from 10 mV to 10 V per division at the input, the time base from 5 ns to 1000 s per division.
- HDS2102(S) and HDS310S: at most 125 MSa/s for each channel with both on, 250 MSa/s with one on. A signal above 62.5 MHz, with one channel on above 125 MHz, shows a wrong, lower frequency.
- HDS2202(S) and HDS3202S: at most 125 MSa/s, with one channel on too. A signal above 62.5 MHz shows a wrong, lower frequency.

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
- **Marks at the edge:** left, the zero line of each channel and of the Math trace (M); right, the trigger level; top, the trigger point.
- **Boxes at the bottom:** volts per division of channel 1 and 2, time per division (H) with the acquisition mode, and the trigger level.

The texts of the trigger state are explained in [a steady picture](trigger.md#what-the-box-at-the-top-left-says).

### No trace and a red note about the ADC

Only on the HDS2102S, HDS2102, HDS310S, HDS2202S, HDS2202 and HDS3202S. The ADC, the part that measures the signal, did not start. The scope draws no trace then, because a flat line would look like 0 V.

| Note | What happened |
|---|---|
| `ADC sends no clock` | the ADC gives no clock |
| `ADC data out of step` | nine starts in a row failed; in the last one its data lines did not fit together |
| `ADC link keeps failing` | nine starts in a row failed; in the last one it ran and stopped again |

Press Run/Stop: the scope tries again. If the note comes back, switch the scope off and on.

## Menus

A field that does not apply is hidden, and the fields after it move up.

### CH1/CH2

| page | field | options |
|---|---|---|
| 1 | Switch | On, Off |
| 1 | Coupling | DC, AC, Ground |
| 1 | Probe | 1X, 10X; for current probes 1mV/A, 10mV/A, 100mV/A, 1V/A (the channel then reads in amperes) |
| 2 | Bandwidth | Full, 20MHz |
| 2 | Math | Off, A+B, A-B, AxB, LPF1, LPF2 (low-pass of channel 1 or 2); each switches both channels on |
| 2 | Invert | Off, On |
| 3 | LPF cutoff | Fs/22, Fs/47, Fs/97, Fs/198, Fs/399 (for LPF1 and LPF2; Fs is the sample rate) |

### HOR

| page | field | options |
|---|---|---|
| 1 | Acquisition | Sample, Peak, HiRes, ETS |
| 1 | Length | 4K, 8K, 32K, 64K; 64K with one channel on, without Math and Peak, and not on HDS2202(S) and HDS3202S |
| 1 | XY mode | Off, On: channel 1 against channel 2 instead of time, to compare the phase of two signals. Switch both channels on, otherwise the picture stays empty |
| 2 | Hor | Center: trigger position to the centre |
| 2 | On fail | Count, Stop (in the place of Hor while Hold is Mask) |
| 2 | Counter | Off, On: a frequency counter at the top right, more exact than Freq |
| 2 | Hold | Normal, Average, Persist, Envelope, Mask |
| 3 | Segments | Off, 2, 4, 8, 16 |
| 3 | Segment | the next capture, when stopped |
| 3 | Low-pass | Off, 45MHz, 20MHz, 10MHz, 5MHz; with both channels on, and always on HDS2202(S) and HDS3202S, Off, 22MHz, 10MHz, 5MHz, 2.5MHz |

### Trigger

| page | field | options |
|---|---|---|
| 1 | Source | CH1, CH2; with one channel on, always that channel |
| 1 | Coupling | DC, AC |
| 1 | Type | Auto, Normal, Single |
| 2 | Slope | Rising, Falling |
| 2 | Trigger | Center: level to the middle of the signal |
| 2 | Force | triggers now (Type Normal, Single) |
| 3 | Mode | Edge, Pulse, Timeout, Runt, Slope, Window, Serial |
| 3 | Cond | Longer, Shorter (Pulse, Slope) |
| 3 | Time | 20 ns to 20 s (Pulse, Timeout, Slope), in steps of 8 ns: 20 ns acts as 24 ns. For Timeout, Slope chooses the silent level: Rising = low, Falling = high |
| 4 | Band | 0.5div, 1div, 2div, 4div (Runt, Slope, Window): the mark T is its middle, so a wide band keeps the level away from the screen edge |
| 4 | Holdoff | Off, 20 ns to 20 s: the time after a trigger in which the next one is ignored |
| 4 | Qualifier | Off, or the other channel high or low (Edge): only edges at which it has this level trigger. High is above the voltage of the trigger level (Coupling AC: the same distance on the screen from its own mean) |
| 5 | Serial | the value to trigger on: Protocol, ID or R/W, Data and its digits (Mode Serial) |

### Measure

| page | field | leads to |
|---|---|---|
| 1 | Auto | Show (Off, On, Stats, All), Source (CH1, CH2, Math), Type, Trend (Off, On) |
| 1 | Cursor | Type (None, CH1 V, CH2 V, Time; FFT with the FFT on), then A, B or AB: the line that the arrow keys move |
| 1 | FFT | the table below |
| 2 | Decode | the table below |
| 2 | Bode | Start, Stop, Points (50, 100, 150, 300); page 2: Go, Export |

Show > All shows all values, not only the marked ones. +2 at the lower right (with Stats: at the left of the header line) means that two more values have no room. Trend draws the first marked value as a curve over time. With Trend on, HOR > Hold (Average, Persist, Envelope) works on channel 1 only; with channel 2 on, Hold on Mask and Trend exclude each other.

Type has Freq, Period, Ampl, Min, Max, Pk-pk, Mean, RMS, Rise, Fall, +PW, -PW, Gain, Phase, Delay, Duty, VA, PF and "Clear all".

| Measure > FFT, page | field | options |
|---|---|---|
| 1 | FFT | Off, On |
| 1 | Source | CH1, CH2, Math, CH1+CH2 |
| 1 | Window | Hann, Rect, Flat top |
| 2 | Mode | Normal, Average, Max hold |
| 2 | Zoom | x1, x2, x5, x10 |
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
| File | Type (Wave csv, Image bmp, Log csv, Decode log), File no. (1 to 8), Source, Save |

With Log csv, Interval (1s, 10s, 60s) takes the place of Source, and Start or Stop that of Save. Decode log has no Source, and F3 is Start or Stop.
How the files reach the PC: [saving and the PC](saving.md).

### System

| page | field | options |
|---|---|---|
| 1 | Display | the table below |
| 1 | System | the table below |
| 1 | Default setting | the settings of the first start; the generator keeps its own |
| 2 | Factory | the same, and S1 to S8 are erased |
| 2 | Self-cal | sets the zero lines; disconnect both inputs first. Any key cancels it and keeps the old calibration |
| 2 | Restore | only shown when TABLE.BIN on the drive is changed or missing: writes it again |

| System > Display, page | field | options |
|---|---|---|
| 1 | Brightness | 10% to 100% |
| 1 | Backlight | 30s, 60s, 120s, Unlimited: the time until the light goes off. The next key only switches it on |
| 1 | Menu time | 5s, 10s, 20s, 30s, 60s |
| 2 | Auto dim | Off, 15s, 30s, 60s: a darker light on battery |
| 2 | Turned on | the time since the scope was switched on |

| System > System | options |
|---|---|
| Shutdown | 10min, 30min, 60min, Unlimited: the scope switches itself off |
| About | the versions and the model tag |
| Unsafe drive | see [saving and the PC](saving.md#when-the-pc-must-repair-the-drive) |

## The generator screen

F1 chooses the shape, F3 and F4 the row, the arrow keys change it. F2 swaps the row to its second value.

| row | F2 | shown for |
|---|---|---|
| Frequency | Period | all but DC |
| Amplitude | High level | all but DC |
| Offset | Low level (not for DC) | all |
| Symmetry | | Ramp |
| Pulse width | Duty cycle | Pulse |
| Rise time | Fall time | Pulse |
| Type | the next one | Arb |
| Load, in ohms | High Z | all |
| Mod: Off, Sweep, AM, FM, Burst | | all but DC |
| Stop, Spacing (Lin, Log) | Stop: Time | Mod Sweep |
| Depth | Rate | Mod AM |
| Deviation | Rate | Mod FM |
| Cycles | Period | Mod Burst |
| Noise | | all but DC |

## The multimeter screen

| key | does |
|---|---|
| F1, F2 | voltage, current; again: AC or DC |
| F3 | V or mV, A or mA |
| F4 | resistance, continuity, diode, capacitance |
| Auto, Measure | automatic range, the next range |
| Trigger | later readings are the difference to this one; not with AC |
| Run/Stop | holds the reading |
| Return, Down | shows minimum, maximum and average, starts them again |
| Save | starts and stops the log |

## Remote control

The scope takes SCPI commands over USB, as an instrument and on a serial port: [PC interface](pc-interface.md). On Linux your
user needs the right to write to `/dev/usbtmc0`.
Send one line and read the answer to each line with a `?`:

```python
import os
scope = os.open("/dev/usbtmc0", os.O_RDWR)
os.write(scope, b":MEASurement:CH1:FREQuency?\n")
print(os.read(scope, 4096).decode())
```

| command | does |
|---|---|
| `*IDN?` | names the scope and its firmware |
| `:RUNNing STOP`, `:RUNNing RUN` | stops, starts |
| `:CH1:SCALe 5e-1` | 500 mV per division, for another value the nearest step; with `?` it reads the setting, as most commands do |
| `:HORizontal:SCALe 2e-4` | 200 μs per division, for another value the nearest step |
| `:TRIGger:STATus?` | `AUTO`, `READy`, `TRIG`, `SCAN` or `STOP`: [the box at the top left](trigger.md#what-the-box-at-the-top-left-says) |
| `:MEASurement:CH1:PKPK?` | a value; also `FREQuency`, `PERiod`, `AVERage`, `RMS`, `RTime`, `PDUTy`. `9.91e37` = no value; after a change wait for the next record. `RTime` and `FTime` answer an upper bound where the screen shows `<`. In V (A with a current probe), s, Hz, percent, dB or degrees. `GAIN`, `PHASe`, `DELay` are channel 2 against channel 1. `:MEASurement:MATH:` takes the same words, but `APParent` and `PFACtor` in place of `GAIN`, `PHASe` and `DELay`; it gives values while `:MEASurement:SOURce` is `MATH` |
| `:MEASurement:ITEMs FREQuency,PKPK` | the values on the screen, at most six, or `NONE`; `:MEASurement:DISPlay ON` shows them, `:MEASurement:SOURce` takes `CH1`, `CH2`, `MATH`. The words: `FREQuency`, `PERiod`, `VAMP`, `MIN`, `MAX`, `PKPK`, `AVERage`, `RMS`, `RTime`, `FTime`, `PWIDth`, `NWIDth`, `GAIN`, `PHASe`, `DELay`, `PDUTy`, `APParent`, `PFACtor` |
| `:FFT:DISPlay ON` | the FFT view; `:FFT:SOURce` takes `CH1`, `CH2`, `MATH`, `BOTH`, `:FFT:WINDow` `HANN`, `RECTangle`, `FLATtop`, `:FFT:MODE` `NORMal`, `AVERage`, `MAXHold`, `:FFT:ZOOM` `1`, `2`, `5`, `10`, `:FFT:UNIT` `DB`, `LINear`, `DBV` |
| `:FFT:PEAK?` | up to five peaks, strongest first: frequency in Hz, level, frequency, ..; the level is dB as on the screen, with `:FFT:UNIT DBV` dBV (dBA with a current probe), except for `MATH`; `9.91e37,9.91e37` without a peak. After a change wait for one spectrum before `:FFT:PEAK?` |
| `:FUNCtion SINe`, `:FUNCtion:FREQuency 1000` | shape and frequency of the generator |
| `:FUNCtion:SPECification?` | `OUT` when the generator screen shows `Out of spec`, else `IN` |
| `:FUNCtion:AMPLitude 2` | also `OFFSet`, `HIGHt`, `LOW` in V, `PERiod`, `WIDTh`, `RISing`, `FALing` in s, `SYMMetry` in percent. `DTYCycle` is in permille: `500` is 50 %. On `DC` only `OFFSet` sets the level: `AMPLitude`, `HIGHt` and `LOW` change nothing, and `:SYSTem:ERRor?` reads `-221` |
| `:CHANnel ON` | generator output on |
| `:MODe DMM` | the multimeter; `OSC` the scope, `AG` the generator |
| `:DMM:CONFigure RESistance` | the function; also `DIODe`, `CONTinuity`, `CAPacitance`, and `:DMM:CONFigure:VOLTage DC`, `:DMM:CONFigure:CURRent AC` |
| `:DMM:REL ON` | later readings are the difference to this one, `OFF` ends it; `-221` on AC, while the reading is held, and while a range of `:DMM:RANGe` is not reached yet |
| `:DMM:AUTO ON` | automatic range; `OFF` leaves it, `-221` on mV and mA |
| `:DMM:RANGe 20V` | a fixed range, with its function; a voltage or current word keeps AC or DC. `200MV`, `2V`, `20V`, `200V`, `1000V` or `750V`; `200OHM`, `2KOHM`, `20KOHM`, `200KOHM`, `2MOHM`, `20MOHM`, `100MOHM`; `2.4V`, `24KOHM` and the like are the same ranges. `MV`, `V`, `MA` or `200MA`, `A` or `10A` choose the input, `ON` the automatic range. Write the words in full: there is no short form. `:DMM:RANGe?` answers the word, `-221` for diode and continuity |
| `:DMM:MEAS?` | the reading in V, A, Ω or F; `9.91e37` = no value; after a new function or `:DMM:REL` there is none until the meter has measured (continuity and diode: 1 to 1.5 s) |

Record, trigger, samples and decoding:

| command | does |
|---|---|
| `:ACQuire:DEPMem 8K` | the record length: `4K`, `8K`, `32K`, `64K`; `64K` is refused where [HOR > Length](#hor) does not offer it |
| `:ACQuire:MODe PEAK` | the acquisition: `SAMPle`, `PEAK`, `HRES`, `ETS`. `:ACQuire:LPASs` takes `OFF`, `1`, `2`, `3`, `4`: the low-pass, in the order of [HOR > Low-pass](#hor) |
| `:ACQuire:SEGMents 4` | segments: `OFF`, `2`, `4`, `8`, `16`; a long record holds fewer. `:ACQuire:SEGMents:COUNt?` says how many are finished. When stopped, `:ACQuire:SEGMents:INDex 0` shows the first and `:ACQuire:SEGMents:TIME?` gives the seconds from the first to the shown one |
| `:HORizontal:OFFSet 2` | the trigger point 2 divisions right of the centre, negative = left; it stays inside the record |
| `:TRIGger:SWEep SINGle` | takes one record and stops, also when the scope was stopped; `AUTo`, `NORMal` |
| `:TRIGger:TYPE PULSe` | `EDGE`, `PULSe`, `TIMeout`, `RUNT`, `SLOPe`, `WINDow`, `SERial`. Set Cond, Time, Band and Holdoff with the keys. `:TRIGger:QUALifier` takes `OFF`, `HIGH`, `LOW`: the level of the other channel for `EDGE`; both channels must be on |
| `:TRIGger:EDGe:LEVel 0.5` | the level in V, at most to the edge of the screen (Runt, Slope, Window: as far as the band fits). The answer to `:TRIGger:EDGe:LEVel?` has a unit: `500mV` |
| `:TRIGger:EDGe RISe` | the slope, or `FALL`; `:TRIGger:SOURce` takes `CH1`, `CH2` (a channel that is off gives error `-221`), `:TRIGger:COUPling` `DC`, `AC` |
| `:TRIGger:SERial:DATA 65` | the value for `:TRIGger:TYPE SERial`, for the protocol of `:DECode:TYPE`: a byte, an address or an ID. `:TRIGger:SERial:EXTended ON` for long CAN IDs, `:TRIGger:SERial:RW` takes `EITHer`, `WRITe`, `READ`. `:TRIGger:SERial:DATA2 66` with `:TRIGger:SERial:DATA2:STATe ON` adds a data byte |
| `:DATa:WAVe:SCReen:CH1?` | the trace on the screen, also `CH2`: 4 bytes with the number of points, low byte first, then one signed byte per point, 25 per division, 0 = the centre of the screen. 600 points for 12 divisions, fewer while the trace rolls. At a slow time base two points in a row are the highest and the lowest value of a piece. `:DATa:WAVe:SCReen:HEAD?` gives the settings, after the same 4 bytes, as JSON |
| `:DECode:TYPE UART` | `OFF`, `UART`, `I2C`, `SPI`, `CAN`, `LIN`, `DMX`, `ONEWire`, `NEC`, `MODBus`, `WS2812`, `DALI`. `:DECode:BAUD 9600` takes the rates of the menu only, `:DECode:INPut` `CH1`, `CH2` |
| `:DECode:DATA? 0` | when stopped, the first 64 items, `1` the next 64: number, seconds from the trigger, type, data, error. `:DECode:COUNt?` says how many there are; without an answer right after a stop ask again. With [Measure > Decode > List](#measure) Off only the items on the screen, at most 64; the list has all |

The samples of channel 1 in volts, after the lines above, as long as the scale and the offset are those of the record:

```python
def ask(line):
    os.write(scope, line + b"\n")
    return os.read(scope, 4096)

scale = float(ask(b":CH1:SCALe?"))
offset = float(ask(b":CH1:OFFSet?"))
points = memoryview(ask(b":DATa:WAVe:SCReen:CH1?"))[4:].cast("b")
print([(p / 25 - offset) * scale for p in points])
```

A generator value or a channel offset past its limit sets the limit, without an error: read it back with a `?`. A unit may follow such a value:
`2kHz`, `5MHZ`, `500mV`; a bare `M` is milli.

The words for `:FUNCtion`; it also takes the capitals alone, as in `SQU`. Write the `STair..` and `BESSel..` words in full: their capitals are the same.

| words | shape |
|---|---|
| `SINe`, `SQUare`, `RAMP`, `PULSe`, `DC` | as F1 on the generator screen |
| `AMPalt`, `ATTalt`, `STairD`, `STairUD`, `STairUp`, `BESSelJ`, `BESSelY`, `SINC`, `EXPFall`, `EXPRise`, `GAUSs`, `HSINe`, `LOG`, `LORentz`, `LN`, `X2` | Arb with a built-in Type |
| `FILE1` to `FILE8` | Arb from the file `ARB1.CSV` to `ARB8.CSV` on the drive; without the file the shape before stays and `:SYSTem:ERRor?` says so |
| `UART`, `LIN`, `CAN` | Arb with a test frame at its bit rate |
| `BITS2`, `BITS4` | a LIN frame with a wrong checksum, a CAN frame with a wrong CRC; only over the PC |
