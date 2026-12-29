# Multimeter

You measure voltage, current, resistance and capacitance with the two test leads. The black lead always goes into COM.

The printed manual allows at most 1000 V DC or 750 V AC, and 10 A in the socket A. The mA range ends at 200 mA.

## Measure a voltage

1. Put the red lead into the voltage socket: the one that is not COM, A or mA. A and mA are almost a short circuit.
2. Press Mode until the multimeter screen shows.
3. Press F1 for DC, again for AC. For a small voltage choose mV with F3.

![DC V, no leads connected. "Auto 2V": the scope chose the range up to 2 V itself](img/dmm.png)

4. Touch the two points. With DC a minus sign means that the leads are the other way round.

"OL" means that the value is beyond the range. Press Auto for the automatic range.

## Measure a current

1. Switch the circuit off and open it at one place.
2. Press F2 for DC, again for AC.
3. Put the red lead into A or mA and choose the same socket with F3. If you do not know the current, start with A.
4. Connect the leads to the two open ends, so that the current flows through the scope. Switch the circuit on.
5. Afterwards put the red lead back into the voltage socket. In A or mA it would short the next voltage you measure.

## Test a part

1. Switch the circuit off. The red lead is in the voltage socket.
2. Press F4 until the screen shows resistance, continuity, diode or capacitance.
3. Touch both ends of the part. In a circuit other parts change the value: lift one end of the part if you can.

The leads have a resistance too. To subtract it from a small resistance, hold the two tips together and press Trigger:
later readings are the difference to this one.

## Watch a reading

| key | use it to |
|---|---|
| Run/Stop | hold the reading, when you cannot look at the screen while you measure |
| Return | show minimum, maximum and average, and hide them; Down starts them again |
| Measure | choose the next range yourself, when Auto goes to and fro between two |
| Save | write the readings to a log on the drive; press it again to stop |

How the log reaches your PC: [Saving and the PC](saving.md).
