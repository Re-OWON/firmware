# Generator

![The generator screen](img/generator.png)

- **Run/Stop** switches the output on and off.
- **F1** chooses the shape. **F3 and F4** choose the row.
- **Left and Right** choose the digit, **Up and Down** change it.
- **F2** changes how the row is given: frequency or period, amplitude or high level, offset or low level, width or duty, rise or fall time.

| shape | highest frequency |
|---|---|
| Sine | 30 MHz |
| Square | 6 MHz |
| Pulse, Arb | 5 MHz |
| Ramp | 1 MHz |
| DC | a steady level, set with the offset |

The lowest frequency is 0.1 Hz, the smallest amplitude 10 mV peak to peak.

**Load:** set it to the resistance that you connect (1 Ω to 10 kΩ), or to High Z (F2 on this row). All voltages on this screen are at that load; with a wrong value they are
wrong.

**Mod** and **Noise** add a modulation or noise to the shape.
