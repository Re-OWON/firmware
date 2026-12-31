# Multimeter

The printed manual allows at most 1000 V DC or 750 V AC, and 10 A in the socket A. The mA range ends at 200 mA.

## Measure a voltage

1. Put the black lead into COM, where it stays, and the red lead into the voltage socket: the one that is
   not COM, A or mA. A and mA are almost a short circuit.
2. Press Mode until the multimeter screen shows.
3. Press F1 for DC, again for AC. For a small voltage choose mV with F3.

![DC V, no leads connected. "Auto 2V": the scope chose the range up to 2 V itself](img/dmm.png)

4. Touch the two points. With DC a minus sign means that the leads are swapped.

"OL" means that the value is beyond the range. Press Auto for the automatic range.
"DMM does not answer" means that the multimeter chip has sent no value for 2 seconds. The value comes back when the chip answers again.

## Measure a current

1. Switch the circuit off and open it at one place.
2. Press F2 for DC, again for AC.
3. Put the red lead into A or mA and choose the same socket with F3. If you do not know the current, start with A.
4. Connect the leads to the two open ends. Switch the circuit on.
5. Afterwards put the red lead back into the voltage socket. In A or mA it would short the next voltage you measure.

## Test a part

1. Switch the circuit off. The red lead is in the voltage socket.
2. Press F4 until the screen shows resistance, continuity, diode or capacitance.
3. Touch both ends of the part. In a circuit other parts change the value: lift one end of the part if you can.

To subtract the resistance of the leads from a small resistance, hold the two tips together and press Trigger:
later readings are the difference to this one. This does not work with AC, nor while the reading is held.

## Watch a reading

| key | use it to |
|---|---|
| Run/Stop | hold the reading |
| Return | show minimum, maximum and average, and hide them; Down starts them again |
| Measure | choose the next range yourself, when Auto goes to and fro between two |
| Save | write the readings to a log on the drive; press it again to stop. Leaving the multimeter ends the log too |

Minimum, maximum and average go on while the reading is held.
If a voltage or current was beyond the range, the maximum (below zero the minimum) reads OL and the average is empty until you press Down.

The log is the file `LOG<n>.CSV`. The number and the time between two rows are File no. and Interval of the scope screen:
there press Save, F3 (File), F1 (Type) until it reads Log csv, and set them before you start.

Each row has five columns: elapsed seconds, reading, unit, range and function, for example `12.000,1.234,V,Auto 2V,DC V`.
While the screen shows REL, the function ends in ` REL`. While the reading is held, each row repeats it.

The log ends by itself at 1 MB, at 1s after about 6 to 9 hours, or earlier when the drive has less room. For a night choose 10s or 60s.

How the log reaches your PC: [Saving and the PC](saving.md).
