# Install the Re:OWON firmware, update it, repair it, and the way back

There is one way for all four: the RAM loader. It is a small program that a PC sends into the scope's memory over USB. It runs
there without being installed, reads the scope's flash chips into a backup folder on the PC, and writes them.
For a developer: [17-dualboot-mcu.md](17-dualboot-mcu.md), section "RAM loader".

**State.** No write by the loader has been made on a scope yet. Reading has: two runs read all three chips of a scope with
the original firmware, and every checksum was right. Everything below about writing and about power cuts describes the program
and its tests on a PC, not an experience.

**The PC tool for users is planned, not built yet:** a web page (for a browser with Web Serial, such as Chromium) and a command
line tool, `reowon.mjs`, both on the same JavaScript code. The authors use a tool of their own toolchain, which is not
published. Until the planned tool is there, this page tells you what the steps are and what they risk; it has no commands to type.

## What you need

- an OWON HDS307S. For the first install: original firmware V8.8.2 (System key, System, About); the start of the loader is made
  for this version only. The loader replaces only the one original bootloader it knows and refuses any other
- the charger connected the whole time, and a battery reading of 3.5 V or more: the loader refuses to write below it
- a PC with a USB cable, and about 11 MB of room for each backup

## The backup

Every write needs a backup first, and the loader checks that you have it: it writes nothing until the PC has proven that it read
the whole internal flash.

The backup folder holds `internal.bin` (512 KB), `option.bin`, `drive.bin` (8 MB), `fpga.bin` (2 MB) and, written last,
`manifest.json`. A folder without `manifest.json` is no backup.

**Keep the first backup, made while the original firmware is still on the scope, in two places.** It holds the original
firmware, the original bootloader, the original FPGA image and the factory calibration of this one scope. The way back needs it.
**Without it there is no way back**, and the backup of another scope does not replace it.

## Install

1. Connect the charger and the USB cable. Start the loader from the original firmware over its USB serial port
   ([50-stock-ram-launch.md](50-stock-ram-launch.md)). The scope's usual USB devices disappear from the PC and a serial port
   "HDS307S loader" appears.
2. Take the backup (above) and copy the folder to a second place.
3. Write, in one run of the PC tool: our bootloader, our firmware, our FPGA image into slot B (the failsafe copy) and then into
   slot A (the one the scope loads at power-on). Do not switch off and do not unplug the charger.
4. Reset the scope. The new firmware starts. The note `Settings format changed - factory settings` is normal once.

The scope does not show the progress; the PC does. The factory calibration is never written.

## Update

1. The scope runs the Re:OWON firmware, the charger and the USB cable are connected. The PC tool sends the loader over the
   firmware's serial port. The screen shows "Starting the RAM loader", then the port "HDS307S loader" appears.
2. Take a backup into a new folder.
3. Write the new firmware and FPGA image. The loader writes only what differs and reads back what it wrote.
4. Reset the scope.

The scope runs the loader until you reset it or switch it off with the power key. After 30 minutes without a request
the loader switches the scope off.

The drive that the running firmware shows on the PC is for your files (recordings, screenshots, settings). A firmware file copied
to it is not installed.

## Repair: the firmware does not start

The bootloader opens a serial port for the loader when

- there is no valid firmware (a write was cut), or
- the firmware hung at three starts in a row (about 20 s each), or
- you hold the System key while you switch the scope on (not tried on a scope yet).

The screen stays dark. On the PC a serial port with the USB id 5345:1237 appears. Send the loader to it, then go on as in
"Update", from step 2. The power key switches the scope off. There is no access to single files on the drive in this state; the
backup still reads the whole drive as one image.

## The way back to the original firmware

The loader can write the original firmware back from **this scope's own first backup**; no file from OWON is needed. This part of
the loader is written and tested on a PC only, and no PC tool drives it yet: it comes with the planned tool.

1. Copy what you want to keep from the scope's drive to the PC: the original firmware may format the drive.
2. Start the loader (as in "Update" or "Repair") and take a new backup.
3. The tool sends three parts of the first backup, always in this order: the FPGA image of slot A, the original firmware, the original
   bootloader.
4. Reset the scope: the original bootloader starts the original firmware.

Slot B of the FPGA chip keeps our image. The factory calibration was never written, so it is still in place.

## When something is cut

**The USB cable is out, or the PC stops; the scope keeps its power.** The loader stays up. Plug in again and run the same
step again: the loader skips what is already right.

**The power is cut** (empty battery, a held power key). Start the loader again and repeat the step from its beginning.
What the scope does until then:

| Cut during | The scope afterwards | What to do |
|---|---|---|
| backup, or any check before a write | as before | start again |
| firmware | dark screen, the bootloader's port 5345:1237 | start the loader over this port, write again |
| FPGA image, slot A | no FPGA image in slot A: the screen may stay dark | see below |
| bootloader | the old bootloader, the firmware directly, or the new bootloader | write the bootloader again; two short moments need an SWD probe, see below |
| drive | files on the drive may be damaged | write the drive again, or format it from the PC |
| way back, FPGA image | as "FPGA image, slot A" | see below, then all three parts again |
| way back, original firmware | dark screen, the bootloader's port 5345:1237 | start the loader over this port, all three parts again |
| way back, original bootloader | the original firmware, started directly | start the loader from it, all three parts again; the same two short moments |

**Two short moments need an SWD probe.** In every write of a bootloader, the install and the way back included, the first page of
the flash is erased and written twice, about a tenth of a second each. A cut inside one of them leaves a scope that does not start
at all. It needs the opened case and a debug probe.

**A cut in the FPGA image.** The loader needs no FPGA image, so it can write the image again. Hold the System key at power-on to get
the bootloader's port. Not proven: an FPGA without an image may disturb the connection to its own memory chip, and the loader
then refuses to write. Holding the Save key at power-on is meant to load the copy in slot B (not tried with our bootloader). If nothing
of this helps, a flash clip on the FPGA's memory chip or the FPGA's JTAG is needed.

## What you give up

Against the original firmware's own update:

- an update needs a PC with the tool; a file manager and the scope's menu are not enough
- the scope shows no progress and no battery text while the loader runs
- when the firmware does not start, the files on the drive cannot be opened from the PC, only read as one image
- the first install does not go through the original update menu; it depends on starting the loader from the original firmware
- there is no way back without the PC tool, and none without the first backup of this same scope
