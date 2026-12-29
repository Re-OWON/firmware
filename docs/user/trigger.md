# A steady picture

The trigger decides where in the signal each picture starts. With it you make a trace stand still and catch an event that comes once.
Connect GEN Out to channel 1, as in [a first signal](first-signal.md), with the 1 kHz sine on.

## Put the level into the signal

1. Close the menus with Return, then press F4 until the trigger box is chosen. A press more opens its menu.
2. Hold Up until the level line is above the sine.

![The level above the sine: the trace starts anywhere](img/trigger-off.png)

No edge crosses the level any more. The scope draws all the same, but each picture starts at another place.

3. Press Up and Down together. The level goes to the middle of the signal and the sine stands still.

![The level in the sine: a rising edge at the trigger point](img/trigger-on.png)

To start at the falling edge, press Trigger, F4 for page 2, then F1 (Slope).

If two channels are on and only one stands still, the two signals have no fixed relation. Trigger > Source chooses the one that
stands still.

## Wait for an event

Trigger > Type says what happens while no trigger comes.

- **Auto** draws anyway. Use it to look for a signal.
- **Normal** keeps the last picture until the next trigger. Use it for events that are seconds apart.
- **Single** takes one picture and stops. Use it for an event that comes once, such as a supply that switches on.

Try Single:

1. Move the trigger level above the sine again.
2. Press Trigger, then F3 (Type) until it reads Single. The box at the top left reads Ready: the scope waits.
3. When the list of options has closed, hold Down. As soon as the level is in the sine, the scope takes one picture and the box reads Stop.

![Single has taken one picture and stopped](img/trigger-single.png)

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

A data packet has many edges, and the scope may start at any of them. Holdoff is the time after a trigger in which the next one is ignored.

1. Press Trigger, then F4 three times for page 4.
2. Press F1 (Holdoff) until the time is longer than one packet and shorter than the distance between two starts.

## Trigger on something other than an edge

Trigger > Mode (page 3) chooses what the trigger looks for. Use it when the event you want hides among normal edges.

| mode | triggers on |
|---|---|
| Edge | an edge; "Qualifier" also asks for a level on the other channel |
| Pulse | a pulse longer or shorter than a time |
| Timeout | no edge for a time |
| Runt | a pulse that does not reach the second level |
| Slope | an edge slower or faster than a time |
| Window | the signal leaves a band (Slope: Rising) or enters it (Falling) |
| Serial | a value on a bus, see [Reading a bus](decoding.md) |

Next: [short pulses, noise and long records](looking-closer.md).
