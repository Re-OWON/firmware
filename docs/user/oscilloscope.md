# Oscilloscope

## Channels and probes

10 mV to 10 V per division at the input.

CH1/CH2 opens the menu of the channel you used last; press it again for the other one.

- **Coupling:** DC, AC or Ground.
- **Probe:** 1X, 10X, or a current probe with 1 mV, 10 mV, 100 mV or 1 V per ampere. Set it to the value of your probe. With a current probe
  the channel reads in amperes.
- **Bandwidth** (page 2): Full or 20 MHz.
- **Invert** (page 2) turns the channel upside down.

## Auto

The Auto key looks for the signals and sets ranges, time base and trigger. If it finds nothing, your settings stay and the screen says so; press
Auto again for a longer search.

## Time base and records

5 ns to 1000 s per division. The HOR menu has:

- **Acquisition:** Sample; Peak (keeps the smallest and the largest value of each interval, for short pulses); HiRes (averages, less noise);
  ETS (builds a repeating fast signal from many captures).
- **Length:** 4K, 8K, 32K or 64K points. With a long record, stop and change the time per division or the position to look at the details.
- **XY mode:** channel 1 against channel 2.
- **Counter** (page 2): the frequency counter.
- **Hold** (page 2): Normal, Average, Envelope (all the places the trace has been), Persist (old traces fade out after a few seconds), Mask
  (compares each trace with a band around an earlier one; "On fail" counts or stops).
- **Segments** (page 3): divides the record into 2 to 16 captures. "Segment" steps through them when the scope has stopped.
- **Low-pass** (page 3): a filter before the trigger. Its corner frequencies halve when both channels are on.

## Trigger

- **Source, Coupling** (DC, AC) **and Slope.**
- **Type:** Auto draws without a trigger too, Normal waits for one, Single takes one record and stops.
- **Force** (page 2) triggers now, **Center** puts the level to the middle of the signal.
- **Mode** (page 3), what the trigger looks for:

| mode | triggers on |
|---|---|
| Edge | an edge; "Qualifier" also asks for a level on the other channel |
| Pulse | a pulse longer or shorter than a time |
| Timeout | no edge for a time |
| Runt | a pulse that does not reach the second level |
| Slope | an edge slower or faster than a time |
| Window | the signal leaves a band (Slope: Rising) or enters it (Falling) |
| Serial | a value on a bus, see [Decoding](decoding.md) |

"Holdoff" is the time after a trigger in which the next one is ignored.
