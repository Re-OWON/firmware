# Measuring, Math and FFT

## Automatic measurements

Measure > Auto:

- **Type:** choose up to 6 values from the list: frequency, period, amplitude, minimum, maximum, peak-to-peak, mean, RMS, rise and fall time, pulse
  widths, duty, gain, phase, delay, VA and power factor.
- **Source:** CH1, CH2 or Math.
- **Show:** Off, On, Stats (with statistics) or All.
- **Trend:** draws the first chosen value over time.

A value that the record does not give reads `-`: a frequency needs whole periods on the screen.

## Cursors

Measure > Cursor. Choose "CH1 V", "CH2 V" or "Time", then line A, line B or both (AB), and move it with the arrow keys. The scope shows both values
and the difference.

## Math

CH1/CH2, page 2, Math: A+B, A-B, AxB, or a low-pass of channel 1 (LPF1) or channel 2 (LPF2). Page 3 sets the corner of the low-pass as a fraction of the sample rate.

For the power of a load, use a voltage probe on one channel, a current probe on the other and AxB. "Mean" of Math is then the real power.

## FFT

Measure > FFT draws the spectrum of CH1, CH2, both or Math.

- **Window:** Hann, Rect or Flat top. **Mode:** Normal, Average or Max hold.
- **Zoom:** x1 to x8. **Unit:** dB, Linear or dBV.
- **Peaks:** a table of the highest peaks. **Export** writes `FFT.CSV`.

Math, FFT and Trend share one trace: switching one on can switch another off. FFT of Math works.

## Bode: frequency response

The generator sweeps a frequency range and the scope draws the gain from channel 1 to channel 2.

1. Connect the generator output and channel 1 to the input of your circuit, channel 2 to its output.
2. Set the amplitude on the generator screen and switch both channels on. Go switches the generator output on.
3. Measure, page 2, Bode: choose start (from 10 Hz), stop (up to 25 MHz) and 50 to 300 points.
4. Page 2: Go. "Export" writes `BODE.CSV`.
