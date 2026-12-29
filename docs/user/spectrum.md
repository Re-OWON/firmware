# Spectrum and frequency response

The FFT shows which frequencies a signal contains. Bode shows how a circuit passes each frequency. For the FFT
connect GEN Out to channel 1.

## See the frequencies in a signal

1. On the generator screen choose Square, 10 kHz, Load High Z, and switch the output on. Press Mode for the oscilloscope, and Auto.
2. Press HOR and set 200 μs per division.
3. Press Measure, F3 (FFT), then F1 (FFT) for On.
4. Press F4 for page 2, then F2 (Zoom) until it reads x8. Press Return until no menu is open.

![The spectrum (blue) from 0 to 156 kHz, 13 kHz per division. Pk is the highest line: 10 kHz, -13.3 dB](img/fft-square.png)

A square wave contains its own frequency and its odd multiples: 10, 30, 50 to 150 kHz. A pure sine has
one line; further lines are distortion or something that leaks into the signal.

- For higher frequencies choose a shorter time per division, for low ones a longer time.
- Left and Right move along the frequencies, Up and Down move the level.
- To read the lines as numbers, set Peaks (page 3) to On.

The FFT uses 16K points and does not run while the trace rolls. Press Run/Stop to see it.

## Find a weak line

- If the noise jumps, set Measure > FFT > Mode (page 2) to Average. A weak line then stands out.
- If the line comes only now and then, choose Max hold: it keeps the highest level at each frequency.
- For the height of a line set Window (page 1) to Flat top. To tell two close lines apart use Hann.

## Measure a filter with Bode

The generator steps through the frequencies; the scope draws how much larger or smaller channel 2 is than channel 1.

First check without a circuit. You need a BNC T-piece and a second cable.

1. Connect GEN Out to both inputs. On the generator screen choose Sine, 1 V, and Load High Z.
2. Switch both channels on and set volts per division so that both sines fit the screen.
3. Press Measure, F4 for page 2, F2 (Bode). Press F1 (Start) for 100Hz, F2 (Stop) for 100kHz and F3 (Points) for 50.
4. Press F4 for page 2 and F1 (Go). This switches the generator output on and closes the menu.
   In the menu the field Go reads Stop until the sweep is done.

![The red line is the plot: flat at 0 dB, because both inputs get the same signal](img/bode.png)

The left edge is Start, the right edge Stop. Here, 4 divisions to the right the frequency is ten times higher.
One division up or down is about 11 dB. The plot ends at +20 dB and at -60 dB, a little inside the grid.

Then the filter: a resistor of 1 kΩ, and behind it a capacitor of 100 nF to ground. You need a cable with clips for
GEN Out, and two probes; set Probe to match.

1. Connect GEN Out and channel 1 to the free end of the resistor, and channel 2 to the point between resistor and
   capacitor. All grounds go to the other end of the capacitor.
2. Press Go again. The line starts at 0 dB, as in the picture. Where it is 3 dB (a quarter of a division) down, read the
   frequency: 1.6 kHz, almost 5 divisions from the left. Then it falls by 20 dB, almost 2 divisions, in 4 divisions.

A point at -60 dB can be a gap, for example when a channel is off. To remove the plot, set Measure > Auto > Trend to
Off. Export (page 2) writes the points to `BODE.CSV`.
