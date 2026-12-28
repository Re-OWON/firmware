# Install the Re:OWON firmware, update it, repair it, and the way back

There is one way for all four: the RAM loader. It is a small program that a PC sends into the scope's memory over USB. It runs
there without being installed, reads the scope's flash chips into a backup folder on the PC, and writes them.
For a developer: [17-dualboot-mcu.md](17-dualboot-mcu.md), section "RAM loader".

Two PC programs do this, on the same JavaScript code:

- **the page**, "Re:OWON installer": `toolchain/flash/ramloader.html`, for the backup, an update and the way back;
- **the tool**, `toolchain/flash/reowon.mjs`, a command line program: the same, and also the start of the loader and the first
  install.

**State.** Neither of the two has been used with a scope yet; they are tested on a PC, against the loader's own code and a model of
it. No write by the loader has been made on a scope either. Reading has: with an older program of the authors, two runs read all three
chips of a scope with the original firmware, and every checksum was right. Everything below about writing and about power cuts
describes the programs and their tests, not an experience.

## What you need

- an OWON HDS307S. For the first install: original firmware V8.8.2 (System key, System, About); the start of the loader is made
  for this version only. The loader replaces only the one original bootloader it knows and refuses any other
- the charger connected the whole time, and a battery reading of 3.5 V or more: the loader refuses to write below it
- a PC with a USB cable, and about 11 MB of room for each backup
- for the page: a current desktop browser that offers Web Serial, such as Chromium. For the tool: Node.js 20 or newer
- the release file, `REOWON.UPP`. It is not in this source tree. This one file holds all that an install or an update needs: the
  loader, the bootloader, the firmware and the image of FPGA slot A. Use it with the page and the tool of the same release: they
  accept only the one loader that belongs to them (its checksum is in `toolchain/flash/ramloader.pin`)

**The page is not complete yet.** It takes the firmware and the FPGA image out of `REOWON.UPP`, but not the loader and the
bootloader. Start the loader and do the first install with the tool. The backup, a later update of the firmware and the way back
work with either.

## Start the page or the tool

**The page.** Open `toolchain/flash/ramloader.html` in the browser, from the disk; the `rl_*.js` files must lie beside it, and the
two files it loads to start the loader on the original firmware, `../ramlaunch/stock_stream.js` and `../ramlaunch/stock_web_transport.js`,
in the folder `toolchain/ramlaunch/` next to `toolchain/flash/`. It loads nothing from a server and sends nothing anywhere. It has four cards, "Connect the scope", "Back up the scope", "Install"
and "Back to the original firmware", and always names the next step.

**The tool.** Once, in the directory `toolchain/`, fetch the one package it needs (the serial port):

    npm ci

Then, in `toolchain/flash/`:

    node reowon.mjs --help

prints every command. `node reowon.mjs status` tells what the loader says about itself and the scope. Exit code 0 = done, 1 = a
failure or a stop, told in one sentence, 2 = a wrong command line.

## The backup

Every write needs a backup first, and the loader checks that you have it: it writes nothing until the PC has proven that it read
the whole internal flash.

Page: "Back up into a folder…", or "Download the backup files" in a browser that cannot save into a folder. Tool:

    node reowon.mjs backup DIR

The backup folder holds `internal.bin` (512 KB), `option.bin`, `drive.bin` (8 MB), `fpga.bin` (2 MB) and, written last,
`manifest.json`. A folder without `manifest.json` is no backup. After the firmware or the bootloader was written, a backup is out of
date: the next write needs a new one, in another folder.

**Keep the first backup, made while the original firmware is still on the scope, in two places.** It holds the original
firmware, the original bootloader, the original FPGA image and the factory calibration of this one scope. The way back needs it.
**Without it there is no way back**, and the backup of another scope does not replace it.

## Install

Steps 1 and 3 need the tool. In the commands, `REOWON.UPP` is the path of the release file and `DIR` a folder for the backup.

1. Connect the charger and the USB cable, then start the loader. Page: press "Connect" and choose the scope; it reads "The scope
   runs the original firmware", so choose the "Loader file" and press "Start the loader"; when the page asks for it, press
   "Connect" once more, because the loader is a new port. Tool: `--dry` checks the file and names the port, and sends nothing:

       node reowon.mjs start REOWON.UPP --dry
       node reowon.mjs start REOWON.UPP

   The scope's usual USB devices disappear from the PC and a serial port "HDS307S loader" appears. How the original firmware
   takes the loader: [50-stock-ram-launch.md](50-stock-ram-launch.md).
2. Take the backup (above) and copy the folder to a second place.
3. Write the release file. `DIR` is the backup of step 2:

       node reowon.mjs install REOWON.UPP --backup DIR

   The order is always: bootloader, firmware, FPGA slot B (only when you give a file for it), FPGA slot A (the image the scope
   loads at power-on). Do not switch off and do not unplug the charger.
4. The scope restarts by itself and the new firmware starts. The note `Settings format changed - factory settings` is normal once.

FPGA slot B is the frozen fallback copy. It is written only with a file of its own and its switch: "Allow writing FPGA slot B" on
the page, `--fpga-b FILE --unfreeze` in the tool.

The scope does not show the progress; the PC does. The factory calibration is never written.

## Update

1. The scope runs the Re:OWON firmware, the charger and the USB cable are connected. Start the loader with the tool:

       node reowon.mjs start REOWON.UPP

   The screen shows "Starting the RAM loader", then the port "HDS307S loader" appears.
2. Take a backup into a new folder. Page: press "Connect" and choose the port "HDS307S loader" first.
3. Tool, with the same command as for the first install:

       node reowon.mjs install REOWON.UPP --backup DIR

   A bootloader that the scope has already is not written again. Page: choose `REOWON.UPP` as the "Update file", press "Install";
   it leaves the bootloader as it is.
4. After the tool the scope restarts by itself. After the page switch the scope off and on.

The scope runs the loader until you reset it or switch it off with the power key. After 30 minutes without a request
the loader switches the scope off.

The drive that the running firmware shows on the PC is for your files (recordings, screenshots, settings). A firmware file copied
to it is not installed.

## Repair: the firmware does not start

The bootloader opens a serial port for the loader when

- there is no valid firmware (a write was cut), or
- the firmware hung at three starts in a row (about 20 s each), or
- you hold the System key while you switch the scope on (not tried on a scope yet).

The screen stays dark. On the PC a serial port with the USB id 5345:1237 appears; this is the rescue mode. The tool finds it by
itself and starts the loader over it with the same command. Go on as in "Update", from step 1. The power key switches the scope
off. There is no access to single files on the drive in this state; the backup still reads the whole drive as one image.

## The way back to the original firmware

The page and the tool can write the original firmware back from **this scope's own first backup**; no file from OWON is needed.
This part is tested on a PC only.

1. Copy what you want to keep from the scope's drive to the PC: the original firmware may format the drive.
2. Start the loader (as in "Update" or "Repair") and take a new backup.
3. Page: in the card "Back to the original firmware" choose the folder of the first backup, taken before the first install,
   confirm the risk and press "Write the original firmware". Tool, with ORIGINAL_DIR = that first backup and DIR = the new one of
   step 2:

       node reowon.mjs restore ORIGINAL_DIR --backup DIR

   Both send three parts of the first backup, always in this order: the FPGA image of slot A, the original firmware, the
   original bootloader.
4. Switch the scope off and on: the original bootloader starts the original firmware.

Slot B of the FPGA chip is not changed. The factory calibration was never written, so it is still in place.

## When something is cut

**The USB cable is out, or the PC stops; the scope keeps its power.** The loader stays up. Plug in again and do what
the page or the tool says: the same step again, after a write into the internal flash with a new backup.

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
then refuses to write. Holding the Save key at power-on is meant to load the copy in slot B, if one was written (not tried
with our bootloader). If nothing
of this helps, a flash clip on the FPGA's memory chip or the FPGA's JTAG is needed.

## What you give up

Against the original firmware's own update:

- an update needs a PC with the page or the tool; a file manager and the scope's menu are not enough
- the scope shows no progress and no battery text while the loader runs
- when the firmware does not start, the files on the drive cannot be opened from the PC, only read as one image
- the first install does not go through the original update menu; it depends on starting the loader from the original firmware
- there is no way back without the page or the tool on a PC, and none without the first backup of this same scope
