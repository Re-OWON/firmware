# Short pulses, noise and long records

These settings show what an ordinary picture hides: a pulse between two points, a signal under noise, a detail far from the trigger.
Connect GEN Out to channel 1, as in [a first signal](first-signal.md).

## A pulse is missing: Peak

At a slow time base the scope keeps only some of its samples, and a short pulse can fall between them.

1. On the generator screen press F1 until the shape is Pulse. Set the frequency to 1.1 kHz with the arrow keys.
   Go to the row Pulse width with F4, press F2 (Duty) and set 1 %.
2. Back on the scope, press F3 for the H box, then Up or Down until it reads 5 ms.

![Sample: about half of the pulses are missing](img/peak-off.png)

3. Press HOR, then F1 (Acquisition) for Peak.

![Peak: every pulse has its full height](img/peak-on.png)

Peak keeps the smallest and the largest value of each interval. Use it to look for glitches. Noise looks thicker with it, so go back
to Sample afterwards.

## The line is thick: HiRes

HiRes averages neighbouring samples. Use it for small, slow signals; fast edges become rounder.

1. Set the generator to a sine with an amplitude of 40 mV and the scope to 10 mV per division.
2. Press HOR, then F1 (Acquisition) until it reads HiRes.

![A sine of 40 mV with Sample](img/hires-off.png)

![The same sine with HiRes](img/hires-on.png)

If the signal repeats, HOR > Hold (page 2) > Average also removes noise and keeps the edges.

## A fast edge has too few points: ETS

ETS builds one trace from many captures of a repeating signal. Use it at 20 ns per division or faster.

1. Get a steady picture first, with the trigger on a steep edge.
2. Press HOR, then F1 (Acquisition) until it reads ETS. The H box shows ETS when the trace is complete.

If it shows "ETS?", the signal does not repeat well enough, and you see the ordinary trace.

## A detail far from the trigger: a long record

A record holds more than the screen shows. Capture once, then look around in it.

1. Press HOR, then F2 (Length) for 32K. 64K needs one channel off, and neither Peak nor Math.
2. Press Run/Stop. The box at the top left reads Stop.
3. Press Up or Down to change the time per division, Left or Right to move through the record.

## Several events, long pauses: Segments

Segments divide the memory into 2 to 16 captures, each with its own trigger. The pauses between them take no memory.

1. Press HOR, then F2 (Length) for 4K. Longer records allow fewer segments.
2. Press F4 twice for page 3, then F1 (Segments) for the number.
3. Press Run/Stop to stop. F2 (Segment) steps through the captures.

## A fault that shows only now and then

HOR > Hold (page 2) keeps something of the earlier traces.

- **Persist** lets old traces stay for a few seconds. A rare odd trace is still there when you look.
- **Envelope** keeps every place the trace has been. Leave it on to see how far a signal wanders.
- **Mask** compares each new trace with a band around the Envelope, and counts.

To test against a mask:

1. Get a steady picture of the good signal.
2. Press HOR, F4 for page 2, then F3 (Hold) until it reads Envelope. Wait until it no longer grows.
3. Press F3 once more for Mask. The Envelope, a little wider, is now the band.
4. "Mask 3/1200" means that 3 of 1200 traces left the band. HOR > On fail (page 2) > Stop stops at the first one.

Next: [measuring](measuring.md).
