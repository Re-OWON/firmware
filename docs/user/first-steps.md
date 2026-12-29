# First steps

This firmware replaces the original one of the OWON HDS307S and runs on no other model. It has been installed on one scope so far. Its menus
are in English. More in [known limits](limits.md).

To install the firmware, update it or go back to the original one, follow the
[installation page](https://github.com/Re-OWON/installer/blob/HEAD/INSTALL.md). A release file that you copy to the drive of
the scope is not installed.

## The three instruments

The Mode key goes from the oscilloscope to the multimeter, then to the generator, and back. The generator output stays as you set it when
you leave its screen.

## The screen

![The oscilloscope screen with the Measure menu open](img/menu.png)

- **Top line:** the trigger state, the sample rate, the record length, the place of the screen in the record, the trigger position, the battery.
- **Marks at the edge:** left, the zero line of each channel; right, the trigger level; top, the trigger point.
- **Boxes at the bottom:** volts per division of channel 1 and 2, time per division (H) with the acquisition mode, and the trigger level.

## Menus

The keys CH1/CH2, HOR, Measure, Trigger, Save and System open a menu. F1 to F4 act on the four fields at the bottom. A field with a choice
goes to its next value at each press. "Page 1/2" on F4 opens the next page. Return goes back.

With no menu open, F1 to F4 choose the box above them (channel 1, channel 2, time, trigger) for the arrow keys. A second press opens its menu.

"Default", "Factory", "Self-cal", "Unsafe drive" and "Restore" ask first: press the same key again.

An open menu closes by itself; System > Display > Menu time sets after how long (5 to 60 s).

## Arrow keys

The arrow keys act on what you opened last.

| open | Up / Down | Left / Right | both together |
|---|---|---|---|
| a channel | vertical position | volts per division | Up + Down: position to the centre |
| HOR | time per division | trigger position | |
| Trigger | trigger level | trigger position | Up + Down: level to the middle of the signal |
| Measure > Cursor | the chosen line | the chosen line | Up + Down: line to the centre |
| Measure > FFT | reference level | start frequency | Up + Down: level to its default; Left + Right: start at 0 Hz |

Left + Right together put the trigger position to the centre, except in the FFT.

Held keys repeat; for position and level the steps then become larger.

## System menu

- **Display:** brightness, the time until the light goes off, menu time, Auto dim (a darker light on battery).
- **System:** the time until the scope switches itself off (10, 30, 60 min or never), About, and "Unsafe drive" (see [Saving](saving.md)).
- **Self-cal** (page 2): disconnect both inputs first. Any key cancels it and keeps the old calibration.
