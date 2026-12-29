# Saving and the PC

![The Save menu](img/save-menu.png)

## Save a picture or a record

1. Press Save, F3 (File).
2. Press F1 (Type): Image bmp is the screen, Wave csv the record of one channel as numbers.
3. Choose a number from 1 to 8 with F2 (File no.). For Wave csv choose the channel with F3 (Source).
4. Press F4 (Save). The files are `IMAGE1.BMP` to `IMAGE8.BMP` and `WAVE1.CSV` to `WAVE8.CSV`.

Wave csv and Image bmp replace a file with the same number, so choose a new number for each one you want to keep.
The scope does not save while its battery is low.

On the generator screen, Save has only the screenshot.

## Write the measurements over hours

1. Choose the values in Measure > Auto > Type.
2. Press Save, F3 (File), F1 (Type) until it reads Log csv.
3. Choose a free number with F2 (File no.): 1 is `LOG1.CSV`. A log never replaces a file; the scope says that the file exists.
4. Choose with F3 (Interval) how often the values are written: 1s, 10s or 60s.
5. Press F4 (Start). The same key, now Stop, ends the log.

The scope switches itself off after some time. For a long log set System > System > Shutdown to Unlimited.

## Copy the files to the PC

1. Connect the USB cable. The scope appears as a drive with the saved files.
2. Copy the files.
3. Eject the drive on the PC, then pull the cable.

The drive has been tested with Linux only, not with Windows or macOS.

## Keep your settings

1. Press Save, F1 (Setting), and choose a place from S1 to S8 with F1 (Target).
2. F2 (Save) stores the settings, F3 (Call) brings them back.

These are not stored: Math and its low-pass, FFT, Bode, Trend, Stats, Hold, Segments and the decode list.

## Compare with an earlier trace

1. Press Save, F2 (Reference). Choose the channel with F1 (Source) and a place from R1 to R4 with F2 (Target).
2. Press F4 (Save), then F3 (Display) for On. The stored trace stays on the screen beside the live one.

## When the PC must repair the drive

While the scope runs, the PC can neither format the drive nor change `SYSTEM/TABLE.BIN`, which holds calibration values.

1. Press System > System > Unsafe drive, and the same key again to confirm. The scope saves nothing from now on.
2. Check or format the drive on the PC, and eject it.
3. Press Unsafe drive twice again: the scope restarts.
4. If the scope says that `TABLE.BIN` is missing or changed, use System > Restore (page 2).

To control the scope from a PC, see [remote control](reference.md#remote-control).
