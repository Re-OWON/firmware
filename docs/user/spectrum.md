# Spectrum and frequency response

The FFT shows which frequencies a signal contains. Bode shows how a circuit passes each frequency. For the FFT
connect GEN Out to channel 1; for Bode you need a circuit and both channels.

## See the frequencies in a signal

1. On the generator screen choose Square, 10 kHz, and switch the output on. Press Mode for the oscilloscope, and Auto.
2. Press HOR and set 200 μs per division.
3. Press Measure, F3 (FFT), then F1 (FFT) for On.

![The spectrum of a 10 kHz square wave](img/fft-square.png)

A square wave contains its own frequency and the odd multiples of it: the lines stand at 10, 30 and 50 kHz. A pure
sine has one line; further lines are distortion or something that leaks into the signal.

- To see higher frequencies, choose a shorter time per division; for low ones a longer time.
- Left and Right move along the frequencies, Up and Down move the level.
- To look closer, set Measure > FFT > Zoom (page 2).
- To read the lines as numbers, set Peaks (page 3) to On.

The FFT uses 16K points and does not run while the trace rolls. Press Run/Stop to see it then.

## Find a weak line

1. If the noise jumps, set Measure > FFT > Mode (page 2) to Average. The noise becomes even and a weak line stands out.
2. If the line comes only now and then, choose Max hold: it keeps the highest level at each frequency.
3. For the height of a line set Window (page 1) to Flat top. To tell two close lines apart use Hann.

## Measure a filter with Bode

The generator steps through the frequencies, and the scope draws how much larger or smaller channel 2 is than channel 1.

A first circuit is a resistor of 1 kΩ, and behind it a capacitor of 100 nF to ground.

1. Connect GEN Out and channel 1 to the free end of the resistor, and channel 2 to the point between resistor and
   capacitor. All grounds go to the ground end of the capacitor.
2. On the generator screen choose Sine and an amplitude your circuit can take. Set Load to High Z.
3. Switch both channels on and set volts per division so that both sines fit the screen.
4. Press Measure, F4 for page 2, F2 (Bode). Set Start to 100Hz, Stop to 1MHz and Points to 50.
5. Press F4 for page 2 and F1 (Go). This switches the generator output on. The field reads Stop during the sweep.

The top of the plot is +20 dB, the bottom -60 dB, one division is 10 dB. This filter starts level at 0 dB. It is 3 dB
down at 1.6 kHz and then falls by 20 dB each time the frequency is ten times higher.

![Bode with the same signal on both inputs](img/bode.png)

The picture shows the check to do first: both inputs on the generator, without a circuit. The line is flat at 0 dB.

A point at the bottom edge can be a gap, for example when a channel is off or shows no signal. Export (page 2) writes the
points to `BODE.CSV`.
