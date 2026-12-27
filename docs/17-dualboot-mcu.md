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
  the System key held at power-on has not been done (the USB drive itself is proven by the rescue after three hangs). The app emulator of the authors' toolchain still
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

## RAM loader

A second program that runs from RAM with its own USB serial port and reads, checks and writes the flash areas below on the
request of a host. Its source is a workspace of its own, `ramloader/`, which uses no code of the app or the bootloader;
frame, commands, error replies and size are in `ramloader/README.md`. It is the way to take a backup of the scope's three
flash chips and to write the app, the bootloader, the FPGA image and the drive without the user drive and the update flag.
The host tool for backup and writing belongs to the authors' toolchain (not published).

Status:
- Done: two read-only runs on a scope with the original firmware V8.8.2. All ten areas were read, 11,534,384 B; the CRC-32 of
  the bytes read equals the one the loader computes in every area, the internal flash equals a read over SWD, and both runs
  gave the same ten CRC-32s.
- Not yet run on a scope: every write (APP, FPGA, DRIVE, BOOT with COMMIT), the backup proof, and the start from our app. The
  code and its host tests are in the tree.
- Open: the first install of our firmware through the loader, and an interface to the loader in our bootloader. Their design
  is not decided; this chapter does not describe them.

### Starting the loader

- From our app (not yet run on a scope), over the console (`RAMLOAD`, `RAMLOADW`, `RAMLOADGO`, `RAMLOADX`:
  `mcu/console/README.md`). The host sends the image line by line into the staging buffer; the take owns that buffer from its first line to the reset: the scope shows its last frame and serves only the console (`RAMLOADX`, 5 s without a line or a refused `RAMLOADGO` restart the scope).
  `RAMLOADGO` checks header, link address, length, entry and CRC (below), the battery floor and that no task runs (drive transfer, data log, file save, Self-cal), writes a pending settings change,
  draws the page "Starting the RAM loader", detaches the USB device, copies the image to its link address and branches to it.
  The loader then appears as the USB serial device 5345:1236, product "HDS307S loader".
- From the original firmware V8.8.2, over its USB serial port: `toolchain/ramlaunch/` (a Web Serial page and a Node.js
  driver over one library), described in [50-stock-ram-launch.md](50-stock-ram-launch.md). Both read-only runs started here.
- From our bootloader: open (see "Status").

### Image header

The first 32 bytes of the loader image (`ramloader/src/image_header.rs`, filled by the link script `ramloader/link.x`,
CRC word by a host step; our app checks it with its own copy, `mcu/settings/src/loader_image.rs`). Little endian.

| Offset | Size | Field |
|---|---|---|
| 0x00 | 4 | magic: the text `RLDR` with the top bit of its last letter set, bytes `0x52 0x4C 0x44 0xD2`; no 7-bit text is a magic |
| 0x04 | 2 | format, 1 |
| 0x06 | 2 | header length, 32 |
| 0x08 | 4 | link address, 0x20002000 |
| 0x0C | 4 | entry offset from the link address: odd (Thumb), at least 32, inside the image |
| 0x10 | 4 | image length in bytes, header included; at most 24,576 and equal to the bytes at hand |
| 0x14 | 2 | loader version, 1 |
| 0x16 | 10 | reserved, 0 |
| 0x1C | 4 | CRC-32 (zlib) over the whole image with this word read as 0 |

A starter refuses, each with its own reason: no header of this format, another link address, a length over 24,576 or not the
bytes at hand, an entry that is even, inside the header or outside the image, a wrong CRC-32.

### RAM map of the loader

| Addresses | Use |
|---|---|
| 0x20000000-0x20001FFF | the loader's stack, 8 KB; it grows down from the link address |
| 0x20002000-0x20007FFF | the loaded image, 24 KB (`LINK_ADDR`, `MAX_LEN` in `ramloader/src/image_header.rs`); header, vectors, code, constants. A link assert holds the image inside it |
| 0x20008000-0x2000D7FF | 22 KB: a whole new bootloader image between BOOT and COMMIT (`BOOT_BUFFER` in `ramloader/src/bootwrite.rs`) |
| 0x2000D800-0x2000FEFF | working memory (`WORK` in `ramloader/src/image_header.rs`): the zeroed `.bss` and the scratch buffers of the write engine; not part of the image, not loaded |
| 0x2000FF00 up | never touched: fault record and restart count of the app and the bootloader |

### Areas

The loader has one fixed table of areas (`ramloader/src/areas.rs` over `ramloader/src/layout.rs`); HELLO lists it. A host names an
area and, for the ranges, an offset and length in whole erase units; the loader refuses any other. The access is that of a
unit with our layout (the marker of our bootloader or the magic of the app record is in the flash); on any other layout,
the original firmware included, every area is read only.

| Code | Area | Where | Size | Unit | Access |
|---|---|---|---|---|---|
| 1 | INTERNAL | internal flash 0x08000000-0x0807FFFF | 512 KB | 4 B | read only: the backup, and the proof of it |
| 2 | BOOT | 0x08000000-0x08005FFF | 24 KB | 2 KB | whole image only, at most 22 KB, through BOOT and COMMIT (below) |
| 3 | APP | 0x08006000-0x0807CFFF | 487,424 B | 2 KB | whole image only; its record (last 16 B) is written last |
| 4 | STATUS | 0x0807D000-0x0807D7FF | 2 KB | 2 KB | read only |
| 5 | CAL | 0x0807D800-0x0807FFFF | 10 KB | 2 KB | read only |
| 6 | OPT | 0x1FFFF7E0-0x1FFFF80F, chip id words and option bytes | 48 B | 4 B | read only |
| 7 | DRIVE | SPI0 (user drive) 0-0x7FFFFF | 8 MB | 4 KB | any range of whole sectors, a stream starts at a sector |
| 8 | FPGA_A | SPI1 0x000000-0x0BFFFF (slot A) | 768 KB | 64 KB | any range of whole blocks |
| 9 | GAP | SPI1 0x0C0000-0x0FFFFF (the jump record lies at 0x0D0000) | 256 KB | 64 KB | read only |
| 10 | FPGA_B | SPI1 0x100000-0x1FFFFF (slot B, the failsafe image) | 1 MB | 64 KB | as FPGA_A, and only with the unfreeze flag |

Rules that hold before any erase (`ramloader/README.md`, "Write engine"): a WRITE needs a passed CHECK of the same stream (the whole data
arrived and its CRC-32 matched), the proof of a backup (the host sends the CRC-32 it read over the whole internal flash and the
loader computes the same CRC itself), a battery reading of 3500 mV or more (the 3.4 V flash rule through the board's reading),
answering chip and flash ids and a quiet SPI1 bus. A unit that already equals the new data is skipped. The old validity mark
(APP record page, FPGA block 0) is erased first and written last, after a read-back CRC-32 of the whole range; an area whose
mark is not written yet is in the `unfinished` set of HELLO and STATUS. An FPGA unit of 64 KB does not fit the loader's RAM:
for it the promise rests on the CHECK pass, the mark written last and the failsafe slot, not on holding the unit before its
erase (`ramloader/README.md`, "RAM and the confirm-before-erase promise").

The bootloader goes its own way (`ramloader/README.md`, "Bootloader write"): BOOT brings the whole image into RAM and checks its
CRC-32 and its form, COMMIT repeats length and CRC-32 and is refused without the backup proof, without a valid app, while
another area is unfinished or below the battery floor. Then page 0 first gets the vectors of the app, the other pages follow,
and page 0 is written last. An equal image writes no page.

### What a failure leaves

The loader writes only after a CHECK and a proof; each failure below is read from the code; no write has run on a scope yet, and
none of the failures has been provoked on one.
The `unfinished` set lives in the loader's RAM: it is gone when the loader restarts, and the bytes in the flash then say what
is left (the app record, the FPGA header).

| Failure | During CHECK or backup | During APP | During FPGA_A | During DRIVE | During BOOT |
|---|---|---|---|---|---|
| bad or missing data | a wrong CRC-32 is `CrcMismatch`, a lost frame is sent again by the host (same sequence number, answered once); nothing is written | a piece of other data than the CHECK saw is caught before its unit is erased; a piece out of order is refused and changes nothing | same | same | the image is only in RAM: a wrong CRC-32 is `CrcMismatch`, a file that is not our bootloader `NotReady`; nothing is written |
| USB link lost, host gone | nothing to lose; the loader waits, a backup folder has no manifest until its last file | the loader waits; 30 minutes without a valid request switch the unit off; after a reconnect HELLO names the unfinished area, the host sends the proof and CHECK again and WRITE skips the units already equal | same | same, units already written are skipped | before COMMIT nothing is written; after its reply the loader writes without the host, and HELLO names BOOT as unfinished only if a page failed |
| power cut | nothing written; a backup folder without manifest is no backup | the app record was erased first, so the app is not valid: the bootloader takes `REOWON.UPP` from the drive, else it shows the rescue drive | slot A has no valid image (block 0 header erased first); window W4 of "Install and way back"; holding the Save key at power-on makes the FPGA load slot B (section "Save held at power-on", not tested behind our bootloader) | the file system may be damaged; no mark on the unit says so, only the host's manifest knows what the drive held | the old bootloader, a page 0 that starts the app, or the new bootloader; two spans of page 0 have no start, window W3 (below) |
| flash fault | the CRC differs: reported | 5 tries per erase and per program, then `FlashFault` with the address; no record is written | same, no header | same | 5 tries per page; then BOOT is unfinished, the image stays in RAM and the same COMMIT can be sent again |
| watchdog | the loader kicks it in every wait | a hang resets the unit within about 19 s: the same as a power cut | same | same | same |

The two page-0 spans, named: the first is the erase of page 0 of the bootloader until the interim vector words (stack pointer and
reset vector) are written, the second the same for the final page 0. Each takes about 0.1 s (as in W3); a cut inside one leaves no
reset vector and needs an SWD probe (window W3). The loader's COMMIT has the same two spans (`ramloader/src/swap.rs`).
While page 0 does not start a bootloader, the loader refuses a WRITE over a valid app (`NotReady`): COMMIT comes first.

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
