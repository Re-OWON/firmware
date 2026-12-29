# A steady picture

The trigger decides where in the signal each picture starts.
Start with the sine of [a first signal](first-signal.md#5-why-2-v).

## Put the level into the signal

1. Close the menus with Return, then press F4 once: the trigger box is chosen. A second press opens its menu.
2. Hold Up until the mark T at the right edge, the trigger level, is above the sine. The box at the top left changes
   from Trig to Auto.

![Auto, level 1.00 V: T is above the sine, and the trace starts anywhere](img/trigger-off.png)

No edge crosses the level any more, and each picture starts at another place.

3. Press Up and Down together. The level goes to the middle of the signal and the sine stands still.

![Trig, level 0.00 V: a rising edge stands at the trigger point, the mark at the top](img/trigger-on.png)

To start at the falling edge, press Trigger, F4 for page 2, then F1 (Slope).

With two unrelated signals only one stands still. Trigger > Source chooses which.

## Wait for an event

Trigger > Type says what happens while no trigger comes.

- **Auto** draws anyway. Use it to look for a signal.
- **Normal** keeps the last picture until the next trigger. Use it for events that are seconds apart.
- **Single** takes one picture and stops. Use it for an event that comes once, such as a supply that switches on.

Try Single:

1. Move the trigger level above the sine again.
2. Press Trigger, then F3 (Type) until it reads Single. The box at the top left reads Ready: the scope waits.
3. Press Return to close the menu, then hold Down. As soon as the level is in the sine, the scope takes one picture.

![Stop: Single took one picture when T came down to the top of the sine](img/trigger-single.png)

Run/Stop waits for the next one.

## What the box at the top left says

| text | meaning |
|---|---|
| Trig | triggers come, the picture is steady |
| Auto | no trigger; the scope draws without one |
| Ready | waiting for a trigger (Normal or Single) |
| Scan | the trace rolls: Type Auto from 50 ms per division on |
| Stop | stopped, by you or after Single |

If Ready stays, the level is outside the signal or the wrong channel is the Source.

## Bursts and data

A data packet has many edges, and the scope may start at any of them. After a trigger, Holdoff ignores the next ones
for a time.

1. Press Trigger, then F4 three times for page 4.
2. Press F1 (Holdoff) until the time is longer than one packet and shorter than the distance between two starts: 5ms for
   the [UART test signal](decoding.md#read-the-test-signal).

## Trigger on something other than an edge

Trigger > Mode (page 3) chooses what the trigger looks for.

Example: pulses of 100 μs are good, and one that is too long is the fault.

1. On the generator screen choose Pulse with F1 (Wave), 1 kHz, and set the row Pulse width to 100 μs. Go back to the
   oscilloscope and press Auto.
2. Press Trigger, F3 (Type) until it reads Normal, then F4 twice for page 3.
3. Press F1 (Mode) for Pulse, F2 (Cond) for Longer and F3 (Time) for 200μs. The box at the top left reads Ready: no pulse is too long.
4. On the generator screen set the Pulse width to 300 μs, the fault. Back on the oscilloscope the box reads Trig.

![Trig: a pulse of 300 μs, longer than 200 μs; the trigger point is at its end](img/trigger-pulse.png)

Set Type to Normal for these. The field Slope is on page 2, Band on page 4.

| mode | fault it catches | try it with the generator |
|---|---|---|
| Timeout | a line that goes silent | Arb, Type UART; Slope Falling, Time 2ms: the pause after each message |
| Runt | a pulse that is not high enough | Square 10 kHz, Mod AM, Depth 80 %; Band 0.5div, level near the top |
| Slope | an edge that is too slow | Ramp 1 kHz; Cond Longer, Time 10μs. A Square does not trigger |
| Window | a voltage that leaves its limits | Sine 1 kHz; Band 1div triggers, Band 4div does not |
| Serial | one value on a bus | [Reading a bus](decoding.md#stop-at-one-value) |

Next: [short pulses, noise and long records](looking-closer.md).
