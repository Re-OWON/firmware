# A steady picture

The trigger decides where in the signal each picture starts.
Start with the sine of [a first signal](first-signal.md#5-why-2-v).

## Put the level into the signal

1. Close the menus with Return, then press F4 once: the trigger box is chosen. A second press opens its menu.
2. Hold Up until the mark T at the right edge, the trigger level, is above the sine. The box at the top left changes
   from Trig to Auto.

![Auto, level 1.00 V: T is above the sine, and the trace starts anywhere](img/trigger-off.png)

3. Press Up and Down together. The level goes to the middle of the signal and the sine stands still.

![Trig, level 0.00 V: a rising edge stands at the trigger point, the mark at the top](img/trigger-on.png)

To start at the falling edge, press Trigger, F4 for page 2, then F1 (Slope), then Return.

With two unrelated signals only one stands still. Trigger > Source chooses which.

## Wait for an event

Trigger > Type says what happens while no trigger comes.

- **Auto** draws anyway. Use it to look for a signal.
- **Normal** keeps the last picture until the next trigger. Use it for events that are seconds apart.
- **Single** takes one picture and stops.

Try Single:

1. Move the trigger level above the sine again.
2. Press Trigger, then F3 (Type) until it reads Single. The box at the top left reads Ready.
3. Press Return to close the menu, then hold Down. As soon as the level is in the sine, the scope takes one picture.

![Stop: Single took one picture when T came down to the top of the sine](img/trigger-single.png)

Run/Stop waits for the next one.

## What the box at the top left says

| text | meaning |
|---|---|
| Trig | triggers come, the picture is steady |
| Auto | no trigger; the scope draws without one |
| Ready | waiting for a trigger (Normal or Single) |
| Scan | the trace rolls: Type Auto from 50 ms per division on, X-Y off |
| Stop | stopped, by you or after Single |

If Ready stays, the level is outside the signal or the wrong channel is the Source.

## Bursts and data

A data packet has many edges, and the scope may start at any of them. Let it start in the pause after the packet, here
with the [UART test signal](decoding.md#read-the-test-signal) at 1 ms per division:

1. Press Trigger, then F3 (Type) until it reads Normal.
2. On page 2 set Slope to Falling, because this line rests high; for a line that rests low, take Rising.
3. On page 3 set Mode to Timeout and Time to 2ms: longer than any pause inside a packet, shorter than the one between two
   packets.

The trigger point is now 2 ms after the last edge of each packet.

Holdoff on page 4 ignores further triggers for a time. Set it to 50 ms or more: a shorter one is mostly over before the
scope waits for the next trigger.

## Trigger on something other than an edge

Example: pulses of 100 μs are good, and one that is too long is the fault.

1. On the generator screen choose Pulse with F1 (Wave), 1 kHz, and set the row Pulse width to 100 μs. Go back to the
   oscilloscope and press Auto.
2. Press Trigger, F3 (Type) until it reads Normal, then F4 twice for page 3.
3. Press F1 (Mode) for Pulse, F2 (Cond) for Longer and F3 (Time) for 200μs. The box at the top left reads Ready: no pulse is too long.
4. On the generator screen set the Pulse width to 300 μs, the fault. Back on the oscilloscope the box reads Trig.

![Trig: a pulse of 300 μs, longer than 200 μs; the trigger point is at its end](img/trigger-pulse.png)

Set Type to Normal for these. The field Slope is on page 2, Band on page 4.
At 5 to 20 ns per division the picture can still move sideways a little in the modes Timeout and Serial.

| mode | fault it catches | try it with the generator |
|---|---|---|
| Timeout | a line that goes silent | Arb, Type UART; Slope Falling, Time 2ms: the pause after each message |
| Runt | a pulse that is not high enough | Square 10 kHz, Mod AM, Depth 80 %; Band 0.5div, level near the top |
| Slope | an edge that is too slow | Ramp 1 kHz; Cond Longer, Time 10μs. A Square does not trigger |
| Window | a voltage that leaves its limits | Sine 1 kHz, 2 divisions tall; Band 1div triggers, Band 4div does not |
| Serial | one value on a bus | [Reading a bus](decoding.md#stop-at-one-value) |

Next: [short pulses, noise and long records](looking-closer.md).
