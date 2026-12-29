# A first signal

The scope can measure its own generator. You need one BNC cable from GEN Out to the input of channel 1.

## 1. Switch the generator on

Press Mode twice: the generator screen. It starts with a sine of 1 kHz and 1 V peak to peak, output off.
Press Run/Stop. The output is now on and stays on when you leave this screen.

![The generator screen: OUT ON at the top, sine, 1 kHz, 1 Vpp, Load 50 Ω](img/first-gen.png)

Press Mode once: back on the oscilloscope.

## 2. Tell the scope about the cable

The scope starts with a 10X probe on both channels. A plain cable is 1X.

Press CH1/CH2, then F3 (Probe). While the options show, F3 or Up and Down step through them:
choose 1X. With a 10X probe leave it, and set the probe to 10X too.

Channel 2 has no signal: press CH1/CH2 again for its menu and F1 (Switch) for Off.

## 3. Auto

Press Auto. The scope sets volts per division, position, time per division and an edge trigger. The sine stands still,
and the box at the top left reads Trig.

- It works from 20 mV peak to peak at the input and from 2 Hz, and takes up to 3 s; up to 5 s for a small
  or slow signal or when volts per division were far off.
- One channel on: the signal ends 2 to 6.5 divisions tall. Both on: 1 to 3.9 each, channel 1 above channel 2.
- "No signal" or "No frequency - AUTO again searches longer": check the cable and the generator output, then press Auto
  again within 10 s. It then also finds the height of slower signals, down to 1 Hz.
- When it finds no signal, all settings stay as they were. Coupling goes from AC to DC only if AC shows nothing and DC does.
- Auto never changes Switch, Probe, Bandwidth, Invert, Acquisition or Length.

## 4. Read the values

1. Press Measure, F1 (Auto), F3 (Type). A list opens.
2. Go to Freq with Up or Down and press F3: Freq is marked, and the list goes to the next entry.
3. Press Down until Pk-pk, then F3.
4. Press Return.

![Trig, 500 mV and 200 μs per division: Freq reads about 1 kHz, Pk-pk 2 V and not 1 V](img/first-sine.png)

## 5. Why 2 V

The generator is set for a load of 50 Ω and gives 1 V into that load. The input of the scope loads it
with far less, so the voltage is twice as high.

Press Mode twice for the generator screen, go to the row Load with F3 or F4 and press F2: High Z. Press Mode once
to go back. The scope now reads 1 V.
Use High Z whenever the output goes to a scope input or to a circuit that draws little current.

![The same sine with Load at High Z: Pk-pk reads 1 V](img/first-highz.png)

**The other pages start from here:** cable from GEN Out to channel 1, Probe 1X, channel 2 off, a sine of 1 kHz and
1 V with Load at High Z, output on, then Auto on the oscilloscope. They name only what differs.

## 6. Move the picture

With no menu open, F1 to F4 choose one of the boxes at the bottom. The arrow keys then act on it.

| key | box | Up / Down | Left / Right |
|---|---|---|---|
| F1, F2 | channel 1, 2 | position | volts per division |
| F3 | H | time per division | trigger position |
| F4 | trigger | trigger level | trigger position |

Move the trigger level above the top of the sine: the picture no longer stands still. Up and Down
together put the level back to the middle of the signal.

Run/Stop freezes the picture; the box at the top left reads Stop. Press it again to run.

Next: [a steady picture](trigger.md).
