# A first signal

The scope can measure its own generator. You need one BNC cable from GEN Out to the input of channel 1.
After these steps you know the keys that most measurements use.

## 1. Switch the generator on

Press Mode twice: the generator screen. It starts with a sine of 1 kHz and 1 V peak to peak, output off.
Press Run/Stop. The output is now on and stays on when you leave this screen.

![The generator screen with the output on](img/first-gen.png)

Press Mode once: back on the oscilloscope.

## 2. Tell the scope about the cable

The scope starts with a 10X probe on both channels. A plain cable is 1X.

Press CH1/CH2, then F3 (Probe) five times until it reads 1X. With a 10X probe leave it, and set the switch on the
probe to 10X too.

Channel 2 has no signal: press CH1/CH2 again for its menu and F1 (Switch) for Off.

## 3. Auto

Press Auto. The scope sets volts per division, time per division and the trigger.

![A sine of 1 kHz after Auto, with Freq and Pk-pk](img/first-sine.png)

"No signal - AUTO again searches longer" means that the scope found nothing: check the cable and that
the generator output is on, then press Auto again.

## 4. Read the values

1. Press Measure, F1 (Auto), F3 (Type). The list opens at Freq.
2. Press F3: Freq is marked, and the list goes to the next entry by itself.
3. Press Down until Pk-pk, then F3. Up to 6 values fit.
4. Press Return.

Freq reads about 1 kHz. Pk-pk reads 2 V, not 1 V. See the next step.

## 5. Why 2 V

The generator is set for a load of 50 Ω and gives 1 V into that load. The input of the scope loads it
with far less, so the voltage is twice as high.

On the generator screen go to the row Load with F3 or F4 and press F2: High Z. The scope now reads 1 V.
Use High Z whenever the output goes to a scope input or to a circuit that draws little current.

![The same sine with the load at High Z](img/first-highz.png)

## 6. Move the picture

With no menu open, F1 to F4 choose one of the boxes at the bottom. The arrow keys then act on it.

| key | box | Up / Down | Left / Right |
|---|---|---|---|
| F1, F2 | channel 1, 2 | position | volts per division |
| F3 | H | time per division | trigger position |
| F4 | trigger | trigger level | trigger position |

Move the trigger level above the top of the sine: the picture no longer stands still. Up and Down
together put the level back to the middle of the signal.

Run/Stop freezes the picture; the box at the top left reads Stop.

Next: [a steady picture](trigger.md).
