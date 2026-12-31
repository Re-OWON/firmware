# PC interface

With the USB cable connected the scope is three things to the PC: a serial port, a USB instrument (USBTMC) and a drive.

## Commands

The serial port and the USB instrument take the same SCPI commands and give the same answers.

| | Serial port | USB instrument |
|---|---|---|
| On Linux | `/dev/ttyACM0` or the next free number | `/dev/usbtmc0` |
| A message | one line; it starts with `*` or `:` | one line |
| Longest message | 288 characters | 512 characters with the line end |
| A longer message | is dropped, the answer is `ERR line too long` | is dropped, `:SYSTem:ERRor?` reads `-363` |

A message with a `?` gets an answer. A command that the scope does not know gets none, and
neither does a query for the samples of a channel during a Wave csv save or Self-cal: `:SYSTem:ERRor?` reads the error.

A query for the samples of a channel waits for the next record: at a slow time base or without a trigger up to 60 s.
Give the read on the PC more time than that.

The commands are in [Remote control](reference.md#remote-control).

## Drive

The drive holds the saved pictures, records and logs: [Copy the files to the PC](saving.md#copy-the-files-to-the-pc).
