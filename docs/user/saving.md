# Saving, USB and remote control

## Save menu

- **Setting:** eight places, S1 to S8. "Save" stores the settings, "Call" brings them back. Math, Hold, Segments and Trend are not stored.
- **Reference:** four stored traces, R1 to R4, to compare with the live trace.
- **File:** "Wave csv" (the record of one channel), "Image bmp" (the screen) or "Log csv" (the measurements every 1, 10 or 60 s), with a number from 1 to 8.
  Saving under a used number replaces the file.

On the generator screen, Save has a screenshot. On the multimeter screen, Save is the log. The scope does not save when the battery is low.

## The drive on the PC

Over USB the scope is a drive with the saved files. Eject it on the PC before you pull the cable.

While the scope runs, the PC can neither format the drive nor change `SYSTEM/TABLE.BIN`, which holds calibration values. For a check or a format of the drive use
System > System > Unsafe drive. The scope then saves nothing until it restarts; press "Unsafe drive" twice again to restart it.
If `TABLE.BIN` is missing or changed after that, System, page 2, has "Restore".

## Remote control

The scope takes SCPI commands over USB (USBTMC, USB ID 5345:1235). The command set follows that of the original firmware, with additions. Some examples:

| command | does |
|---|---|
| `:CH1:SCALe 1` | channel 1 to 1 V per division |
| `:HORizontal:SCALe?` | asks for the time per division |
| `:FUNCtion:FREQuency 1000` | generator to 1 kHz |
| `:SYST:ERR?` | reads the last error |

## Known limits

- The firmware is only for the HDS307S. It has been installed on one scope so far.
- The menus are in English only.
- The FFT always uses 16K points and does not run while the trace rolls; stop to see it.
- SPI is decoded without chip select.
- The drive has been tested with Linux only, not with Windows or macOS.
