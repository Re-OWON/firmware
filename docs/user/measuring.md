# Measuring

You read voltages and times of a signal, watch how much they vary, and measure the power of a load.
Connect GEN Out to channel 1 with a BNC cable, as in [A first signal](first-signal.md).

For these steps use a square wave: on the generator screen press F1 (Wave) until it reads Square. Set Load to High Z
and switch the output on with Run/Stop. Then press Mode for the oscilloscope, and Auto.

## Choose the values

1. Press Measure, F1 (Auto), F3 (Type). The list of all values opens and starts at Freq.
2. Press F3: Freq is checked. Go to Pk-pk, Rise and Duty with Down and press F3 on each.
3. Press Return. The values stand at the lower left of the screen.

![The Type list with Freq, Pk-pk, Rise and Duty checked](img/measure-list.png)

![The square wave with its four values](img/measure-values.png)

Up to 6 values fit. F3 on a checked value takes it away, "Clear all" at the end of the list takes all.
For channel 2 press F2 (Source).

If a value reads `-`, the record does not contain it. Freq, Period and Duty need whole periods: choose a longer time
per division.

## See how much a value varies

1. Press Measure, F1 (Auto), then F1 (Show) until it reads Stats.
2. Let the scope run. Each value now has its count (n), its average, its minimum and its maximum.

This shows a pulse that is too long only once in a while, which you would miss in the plain reading.
The count starts again when you change the volts or the time per division.

## Measure between two points

Cursors measure what no value in the list does, for example the time from one edge to a later one.

1. Press Measure, F2 (Cursor), then F1 (Type) until it reads Time. Two upright lines appear, A and B.
2. Press F2 (A) and move line A to the first edge with Left and Right.
3. Press F3 (B) and move line B to the second edge.
4. Read ΔT, the time between the lines, and 1/ΔT, the frequency that belongs to it.

![Two time cursors on the square wave](img/measure-cursors.png)

For a voltage choose CH1 V or CH2 V; Up and Down then move the lines. F4 (AB) moves both lines together.

## Add, subtract or multiply the channels

A-B shows the voltage between two points of a circuit when neither of them is ground: one probe on each point, both
ground clips on the ground of the circuit.

1. Connect both inputs.
2. Press CH1/CH2, F4 for page 2, then F2 (Math) until it reads A-B.
3. For the values of the difference set Measure > Auto > Source to Math.

![Two equal sines and their sum A+B](img/measure-math.png)

The picture shows A+B with the generator on both inputs: the sum is twice as high.

## Measure the power of a load

You need a voltage probe and a current probe.

1. Put the voltage probe on channel 1 and the current probe on channel 2, and set Probe for each. For a current probe
   it is the value printed on it, for example 100mV/A.
2. Set CH1/CH2 > Math (page 2) to AxB, and Measure > Auto > Source to Math.
3. Check Mean, VA and PF in Measure > Auto > Type.

Mean is the real power in watts, VA the apparent power, and PF the power factor, the first divided by the second. If
Mean is negative, the current probe points the wrong way. VA and PF read `-` when a trace runs off the screen.
