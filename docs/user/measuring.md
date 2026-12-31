# Measuring

Start as in [a first signal](first-signal.md#5-why-2-v), but with a square wave: on the generator screen press F1 (Wave)
until it reads Square. Then press Mode for the oscilloscope, and Auto.

## Choose the values

1. Press Measure, F1 (Auto), F3 (Type).
2. Freq and Pk-pk are still marked from the first signal. Go to Rise with Up or Down and press F3. Then
   Duty.

![After F3 on Duty: a filled box marks a chosen value, and the list stands on the next entry](img/measure-list.png)

3. Press Return.

![Trig, 500 mV and 200 μs per division: the four values at the lower left](img/measure-values.png)

Up to 6 values fit. F3 on a marked value takes it away, "Clear all" at the end of the list takes all.
For channel 2 press F2 (Source).

If a value reads `-`, the record does not contain it. Freq, Period and Duty need whole periods: choose a longer time
per division. They can also read `-` for a burst of up to 8 periods that never returns to its rest level: measure its
period with the cursors, see below. All values but Freq and Period read `-` when the signal is far too large for the
screen: choose more volts per division. With Source Math those two read `-` as well. With HOR > Acquisition on Peak,
RMS of Source Math can read `-` too, and Mean of AxB. A signal too fast for the time per division gives `-` for Freq and for every time: choose a
shorter one.

A signal can rest at a middle level, for example a step in the edge, pulses of half the height, or three levels. Then
Freq, Duty, Width, Rise and Fall count from that level to the top.

Gain, Phase and Delay compare channel 2 with channel 1 at the frequency of the generator, so drive the circuit with it.
They read `-` while its output is off.

A `<` before Rise or Fall, for example `<1.6μs`, means that the edge is shorter than the record can tell: choose a
shorter time per division. Peak (HOR > Acquisition) needs a longer edge than Sample to tell its time.

The values are those of the whole record, also while the screen shows only a part of it.

## See how much a value varies

1. Press Measure, F1 (Auto), then F1 (Show) until it reads Stats.
2. Each value now has one line: the current value, then average (avg), minimum (min), maximum (max) and count (n).

The count starts again when you change the volts or the time per division. With Gain, Phase or Delay marked it also
starts again at a new generator frequency.

## Measure between two points

1. Press Measure, F2 (Cursor), then F1 (Type) until it reads Time. Two upright lines appear, A and B.
2. Press F2 (A) and move line A to a rising edge with Left and Right.
3. Press F3 (B) and move line B to the next rising edge.
4. Read the values below the Trig box: ΔT is the time between the lines, 1/ΔT its frequency.

![A and B one period apart: ΔT 1 ms, 1/ΔT 1 kHz](img/measure-cursors.png)

For a voltage choose CH1 V or CH2 V; Up and Down then move the lines. F4 (AB) moves both lines together.
In XY mode the lines of CH1 V stand upright and Up moves them to the right; Time shows no lines there.
The lines keep their place on the screen: after a change of the time per division or the position, set them again.

## Add, subtract or multiply the channels

You need a BNC T-piece and a second cable.

1. Set the generator to Sine and connect GEN Out to both inputs. Switch channel 2 on, Probe 1X. With no menu open, F1
   and F2 choose a channel, Up and Down move it apart from the other.
2. Press CH1/CH2, F4 for page 2, then F2 (Math) until it reads A+B.

![Two equal sines, and their sum A+B twice as high](img/measure-math.png)

For the values of the sum set Measure > Auto > Source to Math.

A-B shows the voltage between two points when neither is ground: one probe on each point, both ground clips on the
ground of the circuit.

## Measure the power of a load

1. Put a voltage probe on channel 1 and a current probe on channel 2, and set Probe for each. For a current probe it is
   the value printed on it, for example 100mV/A.
2. Set CH1/CH2 > Math (page 2) to AxB, and Measure > Auto > Source to Math.
3. Mark Mean, VA and PF in Measure > Auto > Type.

Mean is the real power in watts, VA the apparent power, and PF the power factor, the first divided by the second. If
Mean is negative, the current probe points the wrong way. VA and PF read `-` when a trace runs far off the screen, and
without whole periods, for example for a DC voltage and a DC current. With Acquisition on Peak all three read `-`.
