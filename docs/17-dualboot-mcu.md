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
| 0x0807D800-0x0807FFFF | 10 KB | identity + calibration master: never erased or written by our code (compile-time checks in the bootloader and the app); the original app and flasher do write it |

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
   flag is cleared last. The bootloader never writes the drive: the updated app deletes the file. A refused or missing file
   leaves the flag set; the app then shows a note once and clears it.
6. No valid app and no usable file: USB rescue.

USB rescue: the user drive appears on the host as mass storage. Once the host has copied a good `REOWON.UPP` onto it and
the drive has been quiet for 3 s, the package is flashed and the unit restarts. A file that was on the drive before, or
that is installed already, is left alone while the app is valid. To flash the file that is there: move it off the drive,
wait 3 s after the write, copy it back. The screen stays dark. The power key switches the unit off.

## Update file `REOWON.UPP`

Own format, plain bytes, little endian. The one definition is `mcu/settings/src/update_file.rs`, read by the bootloader and
by the app; a script of the authors' toolchain (not published) writes it. Header (0x3C bytes), app image, FPGA image, nothing after it.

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
The file is looked up on the user drive `1:`, a FAT12 volume with 4096-byte sectors (`mcu/fat/src/lib.rs`): the
partition 0 of the device's layout, or a boot sector at address 0 (a PC format without partition table). Any mount
failure (no volume, another layout, a read error) is reported as "no update file", one reason for all three. A
format the bootloader reads: `mkfs.fat -C -F 12 -S 4096 -s 1 -f 1 -r 512 <image> 8000` (the layout of the fat tests).
The CRCs only catch a damaged file: a package carries no signature, and the bootloader installs any file that
passes the checks above.

## Brick analysis (own bootloader)

- A power cut during an update leaves an app without a valid record. The next start repeats the update from the file, with
  or without the flag.
- App runs, USB works: put `REOWON.UPP` on the drive, arm (System > Upgrade or console `ARM`), restart.
- App missing or damaged: the bootloader finds that itself (update from the file, else USB rescue).
- App valid but crashing at every start: the watchdog restarts it (about 20 s each); the third such restart in a row ends in
  the USB rescue by itself (an armed update with a good file is installed first), and the restart after the rescue tries the
  app again. The app sets the count to 0 after 30 s of running, any other reset does so too. Also: hold System at power-on, or
  SWD. Emulator (authors' toolchain, not published): cases `restarts:`. Proven on the unit: starts 2 and 3 are restarted by the watchdog, the third hang ends in the rescue drive, and the restart after it starts the app.
- Bootloader pages damaged: SWD only.
- Proven on the unit: install, start of the app, update from `REOWON.UPP`, the restart by the watchdog behind our
  bootloader (the app hangs, the watchdog resets it 20 s later, `UP?` reads `reset fwdgt`), and the rescue after three hangs
  in a row: the PC sees the rescue drive with all its files (equal to the originals, also after the restart).
- The rescue by the System key, emulator (authors' toolchain, not published; cases 8-11, both builds):
  with PC14 low the real boot ELF runs `rescue_key_held` (`boot/src/run.rs`). Build with `rescue`: a valid app with the key
  held (no file; a good file with the flag set; a file with no flag) does not jump, no FMC operation happens, the flash stays
  as it was, and the USB rescue attaches (PB1 low, `rescue.rs`). Build without `rescue`: the key is read and ignored; the boot
  runs as with the key released (jump; with a good file and the flag set the update is installed). The selftest shows the cases
  can fail (key level not delivered: the rescue case reports FAIL). Not proven: the key on the unit; the unit check with
  the System key held at power-on has not been done (the USB drive itself is proven by the rescue after three hangs). the app emulator of the authors' toolchain still
  holds the key released.

### Save held at power-on

The reset stub of our bootloader (`mcu/boot/src/reset_stub.S`, linked into `boot/src/start.rs`, entry `reset_hold`) holds PA1 high
first, then reads the Save key (PC13, low = pressed) before the bootloader proper. Held: 385 ms after its start (SysTick, 8 MHz
IRC, 3080000 cycles from its first count) it pulls PB14 low for about 4 us (2 us low, 2 us high), which corrupts the read of FPGA
image slot A, so that the FPGA falls back to slot B. PB14 is a floating input again afterwards. It never writes the backup registers;
the clock enables, GPIOC and GPIOB pin registers, SysTick and PRIMASK are put back as found. The wait is bounded: if SysTick
does not count (checked with 8 reads), there is neither wait nor pulse. Then the start continues as usual (`boot_start`). Not
held: after a pull-up settle of about 75 us the stub continues and writes nothing but the power hold and what it puts back. The
earlier stub, a patch of the stock bootloader, also recorded the FPGA flash edges for 2 s;
ours does not. Emulated in the boot emulator of the authors' toolchain (one low pulse on PB14 at 385 ms +- 2 %, no backup register write,
registers put back, SysTick dead: no pulse; the pulse width is not emulated). Not tested behind our bootloader.

## The original bootloader

What our installer and restorer (`mcu/boot/src/install.rs`, `restore.rs`) rely on. The bounds of its pages are constants
in `mcu/boot/src/layout.rs`; its update file is described in `mcu/boot/src/vendor_package.rs`.

- Its application starts above ours, at a fixed address. The pages between its code and that address are erased.
- It installs `1:/Scope.upp` only when the update flag of the status page is set. It clears the flag before it looks at
  the file, checks the file's CRC before it erases anything, never writes its own pages, and deletes the file afterwards.
- It does not check the length of the application. A longer one would reach the status page, so our code checks it.
- It brings up no USB device: a unit whose application fails before USB needs SWD.
- The status page and the calibration master lie at the same addresses for both bootloaders.

## Install and way back

For the user: [INSTALL.md](INSTALL.md). Here the order of the flash operations and the windows in which a power cut needs a
repair tool. Source: `mcu/boot/src/install.rs`, `restore.rs`, `swap.rs`, `original_backup.rs`, `vendor_package.rs`.

Install. The release `Scope.upp` is a file in the format of the original firmware whose app is the installer (variant R of
our bootloader as payload, linked at 0x0800C800). The original bootloader flashes it. Each stage in order:

1. Original bootloader: reads the status page, clears the update flag, checks the file (CRC, model tag, version, section CRC),
   erases 0x0800C800-0x0807CFFF, writes the installer, rewrites 0x0807D800-0x0807FFFF from RAM, deletes `Scope.upp`, jumps.
2. Installer, start: the payload CRC; then, unless page 0 already holds the installer's own vector words, the CRC of the
   first 0x8004 bytes of the flash against the one known original bootloader. No match = refused, nothing written.
3. Installer, backup: `1:/STOCKBL.BIN` = header (0x14 B) + 0x08000000-0x0800C7FF + the status page, written to a file of
   contiguous clusters (53,268 B), read back and checked. A whole file that is there already stays. No room, a directory
   of that name, or a read-only file of it = refused.
4. Installer, swap (`swap::replace`): every page of the new content is read once before the first erase; interim page 0
   (stack pointer + reset vector of the installer only); pages 1-11 (0x08000800-0x08005FFF), a page that holds its content
   already is left alone; final page 0 (vector words last); reset. The status page is not touched.
5. Our bootloader: no valid app, so it installs the app part of `REOWON.UPP` at 0x08006000 (this overwrites the installer;
   the app record last). The app part is chapter "What the bootloader does".
6. App: the FPGA part (docs/18): battery floor, slot B first when it holds no image of ours, then slot A, CRC, delete
   `REOWON.UPP`, power off.

Way back. `RESTORE.UPP` is a `REOWON.UPP` whose app is the restorer, running from 0x08008800 (the gap the original
bootloader never uses). Our bootloader installs it as an app, the restorer starts:

1. Refused before any erase: no whole `STOCKBL.BIN` of a known bootloader, or no good `Scope.upp` of the original format
   (CRC, title, an app section that fits below the status page), or one without an FPGA image. Our own `Scope.upp` has the same
   name and format, but its FPGA section is empty (as the packaging script of the authors' toolchain writes it): the original bootloader would install the
   installer from it and undo the way back.
2. Swap with 17 pages: interim page 0, pages 1-16 (0x08000800-0x080087FF) from the backup, the status page from the backup
   with the update flag set (the flag word last), final page 0, reset.
3. The original bootloader installs the vendor's `Scope.upp` as in install stage 1.

Windows. Anything not in the table is repeated from the file or the backup at the next power-on (a cut leaves an
interim page 0, an invalid app record, an unset flag, or a file that `open` refuses).

| Window | Address range | When | Cut leaves | Repair |
|---|---|---|---|---|
| W1 original flasher | 0x0800C800-0x0807CFFF | flag already clear, until the app is written; install stage 1 and way back stage 3 (the vendor's app is long) | half an app, no flag | SWD |
| W2 original rewrite | 0x0807D800-0x0807FFFF (5 pages) | end of the original flasher, same in both | identity or factory calibration lost | SWD and a copy: `SYSTEM/CALIB.BIN` (our app writes it once, magic, length, CRC-32, then the 10240 bytes) or your own dump |
| W3 page 0, interim and final | 0x08000000-0x080007FF | from the erase of page 0 until its reset vector is written; twice per direction, about 0.1 s each | no reset vector | SWD |
| W4 FPGA slot A | SPI1 0x000000-0x0BFFFF | from the first erase to the matching CRC (docs/18) | no FPGA image; MCU code cannot repair it (an unconfigured FPGA disturbs the bus, the MCU has no PROGRAMN) | flash clip or FPGA JTAG |

W1 and W2 are the original bootloader's own code: every vendor update has them. The installer keeps W1 short (a small app).
The status page is erased whole when the flag changes, so a cut there loses its words 0 and 3; the backup holds them and the
restorer writes them back.

Abort path. Every refusal of the installer and the restorer leaves the flash below its own start as it was and attaches
the USB rescue drive (`rescue.rs`, built in the swap variants). The host copies a vendor `Scope.upp` there; after 3 s of
quiet the program arms the original bootloader's flag (`vendor_package::update`) and resets, and the original bootloader
installs that file: the unit is back on the original firmware, or the installer runs again. The original bootloader deletes
a file that it refuses, so the user keeps a second copy. The drive needs 14 free clusters in a row (53,268 B at 4 KB) for
the backup; INSTALL.md says it as delete files or format.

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
