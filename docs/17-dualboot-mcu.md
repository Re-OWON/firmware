# 17 MCU flash layout, bootloader and brick safety

How the GD32F303's internal flash is laid out with our own bootloader (`mcu/boot`), what the bootloader does with an update
package, and how a unit gets back when the app does not start. The app base is set in one place, the FLASH line of
`mcu/fw/memory.x`. Which facts come from studying the original device: [PROVENANCE.md](PROVENANCE.md).

## Flash layout (own bootloader)

| Range | Size | Content |
|---|---|---|
| 0x08000000-0x08005FFF | 24 KB | own bootloader (`mcu/boot`, variant R = with USB rescue); link limit 22 KB, one page of reserve; never written by an update |
| 0x08006000-0x0807CFEF | 487,408 B | app, linked at 0x08006000 |
| 0x0807CFF0-0x0807CFFF | 16 B | app record, written by the bootloader or the SWD flash script: magic `ReOW`, image length, CRC-32, reserved |
| 0x0807D000-0x0807D7FF | 2 KB | status page: words 0 to 3 keep the layout of the original firmware and are never written again; words 4 to 511 are the arm / disarm log (below) |
| 0x0807D800-0x0807FFFF | 10 KB | identity + calibration master: never erased or written |

RAM: the bootloader stays below 0x2000FF00, so the app's fault record (0x2000FF00-0x2000FFE7) survives a reset. The one exception
is the restart count (0x2000FFE8-0x2000FFEF, `settings` crash_count): the bootloader and the app both write it.

## What the bootloader does

1. Reset stub: power hold PA1 high before anything else.
2. Watchdog on (FWDGT, 19.2 s nominal), except when a debugger is attached; then the clock is set to 120 MHz.
3. System key held: USB rescue (below; not tested, see the brick analysis).
4. App check: the record's magic and length, the initial stack pointer, the reset vector and the CRC-32 of the whole image.
   App valid and update flag not set: jump.
5. Otherwise `1:/REOWON.UPP` is read from the user drive (never `Scope.upp`). It is checked completely before the first
   erase; a refused file changes nothing, and a valid app is started. A good file is written, read back and recorded; the
   flag is cleared last. The bootloader never writes the drive: the updated app deletes the file.
6. No valid app and no usable file: USB rescue.

USB rescue: the user drive appears on the host as mass storage. Once the host has copied a good `REOWON.UPP` onto it and
the drive has been quiet for 3 s, the package is flashed and the unit restarts. A file that was on the drive before, or
that is installed already, is left alone while the app is valid. To flash the file that is there: move it off the drive,
wait 3 s after the write, copy it back. The screen stays dark. The power key switches the unit off.

## Update file `REOWON.UPP`

Own format, plain bytes, little endian. The one definition is `mcu/settings/src/update_file.rs`, read by the bootloader and
by the app; `toolchain/package/package.py` writes it. Header (0x3C bytes), app image, FPGA image, nothing after it.

| Offset | Size | Field |
|---|---|---|
| 0x00 | 8 | magic `REOWONUP` |
| 0x08 | 4 | header version, 1 |
| 0x0C | 20 | commit (SHA-1) of the tree the app was built from |
| 0x20 | 4 | app load address |
| 0x24 | 4 | app length |
| 0x28 | 4 | app CRC-32 |
| 0x2C | 4 | FPGA length; 0 = no FPGA part, the next three fields are 0 |
| 0x30 | 4 | FPGA CRC-32 |
| 0x34 | 2 | FPGA image id |
| 0x36 | 2 | FPGA map rev |
| 0x38 | 4 | CRC-32 of the bytes 0x00..0x37 |

All CRCs are the zlib one. Magic and version stay in place in every later version. The bootloader refuses, before any
erase and each with its own reason: another magic (also the original update file), a newer version, a damaged
header, another load address than the app base, an app length that does not fit, a file that is too short or too long, a
wrong app CRC, a stack pointer or reset vector outside the RAM or the app. It never reads the FPGA part.

## Brick analysis (own bootloader)

- A power cut during an update leaves an app without a valid record. The next start repeats the update from the file, with
  or without the flag.
- App runs, USB works: put `REOWON.UPP` on the drive, arm (System > Upgrade or console `ARM`), restart.
- App missing or damaged: the bootloader finds that itself (update from the file, else USB rescue).
- App valid but crashing at every start: the watchdog restarts it (about 20 s each); the third such restart in a row ends in
  the USB rescue by itself (an armed update with a good file is installed first), and the restart after the rescue tries the
  app again. The app sets the count to 0 after 30 s of running, any other reset does so too. Also: hold System at power-on, or
  SWD. Emulator: `boot_own_emu.py`, cases `restarts:`; not proven on the unit.
- Bootloader pages damaged: SWD only.
- Proven on the unit: install, start of the app, update from `REOWON.UPP`, and the restart by the watchdog behind our
  bootloader (the app hangs, the watchdog resets it 20 s later, `UP?` reads `reset fwdgt`: process/VLOG.md V6030).
- The rescue by the System key, emulator (`toolchain/flash/boot_own_emu.py`, cases 8-11 of 625, both builds, RESCUE-KEY-TEST):
  with PC14 low the real boot ELF runs `rescue_key_held` (`boot/src/run.rs`). Build with `rescue`: a valid app with the key
  held (no file; a good file with the flag set; a file with no flag) does not jump, no FMC operation happens, the flash stays
  as it was, and the USB rescue attaches (PB1 low, `rescue.rs`). Build without `rescue`: the key is read and ignored; the boot
  runs as with the key released (jump; with a good file and the flag set the update is installed). The selftest shows the cases
  can fail (key level not delivered: the rescue case reports FAIL). Not proven: the USB drive itself (not emulated), and the key
  on the unit: still open, the unit check with the System key held at power-on has not been done. `boot_own_app_emu.py` still
  holds the key released.

### Save held at power-on

The reset stub (`toolchain/flash/blpatch/bl_patch.S`, linked into `boot/src/start.rs`) reads the Save key (PC13) right after the power hold
and before the bootloader proper. Held: it watches the FPGA configuration lines PB12 (CS#) and PB13 (CCLK) for 2 s, stores the edge times in the backup
registers and pulls PB14 low for about 4 us 385 ms after the start, which corrupts the read of FPGA image slot A, so that the FPGA
falls back to slot B. Then the start continues as usual (`boot_start`). Not held: the stub continues at once and
writes nothing. Not tested behind our bootloader.

## The original bootloader

What our installer and restorer (`mcu/boot/src/install.rs`, `restore.rs`) rely on. The bounds of its pages are constants
in `mcu/boot/src/layout.rs`; its update file is described in `mcu/boot/src/stock_package.rs`.

- Its application starts above ours, at a fixed address. The pages between its code and that address are erased.
- It installs `1:/Scope.upp` only when the update flag of the status page is set. It clears the flag before it looks at
  the file, checks the file's CRC before it erases anything, never writes its own pages, and deletes the file afterwards.
- It does not check the length of the application. A longer one would reach the status page, so our code checks it.
- It brings up no USB device: a unit whose application fails before USB needs SWD.
- The status page and the calibration master lie at the same addresses for both bootloaders.

## Status page: the update flag as a log

Arming and disarming program one erased flash word each, so no erase can be cut and words 0 to 3 (CRC, flag, gate
field) stay as they are. Words 4 to 511 hold 254 pairs {arm word, disarm word}, marks 0xA5A5A5A5 and 0x5A5A5A5A:

- arm programs the arm word of the pair after the last used pair; disarm programs the disarm word of the last pair;
- armed = the last used pair has the arm mark and an erased disarm word; a torn arm word is not armed, a torn disarm
  word is disarmed;
- an empty log leaves word 2 to decide (1 = armed, 0 or erased = idle, else unknown and refused), so an update armed
  before the log existed still runs; its disarm programs one whole pair;
- a full log is the only erase: the page is erased and words 0 to 3 are written back with word 2 = the wanted flag.

The rule is one module, mcu/settings/src/upgrade_record.rs, used by the app (mcu/fw/src/status_page.rs) and the
bootloader (mcu/boot/src/update.rs). The console reply `FLAG` shows word 2 on a page without log and 1 / 0 otherwise.
