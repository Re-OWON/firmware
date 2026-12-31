# Short pulses, noise and long records

Start with the sine of [a first signal](first-signal.md#5-why-2-v).

## A pulse is missing: Peak

At a slow time base the scope keeps only some samples, and a short pulse can fall between them.

1. Press Mode twice for the generator screen, then F1 until the shape is Pulse. Set the frequency to 1.1 kHz with the arrow keys.
   Go to the row Pulse width with F4, press F2 (Duty) and set 1 %.
2. Press Mode for the oscilloscope and Auto, then F3 for the H box, then Up or Down until it reads 5 ms.

![Sa in the H box: about half of the pulses are missing](img/peak-off.png)

3. Press HOR, then F1 (Acquisition) for Peak.

![Peak: every pulse has its full height](img/peak-on.png)

Peak keeps the smallest and the largest value of each interval. Noise looks thicker with it, so go back to Sample
afterwards.

## The line is thick: HiRes

HiRes averages neighbouring samples. Use it for small, slow signals; fast edges become rounder.

1. Set the generator to Sine, 1 kHz and 40 mV, and the scope to Sample, 10 mV and 200 μs per division.

![Sample: the noise makes the line of the 40 mV sine thick](img/hires-off.png)

2. Press HOR, then F1 (Acquisition) until it reads HiRes.

![HiRes: the same sine with a thinner line](img/hires-on.png)

If the signal repeats, HOR > Hold (page 2) > Average also removes noise and keeps the edges.

## A fast edge has too few points: ETS

ETS builds one trace from many captures of a repeating signal. Use it at 20 ns per division or faster.

1. Set the generator to Sine, 27.07 MHz and 1 V, and the scope to 5 ns per division. Get a steady picture. A round
   frequency such as 25 MHz does not work: the generator runs from the clock of the scope.
2. Press HOR, then F1 (Acquisition) until it reads ETS. The H box shows ETS when the trace is complete.
   A grey ETS means not complete, or not possible: with Math on or after a Single.

If it shows "ETS?", the signal does not repeat well enough, and you see the ordinary trace.

## A detail far from the trigger: a long record

A record holds more than the screen shows.

1. Set the generator to Sine, 50 kHz. Press HOR, F1 (Acquisition) for Sample and F2 (Length) for 32K, and set 2 ms per
   division: the sine is a solid band. 64K needs one channel off, and neither Peak nor Math.
2. Press Run/Stop. The box at the top left reads Stop once the record is complete, or after half a
   second with the part taken so far, for example without a trigger or at a slow time base.
   Without a trigger the marker shows the set position; no trigger happened there.
   If the picture is empty, press Left a few times: the part taken lies at the end of the record.
3. Press Up or Down to change the time per division of the picture, Left or Right to move through the record. At
   10 μs per division you see single periods.

After Run/Stop the scope runs on with the time per division of the picture. Volts per division, position, coupling and trigger are
those of the record: change one in Stop and the scope shows `Stopped: applies at Run`, and uses it from the next Run.

## Several events, long pauses: Segments

Segments divide the memory into 2 to 16 captures, each with its own trigger. The pauses take no memory.

1. On the generator choose Arb and Type UART, as in [reading a bus](decoding.md). Press HOR, F1 for Sample and F2 for 4K,
   and set 1 ms per division. Longer records allow fewer segments.
2. Press F4 twice for page 3, then F1 (Segments) until it reads 4.
3. After the last capture the scope stops by itself: the box at the top left reads Stop. Do not press Run/Stop then, it starts
   new captures and the old ones are gone. Press it before that to stop with the captures taken so far.
4. F2 (Segment) steps through the captures. "2/4" at the top right is the second of four, and the time after it counts
   from the first. A capture keeps its time per division; another one applies at the next Run.

## A fault that shows only now and then

In HOR > Hold (page 2):

- **Persist** lets old traces stay for a few seconds.
- **Envelope** keeps every place the trace has been.
- **Mask** compares each new trace with a band around the Envelope, and counts. A Bode sweep pauses the test (with channel 2 on it ends it); a change of a scope setting, such as the position or the trigger level, ends it.

With Measure > Auto > Trend on, Average, Persist and Envelope work on channel 1 only. With channel 2 on, Mask and Trend
exclude each other: the one you choose last stays on, the other goes off with a note.

To test against a mask:

1. Set Segments to Off, the generator to Sine, 1 kHz and 1 V, the scope to Sample, then press Auto.
2. Press HOR, F4 for page 2, then F3 (Hold) until it reads Envelope. Wait until it no longer grows.
3. Press F3 once more for Mask. The Envelope, a little wider, is now the band. It takes the place of reference R4 until Mask ends.
   With both channels on, the band drawn is that of channel 1; channel 2 is tested against its own.
4. On the generator set the amplitude to 1.6 V, the fault. HOR > On fail (F1 on page 2) > Stop stops at the first bad trace.
   Read the counts first: moving the picture or changing its time per division ends Mask and clears them. The trace stays.

![Mask, at the top: how many traces left the band / how many were tested](img/looking-mask.png)

Next: [measuring](measuring.md).
