# Generator

To see the signal on the scope, connect GEN Out to channel 1.

## Set a signal

Example: a square wave of 1 kHz from 0 V to 2 V, as a clock for a circuit.

1. Press Mode until the generator screen shows. The output is off after power-on.
2. Press F1 (Wave) until it reads Square.
3. The row Frequency is chosen. Left and Right go to a digit, Up and Down change it: set 1 kHz.
4. Go to the row Load with F4 and press F2 for High Z, because a logic input draws little current.
5. Go back to the row Amplitude with F3 and press F2 (Swap to High). The row now reads High level: set 2 V.
6. In the row Offset press F2 (Swap to Low) and set the Low level to 0 V.
7. Connect the circuit, then press Run/Stop for the output.

![OUT ON, Square, 1 kHz, High level 2 V, Low level 0 V, Load High Z](img/gen-square.png)

The output stays on when you go to another screen with Mode. Run/Stop switches it off on the generator screen only.

If a value does not go higher, it is at its limit. The highest frequency depends on the shape:

| shape | highest frequency |
|---|---|
| Sine | 30 MHz |
| Square | 6 MHz |
| Pulse, Arb | 5 MHz |
| Ramp | 1 MHz |

DC is a steady level; you set it with Offset.

## Why the voltage is not the one you set

The output has 50 Ω inside. The voltages on the screen are true for the resistance in the row Load, and only for that.

| Load reads | connected | you get |
|---|---|---|
| 50 Ω | a scope input or a logic input | twice the voltage |
| High Z | a scope input or a logic input | the voltage you set |
| High Z | 50 Ω | half the voltage |

For any other load set its resistance in ohms, from 1 Ω to 10 kΩ.

## Let the signal change by itself

Example: a sine whose height goes up and down (AM).

1. Choose Sine and 10 kHz.
2. Go to the row Mod with F4 and choose AM with Up.
3. In the new row Depth set how much the height changes: 80 %.
4. Press F2 on this row. It now reads Rate, how often the height changes: set 200 Hz.
5. Look at it on the oscilloscope with 1 ms per division and HOR > Acquisition at Peak.

![1 ms per division, Peak: the height of the sine rises and falls once in 5 ms, which is 200 Hz](img/gen-am.png)
