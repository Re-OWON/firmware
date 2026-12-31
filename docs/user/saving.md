# Saving and the PC

## Save a picture or a record

1. Press Save, F3 (File).

![The Save menu: F1 Setting, F2 Reference, F3 File](img/save-menu.png)

2. Press F1 (Type): Image bmp is the screen, Wave csv the record of one channel as numbers.
3. Choose a number from 1 to 8 with F2 (File no.). For Wave csv choose the channel with F3 (Source).
4. Press Save: F4 for Wave csv, F3 for Image bmp. The files are `IMAGE1.BMP` to `IMAGE8.BMP` and `WAVE1.CSV` to `WAVE8.CSV`.

After Run/Stop or a finished Single at a depth of 32K or 64K, Wave csv holds every sample. If the record was stopped before it was
complete, the file holds only the samples taken until then, and its first row is the first of them. In all other cases it holds the part on the
screen: where one point of the trace covers many samples, its row is the middle between their highest and lowest value, so the peaks are missing.
In a file of every sample with Acquisition Peak, the rows are the lowest and the highest value of each pair of samples in turn.
With Segments it holds the capture on the screen; the file does not say which one, so note its number.

Wave csv and Image bmp replace a file with the same number. An `IMAGE` file of another size, which is no picture of the scope, is kept: the scope says that it exists.
If the scope is switched off during a save, by the key, the timer or a low battery, the file of that save is not left.
If the power is cut, that file is damaged until you save it again, and it can hold old rows after the new ones. A log keeps its rows, but those of the last 10 seconds can be missing.

At `Drive full - not saved` nothing was written and an old file is kept. Delete files on the PC. The scope needs the room in one piece, so the note can come while the PC still shows free room.
A save can end with `Busy` while the PC copies a file onto the drive.
A save that has begun and then ends with `Busy`, `No data` or `Error` can leave no file with that number, not even the old one.
The scope does not save while its battery is low.
`USB host writing - retry` means that the PC wrote to the drive in the last 5 seconds. Wait a little and save again.

On the generator screen Save has only F3 (File no.) and F4 (Screenshot).

## Write the measurements over hours

1. Choose the values in Measure > Auto > Type.
2. Press Save, F3 (File), F1 (Type) until it reads Log csv.
3. Choose a free number with F2 (File no.): 1 is `LOG1.CSV`. A log never replaces a file; the scope says that the file exists.
4. Choose with F3 (Interval) how often the values are written: 1s, 10s or 60s.
5. Press F4 (Start). The same key, now Stop, ends the log.

The log writes the values that are on the screen. While the scope is stopped, it goes on with the last ones.
For a rise or fall time that the screen shows with `<`, it writes the number without the `<`: an upper bound.
The log ends when you change to the multimeter or the generator.
While a log runs, the scope does not switch itself off. The file grows to 1 MB at most, or less when the drive has less room in one piece: with
four values every second about 6 hours. Then the log ends with the note `Log full`. For a night choose 10s or 60s.
Stop the log before you copy it: until you do, the file on the PC is 1 MB long, with other bytes behind the last row.
The note `Log stopped` means that the drive could not be written, for example because the PC used it. The rows already written are kept.
The file can then be 1 MB long with other bytes behind the last row; the scope cuts them off when it is switched on again.

## Write the decoded frames over hours

1. Switch Decode on and check that the frames on the screen are decoded.
2. Press Save, F3 (File), F1 (Type) until it reads Decode log.
3. Choose a free number with F2 (File no.): 1 is `LOG1.CSV`.
4. Press F3 (Start). The same key, now Stop, ends the log.

The scope decodes at most 10 records a second, and of each record at most 32 items in the shown window. With a length of 32K or 64K it decodes only the part of the screen around the trigger: about a quarter of the screen at 32K and an eighth at 64K, more at some times per division. Frames between two records are missing in the file, also those of the about 5 seconds in which an image is saved. The first record after a changed setting is not decoded. A frame that ends after the decoded part is written without its last bytes and its check, an NEC frame only with its start.

Two rows of the file are no frames; the column Type names them, the column Data holds a number. `Lost`: so many frames of a record were not written. `List full`: the record held 32 items or more, the rest is missing.

Data is in the Format of the Decode menu, with ASCII as hex. The file does not say which, so 41 can be hex or decimal; `DECODE.CSV` is the same.

A decode log fits a slow bus, for example a sensor that reports once a second. Times between two records are right to about 0.1 s.

The file grows to 1 MB at most, about 35 000 short rows, or less when the drive has less room in one piece: at 4 rows a second about 2.4 hours, at steady traffic under 2 minutes. Then the log ends with the note `Log full`.

A decode log needs a running scope with Decode on. Otherwise Start shows a note: `Decode off`; `No decode` when Acquisition is Peak, an input of the bus is off or the timebase is too slow for the bus; `Scope stopped`; or `Roll mode`. A change to a rolling timebase ends a running decode log. After Run/Stop or with Decode off it stays open but gets no rows until the scope runs with Decode on again; Stop in the menu ends it.

## Copy the files to the PC

1. Connect the USB cable. The scope appears as a drive.
2. Copy the files, eject the drive on the PC, then pull the cable.

A file saved while the drive is open on the PC does not show there, and the PC can then no longer write to the drive. Eject the drive and plug the cable in again.

The drive has been tested with Linux only, not with Windows or macOS.

## Keep your settings

1. Press Save, F1 (Setting), and choose a place from S1 to S8 with F1 (Target).
2. F2 (Save) stores the settings, F3 (Call) brings them back.

These are not stored: Math and its low-pass, FFT, Bode, Trend, Stats and All of Show, Hold, Segments, the decode list and the generator, which keeps its settings when you call others.

## Compare with an earlier trace

1. Press Save, F2 (Reference). Choose the channel with F1 (Source) and a place from R1 to R4 with F2 (Target). With the FFT on, Source CH2 saves the spectrum.
2. Press F4 (Save): the trace is stored and shown. F3 (Display) hides it and shows it again. After a restart it is hidden until you press F3 (Display).

The line at the upper left, for example `R1 CH1 1.00V 500μs`, gives the scales of the reference. They do not follow the channel.

A saved spectrum is drawn only over a spectrum with the same start, frequency per division and level scale. Otherwise its line reads, for example, `R1 hidden 50.0kHz/div`; set the FFT as it was at the save to see it again.

## When the PC must repair the drive

While the scope runs and `SYSTEM/TABLE.BIN` is on the drive, the PC can neither format the drive nor change that file, which holds calibration values.

If a power cut during a save took free room from the drive, eject the drive and check it on the PC while the scope runs: on Linux the check turns the lost room into files such as `FSCK0000.REC`, which you delete.
After a refused change the PC can write nothing more until you eject the drive and plug the cable in again; the steps below are only for a check that ends in write errors, and for a format.

1. Press System, F2 (System), F3 (Unsafe drive), and F3 again to confirm. The scope saves nothing from now on.
2. Check the drive on the PC, or format its partition as FAT, and eject it. Keep the partition and the partition table as they are: the protection of the files against a power cut needs them. A format also erases the settings, S1 to S8, the references and the Self-cal.
3. Press System, F2 (System), then F3 twice: the scope restarts.
4. If the scope says that `TABLE.BIN` is missing or changed, use System > Restore (F3 on page 2).
5. After a format, disconnect both inputs and run Self-cal (page 2 of the same menu).

To control the scope from a PC, see [remote control](reference.md#remote-control).
