# Install the Re:OWON firmware, and the way back

Nothing in this file has been tried on a scope yet: the steps follow the code, and the screens are what the code draws.

This is for an OWON HDS307S that still runs the original firmware. You replace the original firmware, its FPGA image and its
bootloader. Read the section on power cuts before you start. For a developer: [17-dualboot-mcu.md](17-dualboot-mcu.md),
section "Install and way back".

## What you need

- original firmware V8.8.2 on the scope (System key, System, About). Other versions are not tested: the vendor's manual says that an
  update must have a higher version, ours says V8.8.2, and V8.8.2 itself accepts that
- the scope, with the charger connected for the whole install, and a full battery
- a PC with a USB cable
- the release files `Scope.upp` and `REOWON.UPP`, and for the way back `RESTORE.UPP` (a copy you keep)
- for the way back only: the original firmware's own update file for the HDS307S, from OWON. We do not supply it and never
  will. Download it now and keep it, so that you can go back later
- free room on the scope's drive (see step 1)

## Background: why this flow is the only one (SERIAL-STAGE research)

Research into whether the install above could be driven entirely from the host, over USB serial/SCPI, found no
shortcut: the manual steps below are the only way in as of this writing.

- **No stock SCPI command writes a drive file.** The original firmware's SCPI tree has no command that puts a file onto
  the scope's drive. The only lever that gets a host closer to automating step 1 is `:PRACTISE:KEYSET`, which
  switches the scope into its drive (MSC) mode the same way the System-key menu path does; a host still has to write
  the two files itself afterwards, and the user still power-cycles by hand (steps 2-3 below stay as written).
  Checked in emulation: 5/5 install-flow checks and 19/19 KEYSET checks passed. emulation only (confirmed at the
  FACTORY-IMAGE install).
- **The fresh-stock install already writes FPGA slot B first**, the fail-safe order the "Power cuts" section (item
  4) below assumes; no change to the installer was needed for that. emulation only (confirmed at the FACTORY-IMAGE
  install).
- **There is no safe way to write the bootloader directly over the serial link.** The `Scope.upp` path in steps 3-4
  below (the stock bootloader flashes our installer into the app area, which then replaces the bootloader) is the
  only way in; writing the bootloader directly over serial was ruled out as unsafe. In the research, a reboot with
  no SWD probe available was modelled as a USB-port power toggle (the host turning the port's own power off and on),
  the same effect as a power-key press. emulation only (confirmed at the FACTORY-IMAGE install).

## Install

1. **Make room.** Connect the scope to the PC. If the drive does not show up: System key, F4 (next page), F1, pick MSC.
   Copy off what you want to keep. The scope writes a backup file of about 56 KB on the drive and needs that much free,
   unbroken space. The safe way: delete all files on the drive. If the scope later says that it cannot use the drive, or the
   room is still missing, format the drive from the PC with the file system and the allocation size it offers (quick
   format). A delete or a format erases the scope's saved settings and recordings.
2. **Copy two files** to the drive: `Scope.upp` and `REOWON.UPP`. Eject the drive on the PC. Keep your own second copy of
   both files on the PC: the scope deletes `Scope.upp` while it installs, also when it refuses it.
3. **Arm the update.** On the scope: System key, System, then Upgrade (on the second page of that menu). Confirm as the
   screen asks. Switch the scope off and on.
4. **Wait.** The screen is dark for a while and the scope restarts by itself. Do not press keys and do not unplug anything.
   Expected: a few minutes, not measured yet. In this time the scope writes the backup, replaces its bootloader, installs the
   new firmware and writes the new FPGA image. When the FPGA image of the scope is already ours, you see a page with
   "Writing the FPGA image, part 1 of 2", then "part 2 of 2" with a percent bar, and the red line "Do not switch off, leave
   the charger in". At the end the page says "Update done, the scope switches off", then it switches itself off. With the
   original FPGA image the screen may stay dark during the whole step: that is expected, wait for the switch-off.
5. **Switch on.** The new firmware starts. One note on the screen, `Settings format changed - factory settings`, is normal
   once.
6. **Keep the backup.** Connect the scope to the PC. On the drive you find `STOCKBL.BIN` (about 52 KB). Copy it to the PC and
   keep it with the vendor's update file: the way back needs it. Copy `SYSTEM/CALIB.BIN` to the PC too: it is a copy of this
   scope's factory calibration, for a repair. `Scope.upp` and `REOWON.UPP` are gone from the drive.

How you see that it worked: System key, System, About shows the new firmware version (not the original one), `STOCKBL.BIN` is on
the drive, and the scope runs as before with the new menus.

## The way back

You need `STOCKBL.BIN` (step 6), the vendor's own update file `Scope.upp` from OWON, and `RESTORE.UPP`.

**No `STOCKBL.BIN`? Do not start.** Only the install above writes this file. A scope that got the Re:OWON bootloader over the
debug connector (the developer way) has none, and the way back would leave it without firmware. It has to be made first, from
a dump of that scope's internal flash taken while it still had the original bootloader.

1. Copy everything you want to keep from the scope's drive to the PC (recordings, screenshots, settings), and the file
   `SYSTEM/CALIB.BIN` in any case: it is a copy of this scope's factory calibration. The original firmware formats the
   drive when it starts for the first time.
2. Connect the charger. Copy to the scope's drive: `STOCKBL.BIN`, the vendor's `Scope.upp`, and `RESTORE.UPP` **renamed to
   `REOWON.UPP`**. Keep a second copy of all three on the PC. The release has a file named `Scope.upp` too: do not take
   that one, the way back refuses it. The vendor's file is about 1.2 MB, ours is much smaller.
3. System key, System, Upgrade, confirm, switch off and on.
4. Wait with the screen dark. The scope writes the original bootloader back and restarts. The original bootloader then
   installs the vendor's file (original firmware and FPGA image) and the scope starts with an
   empty drive. The original bootloader does not keep the scope switched on through this restart, so it can switch itself
   off here: when the screen is still dark after 5 minutes, press the power key once, as for switching on, and wait again.

The factory calibration survives the way back. The original firmware does rewrite the memory behind the calibration record
with its own working data, each time it stores these pages. A `CALIB.BIN` from before the way back can hold other bytes
there; its calibration record is still the right one, so keep that file.

The Re:OWON firmware is replaced by the restore program first; only then are `STOCKBL.BIN` and the vendor file checked. When
one of them is missing, damaged or the wrong one, the bootloader stays as it is, but the scope has no firmware: see "Way back, the rescue
drive appears" below. When the original bootloader refuses the vendor's file (wrong model, damaged), that file is deleted
from the drive like every update file. The screen stays dark and there is no menu: connect USB, copy the vendor's `Scope.upp`
to the drive that appears and wait 3 seconds. The scope restarts and tries again.

## Backup and put-back with the RAM loader

For a scope that already runs the Re:OWON firmware. The RAM loader is a small second program that the firmware starts from the
PC. It reads the scope's three flash chips into a folder on the PC, and writes the firmware, the FPGA image and the drive
back. Its source is in `ramloader/`; the PC tool belongs to the authors' toolchain and is not published yet. Developer view:
[17-dualboot-mcu.md](17-dualboot-mcu.md), section "RAM loader".

**What has been tried:** reading. Two runs read all three chips of a scope with the original firmware, and every checksum was
right. **Not yet run on a scope:** the start from the Re:OWON firmware (step 1) and everything that writes (step 3), so
the parts about writing and about cuts describe the program, not an experience. **Open:** the first install of the
Re:OWON firmware through the loader. Until that is decided, install as described above.

You need the charger connected, a battery reading of 3.5 V or more (the loader refuses to write below it), the USB cable, and
a PC folder with room for about 11 MB for each backup.

1. **Start the loader.** The scope runs the firmware, the cable is connected. The PC tool sends the loader image to the scope
   over the firmware's serial console. The screen shows "Starting the RAM loader", the scope's usual USB devices
   disappear from the PC, and a serial port "HDS307S loader" appears. This is not a restart: the scope runs the loader until you reset it,
   or until it has had no request for 30 minutes (then it switches itself off).
2. **Take the backup.** Name a new folder. The tool reads the internal flash, its option bytes, the drive and the FPGA chip, reads
   each once more, and compares the loader's own checksum with the stored bytes. The folder holds `internal.bin` (512 KB),
   `option.bin`, `drive.bin` (8 MB), `fpga.bin` (2 MB) and, written last, `manifest.json`. A folder without
   `manifest.json` is no backup. Keep the folder.
3. **Put back or write.** The tool writes to the scope only after a backup was proven to the loader: you name the backup folder in
   every writing command. It writes the firmware and the FPGA image of a `REOWON.UPP` (`update`), the drive from
   `drive.bin` (`write drive`), the bootloader (`boot`), the failsafe slot only when you say so (`--unfreeze`). It writes only what differs and reads
   every unit back. The loader writes images of ours: it refuses an FPGA image of the original firmware.
4. **Leave.** Reset or switch the scope off with the power key; it starts the firmware again.

A cut during these steps:

- **USB cable out or the PC stops during the backup or a read:** nothing was written. The tool reconnects by itself twice; if it
  stops, plug the cable in again and run the same command. Take the backup again in a new folder.
- **Cable out during a write:** the loader stays up. Plug in again and run the same command with the same backup folder: the
  tool proves the backup again and the loader skips every unit that is already right. If the scope was switched off or reset in
  between, the loader is gone with what it remembered: the firmware or the FPGA image may be incomplete, see the next point.
- **Power cut (battery, charger) during a write of the firmware:** the firmware is not valid until its record is written, which
  is last. The scope starts with a dark screen; connect USB, the rescue drive appears, copy `REOWON.UPP` to it and wait 3 seconds
  (as in "When a step is refused").
- **Power cut during the write of the FPGA image:** the same moment as item 4 of "Power cuts" (about a minute): a scope with
  no valid FPGA image in slot A, with the same repair (flash clip or the FPGA's JTAG).
- **Power cut during a write of the bootloader:** the scope starts with the old bootloader, straight into the firmware, or with
  the new bootloader. In two moments of about 0.1 s each it does not start at all any more and needs an SWD probe.
- **Power cut during a write of the drive:** the drive may be damaged. Format it from the PC when it shows up, or put
  `drive.bin` back.

## When a step is refused

The scope shows no message of its own in these steps. A refusal looks like this: the screen stays dark, and when you connect
USB a drive appears on the PC all the same (the rescue drive; its USB device name is "HDS307S rescue"). Nothing below the
installer's own area was changed. Hold the power key to switch the scope off.

- **Install, the rescue drive appears.** Most likely there is not enough free room for `STOCKBL.BIN`, or an
  older `STOCKBL.BIN` is in the way: copy that one to the PC and delete it on the drive. Delete files or format the drive
  from the PC (step 1), then copy your second copy of `Scope.upp` to this drive, wait 3 seconds, and the scope
  restarts and tries again. If the drive appears again, the scope's original bootloader is not one this installer knows:
  do not try again. Copy the vendor's own `Scope.upp` instead, as in the way back; the scope goes back to the original
  firmware.
- **Install, no `Scope.upp` is installed at all** (the scope starts as before with the original firmware): the original
  firmware refused the file. It may also have formatted the drive: copy both files, `Scope.upp` and `REOWON.UPP`, again and
  arm again.
- **After the restart the rescue drive appears and the screen stays dark.** The new firmware was not installed:
  `REOWON.UPP` is missing or refused. Copy a good `REOWON.UPP` to the drive and wait 3 seconds.
- **FPGA page ends with an error note** (the firmware runs, the FPGA image is not written): leave the charger in and switch
  on again. The firmware tries again with the file that is still on the drive. If the battery was low it writes only when it
  is above 3.4 V.
- **Way back, the rescue drive appears.** `STOCKBL.BIN` or the vendor's `Scope.upp` is missing or damaged, or the `Scope.upp`
  on the drive is the one of the Re:OWON release. Copy the right
  files to the drive and wait 3 seconds. Without them, copy the firmware's own `REOWON.UPP` (the one of the install) to the
  drive instead: the scope goes back to Re:OWON.

## Power cuts

Cutting the power (battery empty, unplugged charger with a flat battery, a held power key) is harmless in almost every moment:
switch on again and the step goes on or starts over. There are four moments in which a cut leaves a unit that does not
start and needs a repair tool (an SWD probe, or for the last one a flash clip on the FPGA's memory chip). They are short.

1. **The original bootloader writes the new firmware** (start of step 4; in the way back, the end). It switches the update off
   before it starts, so a cut leaves half a program and no second try. Every vendor update has this moment. SWD probe.
2. **The same original bootloader, at its end, rewrites the scope's identity and calibration** (the last few pages of
   the internal memory). Every vendor update has this too. A cut here can erase the serial number and the factory
   calibration of the scope. SWD probe, and a copy of the calibration: Re:OWON keeps one on the drive as
   `SYSTEM/CALIB.BIN`, but the original firmware formats the drive, so copy that file to the PC (step 6 and the way back).
3. **The bootloader swap**, twice per direction, about a tenth of a second each: the moment the first page of the bootloader is
   rewritten. SWD probe.
4. **The write of the new FPGA image** (page "part 2 of 2", about a minute). A cut here leaves a scope with no FPGA image.
   Flash clip on the FPGA's memory chip, or the FPGA's JTAG. During this time the power key and the auto power-off do
   nothing, and the page asks you to leave the charger in.

A cut at any other time, including during the backup, the write of the new firmware by our bootloader and part 1 of 2 of the
FPGA image: switch on again, wait.
