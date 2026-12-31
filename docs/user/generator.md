# Generator

To see the signal on the scope, connect GEN Out to channel 1.

## Set a signal

Example: a square wave of 1 kHz from 0 V to 2 V, as a clock for a circuit.

1. Press Mode until the generator screen shows. The output is off after power-on.
2. Press F1 (Wave) until it reads Square.
3. The row Frequency is chosen. Left and Right go to a digit, Up and Down change it: set 1 kHz.
4. Go to the row Load with F4 and press F2 until it reads High Z, because a logic input draws little current.
5. Go back to the row Amplitude with F3 and press F2 (Swap to High). The row now reads High level: set 2 V.
6. Press F4 for the next row, Offset, then F2 (Swap to Low). The row now reads Low level: set 0 V.
7. Connect the circuit, then press Run/Stop for the output.

![OUT ON, Square, 1 kHz, High level 2 V, Low level 0 V, Load High Z](img/gen-square.png)

The output stays on when you go to another screen with Mode. Run/Stop switches it off on the generator screen only.

A model whose name ends without S (HDS242, HDS272, HDS2102, HDS2202) has no generator: Mode goes from the multimeter back to the oscilloscope, a Bode sweep answers `No generator` and the generator commands of SCPI give error -241.

| shape | highest frequency |
|---|---|
| Sine | 30 MHz |
| Square | 6 MHz |
| Pulse, Arb | 5 MHz |
| Ramp | 1 MHz |

DC is set with Offset.

The specification of the HDS242S, HDS272S, HDS2102S and HDS2202S ends at 25 MHz, that of the HDS307S, HDS310S and HDS3202S at 30 MHz. Above it the generator screen shows `Out of spec`, also when only the top of a sweep or of the FM is above it. The output still plays the frequency, but nobody promises its level and shape.

## Why the voltage is not the one you set

The output has 50 Ω inside. The voltages on the screen are true only for the resistance in the row Load.

| Load reads | connected | you get |
|---|---|---|
| 50 Ω | a scope input or a logic input | twice the voltage |
| High Z | a scope input or a logic input | the voltage you set |
| High Z | 50 Ω | half the voltage |

For any other load set its resistance in ohms, from 1 Ω to 10 kΩ. A smaller Load can lower the levels, and High Z does not bring them back.

## Let the signal change by itself

Example: a sine whose height goes up and down (AM).

1. Choose Sine, 10 kHz, and swap back to Amplitude 1 V and Offset 0 V with F2.
2. Go to the row Mod with F4 and press Up until it reads AM.
3. Press F4 for the new row Depth, how much the height changes: set 80 %.
4. Press F2 (Swap to Rate), how often it changes: set 200 Hz.
5. On the oscilloscope set 1 ms per division, and HOR > Acquisition (F1) to Peak.

![1 ms per division, Peak: the height of the sine rises and falls once in 5 ms, which is 200 Hz](img/gen-am.png)

With Mod on Burst the output rests between the bursts: Sine at the offset, Square at High level, Ramp and Pulse at Low level (Ramp with Symmetry 0 % at High level), Arb at the first value of its shape.
With Sweep or FM on a Pulse, Rise, Fall and Width are those of the set Frequency: they get longer where the frequency is lower, the duty stays.

## Own shapes

Put a text file named `ARB1.CSV` to `ARB8.CSV` into the top folder of the drive, choose Arb with F1 and set the row Type to ARB1 to ARB8.

- One value per line, 2 to 65536 values. The file is one period.
- The lowest value becomes Low level and the highest High level: the volts in the file do not set the level.
- A line that does not start with a number is skipped, so a header may stay.
- Of several columns the last number counts. Commas, semicolons, tabs and spaces separate columns.
- A decimal comma works, also with an exponent (`0,5`, `1,22E-16`), but write no unit behind such a value.
- A file whose lines are all a whole number, a comma and digits, with the number rising by 1 (`0,5` `1,7` `2,9`), is read as number and value. Use a decimal point there.

`ARB1.CSV: bad file` shows for fewer than 2 values, more than 65536, or values that are all equal. Without the file it is `No file`. The shape before stays.
