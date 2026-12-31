# Spectrum and frequency response

For the FFT connect GEN Out to channel 1.

## See the frequencies in a signal

1. On the generator screen choose Square, 10 kHz, Load High Z, and switch the output on. Press Mode for the oscilloscope, and Auto.
2. Press HOR and set 200 μs per division.
3. Press Measure, F3 (FFT), then F1 (FFT) for On.
4. Press F4 for page 2, then F2 (Zoom) until it reads x10. Press Return until no menu is open.

![The spectrum (blue) from 0 to 150 kHz, 12.5 kHz per division. Pk is the strongest signal: 10 kHz, -12.1 dB](img/fft-square.png)

A square wave contains its own frequency and its odd multiples: 10, 30, 50 to 150 kHz. A pure sine has
one line; further lines are distortion or something that leaks into the signal.

- For higher frequencies choose a shorter time per division, for low ones a longer time.
- Left and Right move along the frequencies, Up and Down move the level. The grey numbers at the left edge are the levels
  of their grid lines in dB, or in the unit the label names, as in `dBV 10dB/div`. A number that would hide the tip
  of a peak of the table, or touch the number at the tip, is left out, and so is one where a cursor letter or another text stands. The trace runs behind the numbers.
- 0 dB is a sine that fills the whole input range at this V/div, so the value changes with V/div. For volts choose Unit dBV
  on page 2. Unit Linear draws the heights in proportion to the voltage: the top line is the level after `Lin`, and all numbers stay dB.
- The first number of the top row is the frequency of the left edge: `0Hz`, or another one after Left and Right.
- If a flat part of the signal lies on the edge between two steps of the converter, the noise floor rises. The recorded
  samples then jump between the two steps: the floor is in the record, not a fault of the FFT.
- To read the lines as numbers, set Peaks (page 3) to On. Every row gives the frequency and the
  level of the signal, also of one between two FFT lines, strongest first. Without the table `Pk` gives row 1, with Mode Average and Max hold
  the strongest signal of the last record. With a record of fewer than
  8192 samples the rows give the nearest line instead: up to half a step off and up to 1.4 dB low (Window Rect 3.9 dB, Flat top 0).
  Two signals closer than 3 lines (Flat top 5) are one row between them; with Window Rect a second tone close by can shift a row: use Hann.
  Two signals less than two pixels apart on the screen can also be one row: raise the zoom.
  THD counts the harmonics 2 to 6 of the strongest signal that are inside the picture, one without a row at the level of its line. The peak rows of an FFT.CSV are signals, not lines of the file.
  The table leaves out what does not stand clearly above the noise of the record. That limit is the same at every zoom. A row is also at most 60 dB below the strongest signal in the picture.
  The tips of the peaks of the table are orange in the spectrum, except while the Math trace is on or the label says that a
  signal is too large.
  The number of its row stands above and right of the tip of each peak, in the colour of the channel; where the numbers of
  the axis are above the tip, it stands right of the peak, and left of the tip where a higher peak is close to the right. Where the table would hide such a peak, the table stands lower. A peak it still hides has no
  number in the spectrum, nor has one that stands so close to others that there is no room for its number on either side.
  Where both channels have the peak of one number at the same place, they share one white number above the higher tip.
- With two spectra (Source CH1+CH2) the table has three rows for each channel, in the colour of the channel. Without
  the table the lines CH1 and CH2 give the strongest signal of each. A level below the picture is not drawn. The exported CSV file and `:FFT:PEAK?` give the peaks of channel 1 only, or those of channel 2 while channel 1 is off or has no spectrum yet after a change.

The FFT uses 16K points and does not run while the trace rolls. Press Run/Stop to see it.
Of a longer stopped record it uses the 16K samples around the middle of the screen.
A stopped record that was taken with Acquisition Peak can have no FFT: the scope then shows `No FFT: press RUN/STOP`, and
Run/Stop gives the spectrum.
A signal past the end of its range is cut, and the label then says `CH1 too large`, `CH2 too large` or `Math too large`
in place of the peaks and THD: choose a larger V/div, or a larger scale for Math; until then `:FFT:PEAK?` gives no peak.
Pk-pk and the other measurements use the whole record.

## Measure between two lines

1. With the FFT on press Measure, F2 (Cursor), then F1 (Type) until it reads FFT.
2. Choose A with F2 and move it with Left and Right. Then choose B with F3 and move it.
3. Or press Down: the cursor goes to the strongest peak, with each further press to the next weaker one. Up goes back to
   the next stronger. With Source CH1+CH2 they go over the peaks of both channels.

A and B show the frequency and the level under each cursor, Δ the distance in Hz and dB. On a peak a cursor shows the
same values as its row in the table of Peaks, also one pixel beside its tip. Where no
spectrum is drawn, for example because its level is below the picture, a cursor reads `---`, but on a peak of the table still its row. With Unit Linear, or with
the level moved down, the picture ends at the lowest level of the FFT: there a cursor reads `<` and that level, for
example `<-84.3dB`. In both cases Δ has no dB. The box with the values stands below the label, above it where there
is no room below, or at the top left if measurements need the room. With CH1+CH2 a
cursor reads a peak of either channel, the higher one where two meet. Elsewhere it reads CH1, or CH2 where only CH2 is
drawn. The line of A or B has the colour of the channel that it reads.

## Find a weak line

- If the noise jumps, set Measure > FFT > Mode (page 2) to Average.
- If the line comes only now and then, choose Max hold: it keeps the highest level at each frequency.
- For the height of a line set Window (page 1) to Flat top. To tell two close lines apart use Hann.

## Measure a filter with Bode

The generator steps through the frequencies; the scope draws how much larger or smaller channel 2 is than channel 1.

First check without a circuit. You need a BNC T-piece and a second cable.

1. Connect GEN Out to both inputs. On the generator screen choose Sine, 1 V, and Load High Z.
2. Switch both channels on and set volts per division so that both sines fit the screen.
3. Press Measure, F4 for page 2, F2 (Bode). Press F1 (Start) for 100Hz, F2 (Stop) for 100kHz and F3 (Points) for 50.
4. Press F4 for page 2 and F1 (Go). This switches the generator output on and closes the menu.
   The field Go reads Stop until the sweep is done. At the top right the scope counts the points; after the end it
   shows Start and Stop there.
   While the generator plays DC or its Mod is not Off, Go starts no sweep and a note says why.
   Go switches Trend on, and Math and the spectrum off; they stay so after the sweep.
   The Mode key ends the sweep, and so does choosing DC or a Mod by remote control; the points stay.

![The orange line is the plot: flat at 0 dB, because both inputs get the same signal](img/bode.png)

The left edge is Start, the right edge Stop, also after an early stop.
Here, 4 divisions to the right the frequency is ten times higher.
One division up or down is 10 dB. The plot ends at +16 dB and at -56 dB, a little inside the grid.
A gain above +16 dB is drawn at the top edge; `BODE.CSV` has its number.

Then the filter: a resistor of 1 kΩ, and behind it a capacitor of 100 nF to ground. You need a cable with clips for
GEN Out, and two probes; set Probe to match.

1. Connect GEN Out and channel 1 to the free end of the resistor, and channel 2 to the point between resistor and
   capacitor. All grounds go to the other end of the capacitor.
2. Press Go again. The line starts at 0 dB. Where it is 3 dB (a third of a division) down, read the
   frequency: 1.6 kHz, almost 5 divisions from the left. Then it falls by 20 dB, 2 divisions, in 4 divisions.

A filled block means that channel 2 was too small to measure: the gain is somewhere below the top edge of the block.
Set channel 2 to fewer volts per division and press Go again. An empty gap means no reading, for example when channel 1
has no signal. A channel far too large for the screen leaves gaps too, and the sweep takes longer there: choose more
volts per division for it.

To remove the plot, set Measure > Auto > Trend to Off. Export (page 2) writes the points to `BODE.CSV`. There a `<` in the
column `At_most` marks a point of such a block: its gain is at most the number in `Gain_dB`.
