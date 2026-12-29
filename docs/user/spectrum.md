# Spectrum and frequency response

The FFT shows which frequencies a signal contains. Bode shows how a circuit passes each frequency. For the FFT
connect GEN Out to channel 1; for Bode you need a circuit and both channels.

## See the frequencies in a signal

1. On the generator screen choose Square, 10 kHz, Load High Z, and switch the output on. Press Mode for the oscilloscope, and Auto.
2. Press HOR and set 200 μs per division.
3. Press Measure, F3 (FFT), then F1 (FFT) for On.
4. Press F4 for page 2, then F2 (Zoom) until it reads x8. Press Return until no menu is open.

![The spectrum (blue) from 0 to 156 kHz, 13 kHz per division. Pk is the highest line: 10 kHz, -13.3 dB](img/fft-square.png)

A square wave contains its own frequency and the odd multiples of it: eight lines from 10, 30, 50 kHz to 150 kHz. A pure
sine has one line; further lines are distortion or something that leaks into the signal.

- To see higher frequencies, choose a shorter time per division; for low ones a longer time.
- Left and Right move along the frequencies, Up and Down move the level.
- To read the lines as numbers, set Peaks (page 3) to On.

The FFT uses 16K points and does not run while the trace rolls. Press Run/Stop to see it then.

## Find a weak line

1. If the noise jumps, set Measure > FFT > Mode (page 2) to Average. The noise becomes even and a weak line stands out.
2. If the line comes only now and then, choose Max hold: it keeps the highest level at each frequency.
3. For the height of a line set Window (page 1) to Flat top. To tell two close lines apart use Hann.

## Measure a filter with Bode

The generator steps through the frequencies, and the scope draws how much larger or smaller channel 2 is than channel 1.

First check without a circuit:

1. Connect GEN Out to both inputs with a T-piece. On the generator screen choose Sine, 1 V, and Load High Z.
2. Switch both channels on and set volts per division so that both sines fit the screen.
3. Press Measure, F4 for page 2, F2 (Bode). Press F1 (Start) for 100Hz, F2 (Stop) for 100kHz and F3 (Points) for 50.
4. Press F4 for page 2 and F1 (Go). This switches the generator output on and closes the menu.
   In the menu the field reads Stop until the sweep is done.

![The red line is the plot: flat at 0 dB, because both inputs get the same signal](img/bode.png)

The left edge is Start, the right edge is Stop. From 100 Hz to 100 kHz, 4 divisions are a frequency ten times higher.
The top is +20 dB, the bottom -60 dB, one division is 10 dB.

Then the filter: a resistor of 1 kΩ, and behind it a capacitor of 100 nF to ground.

1. Connect GEN Out and channel 1 to the free end of the resistor, and channel 2 to the point between resistor and
   capacitor. All grounds go to the ground end of the capacitor.
2. Press Go again. The line starts level at 0 dB. Where it is 3 dB down, read the frequency: 1.6 kHz, almost 5 divisions
   from the left. After that it falls by 2 divisions (20 dB) in 4 divisions.

A point at the bottom edge can be a gap, for example when a channel is off.
The plot takes the place of Trend, the curve of a measured value over time. To remove it, set Measure > Auto > Trend
to Off. Export (page 2) writes the
points to `BODE.CSV`.
