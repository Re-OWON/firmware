# 17 MCU flash layout, bootloader and brick safety

How the GD32F303's internal flash is laid out with our own bootloader (`mcu/boot`), what the bootloader does,
how the RAM loader writes a unit, and how a unit gets back when the app does not start. The app base is set in one place, the FLASH line of
`mcu/fw/memory.x`. The bootloader of the original device: [Flash layouts](../reverse-engineering/flash.md#the-original-bootloader).
Which facts come from studying it: [PROVENANCE.md](../reverse-engineering/PROVENANCE.md).

## Flash layout (own bootloader)

| Range | Size | Content |
|---|---|---|
| 0x08000000-0x08005FFF | 24 KB | own bootloader (`mcu/boot`); link limit 22 KB, one page of reserve; written only by the RAM loader's BOOT and COMMIT |
| 0x08006000-0x0807CFEF | 487,408 B | app, linked at 0x08006000 |
| 0x0807CFF0-0x0807CFFF | 16 B | app record, written by the RAM loader or the SWD flash script: magic `ReOW`, image length, CRC-32, reserved |
| 0x0807D000-0x0807D7FF | 2 KB | status page: of the original firmware, never written by our code (below) |
| 0x0807D800-0x0807FFFF | 10 KB | identity + calibration master: never erased or written by our code (compile-time checks in the bootloader and the app); the original app and flasher do write it |

RAM: the bootloader stays below 0x2000FF00, so the app's fault record (0x2000FF00-0x2000FFE7) survives a reset. The one exception
is the restart count (0x2000FFE8-0x2000FFEF, `settings` crash_count): the bootloader and the app both write it.

## What the bootloader does

It starts the app or opens a serial port. It has no code that erases or programs flash, and it does not read the user drive.

1. Reset stub: power hold PA1 high before anything else.
2. Watchdog on (FWDGT, 19.2 s nominal), except when a debugger is attached. Then the clock is set to 120 MHz; without the crystal
   it stays at 8 MHz and everything runs slower, only USB is missing.
3. The System key (PC14, low = pressed) is read once, 1 ms after the pull-up is switched on.
4. It opens the port when the System key is held, when this is the third start in a row caused by the watchdog, or when the app is not
   valid. App check: the record's magic and length, the initial stack pointer, the reset vector and the CRC-32 of the whole image.
5. Otherwise it keeps the restart count and jumps to the app. The app finds the clock at 120 MHz, the watchdog running and no
   interrupt pending; PRIMASK stays 1, the app unmasks the interrupts itself.

The port (`mcu/boot/src/rescue.rs`, `load.rs`): the bootloader forgets the restart count and clears the watchdog reset flag, so the
start after it tries the app again. It detaches the D+ pull-up (PB1) for 0.1 s, then shows a USB serial device 5345:1237,
product "Re:OWON rescue" (one bootloader for all models), serial number "RESCUE". The screen stays dark. The light of the Run/Stop key (PB9)
changes between red and green about once a second and stays red from the start of the RAM loader on; an older
bootloader leaves it dark. On the way to the app the bootloader does not touch the light. The power key switches the unit off.

### Start of the RAM loader from the port

The port takes a RAM loader image with the rows of the app console (`mcu/console/README.md`), one row per line, answered `ok` or
`ERR <reason>`:

1. `RAMLOAD <length>` (decimal, 1 to 24,576) opens the take; `RAMLOADW <offset> <hex bytes>` (offset in hex, 1 to 128 bytes) puts
   the bytes straight into the RAM at the link address, and the offset must equal the bytes taken so far; `RAMLOADX` cancels.
   A row out of order, past the declared length or too long is refused and changes nothing. There is no time-out and no battery
   check: the loader checks the battery itself.
2. `RAMLOADGO` checks the image the way the app does (header, link address, length, entry, CRC-32; "Image header" below) and
   answers `ERR incomplete`, `ERR header`, `ERR link addr`, `ERR length`, `ERR entry` or `ERR crc` on a refusal. The bootloader
   writes nothing to the flash in any case.
3. On a good image the bootloader detaches the USB device (D+ pull-up off), masks the interrupts and branches to the entry
   address, link address plus entry offset. Nothing of the bootloader runs after that. The loader sets up its own stack, vector
   table and clocks, and the PC then sees the loader as 5345:1236. A cable that is pulled, a bus reset or a suspend drops a
   take that is not finished.

The RAM the bootloader keeps free for the image is 0x20002000-0x20007FFF (`LINK_ADDR` and `MAX_LEN`, "RAM map of the loader").
The link script of the bootloader asserts that its own variables end below 0x20002000 and that at least 4 KB of its stack lie
above 0x20008000; the stack grows down from 0x2000FF00. Above that address the fault record of the app and the restart count
survive every reset (table above); the loader leaves them alone too.

The marker of our bootloader is the 8 bytes `REOWBOOT` at 0x08000040, right behind the 16-word vector table of page 0
(`BOOT_MARKER_AT` in `mcu/boot/src/layout.rs`). The RAM loader looks for it before it writes: a flash with the marker or with the
magic of the app record is a unit with our layout, any other layout is read only for it ("Areas" below).

## Brick analysis (own bootloader)

- App runs: update through the RAM loader, started from the app's console.
- App missing or damaged, also after a power cut during a write: the bootloader finds that itself and opens its port.
- App valid but crashing at every start: the watchdog restarts it (about 20 s each); the third such start in a row opens the
  port. The app sets the count to 0 after 30 s of running, any other reset does so too. Also: hold System at power-on.
- Bootloader pages damaged: SWD only. Only the RAM loader (and SWD) writes them.
- FPGA image damaged: neither the bootloader's port nor the loader needs the FPGA; the open points are in window W2 below.
- Proven on the unit, with an earlier version of our bootloader: the start of the app, the restart by the watchdog (the app hangs, the
  watchdog resets it 20 s later, `UP?` reads `reset fwdgt`), and the rescue at the third such start.
- Seen on the unit in December 2026: System held at power-on opens the port. The PC found 5345:1237 "HDS307S rescue", the screen stayed
  dark, the power key switched the unit off, and the next start without the key ran the app. No loader was sent over the port:
  that part has host tests and the emulator of the authors' toolchain (not published) only.

### Save held at power-on

The reset stub of our bootloader (`mcu/boot/src/reset_stub.S`, linked into `boot/src/start.rs`, entry `reset_hold`) holds PA1 high
first, then reads the Save key (PC13, low = pressed) before the bootloader proper. Held at a power-on: 385 ms after its start
(SysTick, 8 MHz IRC, 3080000 cycles from its first count) it pulls PB14 low for about 4 us (2 us low, 2 us high), which corrupts the read of FPGA
image slot A, so that the FPGA falls back to slot B. PB14 is a floating input again afterwards. It never writes the backup registers;
the clock enables, GPIOC and GPIOB pin registers, SysTick and PRIMASK are put back as found. The wait is bounded: if SysTick
does not count (checked with 8 reads), there is neither wait nor pulse. Then the start continues as usual (`boot_start`).

At any other reset a held Save does nothing: the FPGA loads itself at power-on or when the app tells it to, and goes on running through
a reset of the MCU. The stub tells them apart by the flags in RCU_RSTSCK, which it reads and leaves for the bootloader and the app:

| Reset | Flags it sets | `UP?` on a scope |
|---|---|---|
| power-on, or a supply dip that resets the MCU | PORRSTF (27) and EPRSTF (26); all others are cleared | `por+pin` |
| software reset | SWRSTF (28) | `sw` |
| free watchdog | FWDGTRSTF (29) | `fwdgt` |
| reset pin | EPRSTF (26) | not seen |

Flags add up until software clears them (the app does at its start), so PORRSTF alone is not enough: a power-on is PORRSTF set and
bits 28 to 31 clear. One case stays open: a pulse on the reset pin after a power-on, before the app has cleared the flags, looks like
a power-on.

Save not held: after a pull-up settle of about 75 us the stub continues and writes nothing but the power hold and what it puts back. The
earlier stub, a patch of the stock bootloader, also recorded the FPGA flash edges for 2 s;
ours does not. Emulated in the boot emulator of the authors' toolchain (one low pulse on PB14 at 385 ms +- 2 %, no backup register write,
registers put back; no pulse and no wait at a software, watchdog or pin reset; SysTick dead: no pulse; the pulse width is not emulated).

The way to slot B needs two things in the FPGA flash: the jump record at 0x0D0000 and a whole image in slot B, the restore image. An
install writes both (docs/18). The stub checks neither. Without the record the result of a start with Save held is unknown. The pulse
spoils a frame that the FPGA is reading, so it is for a slot A that loads but does not work: a slot A with a wrong CRC goes to slot B
without a key, and in an erased slot A there is no frame to spoil.

The same pulse from a patched original bootloader made the FPGA of a scope load slot B (docs/developer/fpga-failsafe "Evidence"); with our
bootloader it is still to be tried ([list](#not-run-on-a-scope-yet)).

## Install and way back

For the user: [INSTALL.md](https://github.com/Re-OWON/installer/blob/HEAD/INSTALL.md). Both are streams of the RAM loader; the byte rules and the order inside each stream are in
`installer/ramloader/README.md` ("Bootloader write", "Way back"). Every write needs the proof of a backup.

Install, on the original firmware: the loader is started from it, then in one session BOOT and COMMIT replace the original
bootloader, WRITE of APP follows, then FPGA_B (the restore image, with the unfreeze flag) and FPGA_A. At the end of the WRITE of FPGA_B
the loader itself programs the jump record, when it is not there yet (docs/18). During COMMIT page 0 holds a small start code
that starts the original app, so a cut there leaves the original firmware running.

Way back, from the backup of that same unit, always in this order: the image of slot A, the original app to 0x0800C800, then
0x08000000-0x0800C7FF with page 0 last. Our app record is erased first and stays erased. The status page, the
calibration, slot B and the jump record are not touched. No update file and no update flag take part.

What a power cut leaves ("What a failure leaves" has the other failures):

| Cut during | Left behind | Next step |
|---|---|---|
| APP | no app record, so no valid app: our bootloader opens its port, dark screen | start the loader there, CHECK and WRITE again; equal units are skipped |
| FPGA slot B | slot B not whole; slot A is not touched yet, so the FPGA loads the image it had before | start the loader from the app or the bootloader's port, write again |
| FPGA slot A | an image whose first frame fails its CRC, so the FPGA goes on to slot B by the jump record (docs/18); in window W2 no preamble | start the loader from the app or the bootloader's port, write again |
| BOOT and COMMIT | the old bootloader, a page 0 that starts the app directly, or the new bootloader | start the loader again, BOOT and COMMIT again; window W1 |
| way back, app | our bootloader, no valid app: its port | start the loader there, send all three streams again |
| way back, bootloader | our bootloader with its port, the original app by the start code, or the original bootloader | start the loader again, send all three streams again; window W1 |

Windows in which a cut can need a repair tool:

| Window | Address range | When | Cut leaves | Repair |
|---|---|---|---|---|
| W1 page 0, interim and final | 0x08000000-0x080007FF | from the erase of page 0 until its reset vector is written; twice per bootloader write, about 0.1 s each | no reset vector | SWD |
| W2 FPGA slot A | SPI1 0x000000-0x00FFFF | from the start of the erase of block 0, the first step of the write, until its page 0 (preamble and header) is programmed directly after it: one block erase, at most about 2 s | no preamble in slot A | see "Slot A without a preamble" below |

Slot A as a whole is not valid until the end of its write: the bytes 0x180..0x1FF, inside the first configuration frame, are programmed
last, after the read-back of all others. From the program of page 0 to that last program the slot has its preamble and a first frame
with a wrong CRC, which is the state that sends the FPGA to slot B.

**Slot A without a preamble** (a cut inside W2). No fallback to slot B has been seen from an erased slot. The measurement is a RELOAD of
an erased slot B on a scope: the FPGA stayed without an image and kept the SPI1 bus busy for the whole 60 s it was watched. For slot A
that means no picture, and a loader that starts from the app or the bootloader's port and then refuses the write
with `BusBusy`, because it writes only on a bus that was quiet for 50 ms (`installer/ramloader/src/bus_quiet.rs`). The page and the tool then tell
the user to switch off, switch on with Save held and start the install again. Whether that helps an erased slot A is unknown
([list](#not-run-on-a-scope-yet)). What is left when the bus stays busy is a flash clip or FPGA JTAG.

## RAM loader

A program that runs from RAM with its own USB serial port and reads, checks and writes the flash areas below on the
request of a host. It is the one path to install, update, repair and restore a unit, and the only program of ours that writes
code: the app and the bootloader write neither the internal flash nor the FPGA flash. Its source is a workspace of its own,
`installer/ramloader/`; frame, commands, error replies and size are in `installer/ramloader/README.md`.

Host side: one JavaScript implementation of the protocol (`installer/common/rl_wire.js`, `rl_session.js`), used by a web page (Web
Serial, `installer/webinstall/install.html`) and by a command line tool, `installer/cli/reowon.mjs`. The tool did every backup, install
and way back named under "Status"; the page has not been used with a scope.

An SWD probe is a development tool (app flash, dump, restore of the bootloader), not a path for users.

Status, all in December 2026 on the one scope of the authors. After every write the loader read the area back and confirmed its CRC-32:
- Reading, started from the original firmware V8.8.2 and from our app: all ten areas, 11,534,384 B. The
  CRC-32 of the bytes read equals the one the loader computes in every area, and the internal flash equals a read over SWD.
- First install over V8.8.2, twice: BOOT with COMMIT, APP, FPGA_A, a little over 3 minutes. The release files used then
  had no restore image. The first one ended with a restart, and the FPGA kept the original image until the next power-on; so an install
  that began on the original firmware now ends by switching the unit off. The second one ended that way, and the power key started
  our app with our FPGA image.
- Way back, once: a new backup, then the original FPGA image, app and bootloader from the first backup, a little over
  3 minutes. After off and on the original firmware ran.
- Update from our app, three times: APP and FPGA_A, the last two times also FPGA_B with the restore image and the
  jump record. The bootloader was equal and was not written. The unit restarted by itself, and the app loaded the new image of slot A
  without a power-off. With both FPGA images unchanged an update took 48 s, after 75 s for the backup.
- Restore image: `RELOAD B` on the console loaded it from slot B; the console, USBTMC and the drive answered,
  and `RELOAD A` brought the scope image back. Nobody looked at the screen.
- The rest is in the list at the end of this page, [Not run on a scope yet](#not-run-on-a-scope-yet).
- A release has one update file for each board, `reowon-<board>-update-<version>-<build id>.upp`. It holds the loader, the bootloader, the app, the image of FPGA slot A and the restore image of slot B.
  Its header names the board that the images are for; the layout is in `toolchain/package/update_file.py`. Before the first write the installer
  compares the model tag of the scope (20 bytes at 0x0807D83C) and the first number of its version text (20 bytes at 0x0807D814) with those of
  that board in `toolchain/flash/boards.json`; the installer holds a copy, `installer/common/rl_boards.js`. A file that names no board is taken for the board `hds307s` only.
  The way back writes the scope's own files and has no such check. A file of version 3 or older names no board and is refused.
  `reowon.mjs start FILE` starts its loader, `reowon.mjs install FILE --backup DIR` writes the other four, for the first install and for every update.
- The way back is sent by `reowon.mjs restore ORIGINAL_DIR --backup DIR` or by the page, out of the first backup of the unit.

### Starting the loader

- From our app, over the console (`RAMLOAD`, `RAMLOADW`, `RAMLOADGO`, `RAMLOADX`:
  `mcu/console/README.md`). The host sends the image line by line into the staging buffer; the take owns that buffer from its first line to the reset: the scope shows its last frame and serves only the console (`RAMLOADX`, 5 s without a line or a refused `RAMLOADGO` restart the scope).
  `RAMLOADGO` checks header, link address, length, entry and CRC (below), the battery floor and that no task runs (drive transfer, data log, file save, Self-cal), writes a pending settings change,
  draws the page "Starting the RAM loader", detaches the USB device, copies the image to its link address and branches to it.
  The loader then appears as the USB serial device 5345:1236, product "HDS307S loader".
- From the original firmware V8.8.2, over its USB serial port: `installer/common/stock_v8_8_2.js`, used by the
  page and the tool, in the installer repository, [github.com/Re-OWON/installer](https://github.com/Re-OWON/installer).
- From our bootloader: its serial port 5345:1237 takes the same rows as the app console ("What the
  bootloader does").

### Image header

The first 32 bytes of the loader image (`installer/ramloader/src/image_header.rs`, filled by the link script `installer/ramloader/link.x`,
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
| 0x16 | 6 | reserved, 0 |
| 0x1C | 4 | CRC-32 (zlib) over the whole image with this word read as 0 |

A starter refuses, each with its own reason: no header of this format, another link address, a length over 24,576 or not the
bytes at hand, an entry that is even, inside the header or outside the image, a wrong CRC-32.

### RAM map of the loader

| Addresses | Use |
|---|---|
| 0x20000000-0x20001FFF | the loader's stack, 8 KB; it grows down from the link address |
| 0x20002000-0x20007FFF | the loaded image, 24 KB (`LINK_ADDR`, `MAX_LEN` in `installer/ramloader/src/image_header.rs`); header, vectors, code, constants. A link assert holds the image inside it |
| 0x20008000-0x2000D7FF | 22 KB: a whole new bootloader image between BOOT and COMMIT (`BOOT_BUFFER` in `installer/ramloader/src/bootwrite.rs`) |
| 0x2000D800-0x2000FEFF | working memory (`WORK` in `installer/ramloader/src/image_header.rs`): the zeroed `.bss` and the scratch buffers of the write engine; not part of the image, not loaded |
| 0x2000FF00 up | never touched: fault record and restart count of the app and the bootloader |

### Areas

The loader has one fixed table of areas (`installer/ramloader/src/areas.rs` over `installer/ramloader/src/layout.rs`); HELLO lists it. A host names an
area and, for the ranges, an offset and length in whole erase units; the loader refuses any other. The access is that of a
unit with our layout (the marker of our bootloader or the magic of the app record is in the flash). Over a known original
bootloader only BOOT is writable, which makes the layout ours; on any other layout every area is read only.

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
| 9 | GAP | SPI1 0x0C0000-0x0FFFFF (the jump record lies at 0x0D0000) | 256 KB | 64 KB | read only; the loader itself programs the jump record |
| 10 | FPGA_B | SPI1 0x100000-0x1FFFFF (slot B, the restore image) | 1 MB | 64 KB | as FPGA_A, and only with the unfreeze flag |

Rules that hold before any erase (`installer/ramloader/README.md`, "Write engine"): a WRITE needs a passed CHECK of the same stream (the whole data
arrived and its CRC-32 matched), the proof of a backup (the host sends the CRC-32 it read over the whole internal flash and the
loader computes the same CRC itself), a battery reading of 3500 mV or more (the 3.4 V flash rule through the board's reading),
answering chip and flash ids and a quiet SPI1 bus. A unit that already equals the new data is skipped. The old validity mark
(APP record page, FPGA block 0) is erased first and the new one written last, after a read-back CRC-32 of the whole range. The
mark of an FPGA slot is its bytes 0x180..0x1FF, inside the first configuration frame: page 0 is programmed directly after the
erase, so a cut write leaves a preamble and a first frame with a wrong CRC, which sends the FPGA to slot B. An area whose
mark is not written yet is in the `unfinished` set of HELLO and STATUS. An FPGA unit of 64 KB does not fit the loader's RAM:
for it the promise rests on the CHECK pass, the mark written last and the failsafe slot, not on holding the unit before its
erase (`installer/ramloader/README.md`, "RAM and the confirm-before-erase promise").

The bootloader goes its own way (`installer/ramloader/README.md`, "Bootloader write"): BOOT brings the whole image into RAM and checks its
CRC-32 and its form, COMMIT repeats length and CRC-32 and is refused without the backup proof, without a valid app, while
another area is unfinished or below the battery floor. Over the original bootloader the vectors of the original app stand
for the valid app. Then page 0 first gets the vectors of the app, the other pages follow,
and page 0 is written last. An equal image writes no page.

### What a failure leaves

The loader writes only after a CHECK and a proof. The writes have run on a scope ("Status" above); none of the failures below has been
provoked on one, the table is read from the code and its host tests.
The `unfinished` set lives in the loader's RAM: it is gone when the loader restarts, and the bytes in the flash then say what
is left (the app record, the bytes 0x180..0x1FF of slot A: erased = not whole).

| Failure | During CHECK or backup | During APP | During FPGA_A | During DRIVE | During BOOT |
|---|---|---|---|---|---|
| bad or missing data | a wrong CRC-32 is `CrcMismatch`, a lost frame is sent again by the host (same sequence number, answered once); nothing is written | a piece of other data than the CHECK saw is caught before its unit is erased; a piece out of order is refused and changes nothing | same | same | the image is only in RAM: a wrong CRC-32 is `CrcMismatch`, a file that is not our bootloader `NotReady`; nothing is written |
| USB link lost, host gone | nothing to lose; the loader waits, a backup folder has no manifest until its last file | the loader waits; 30 minutes without a valid request switch the unit off; after a reconnect HELLO names the unfinished area, the host sends the proof and CHECK again and WRITE skips the units already equal | same | same, units already written are skipped | before COMMIT nothing is written; after its reply the loader writes without the host, and HELLO names BOOT as unfinished only if a page failed; while BOOT is unfinished the 30 minutes do not switch the unit off |
| power cut | nothing written; a backup folder without manifest is no backup | the app record was erased first, so the app is not valid: the bootloader opens its serial port; start the loader there, CHECK and WRITE again | slot A has no valid image: its first frame fails its CRC, and the FPGA goes on to slot B by the jump record without a key; or it has no preamble, window W2 of "Install and way back" | the file system may be damaged; no mark on the unit says so, only the host's manifest knows what the drive held | the old bootloader, a page 0 that starts the app, or the new bootloader; two spans of page 0 have no start, window W1 (below) |
| flash fault | the CRC differs: reported | 5 tries per erase and per program, then `FlashFault` with the address; no record is written | same; the bytes 0x180..0x1FF are programmed only after all others | same | 5 tries per page; then BOOT is unfinished, the image stays in RAM and the same COMMIT can be sent again |
| watchdog | the loader kicks it in every wait | a hang resets the unit within about 19 s: the same as a power cut | same | same | same |

The two page-0 spans, named: the first is the erase of page 0 of the bootloader until the interim vector words (stack pointer and
reset vector) are written, the second the same for the final page 0. Each takes about 0.1 s ; a cut inside one leaves no
reset vector and needs an SWD probe (window W1). Source: `installer/ramloader/src/swap.rs`.
While page 0 does not start a bootloader, the loader refuses a WRITE over a valid app (`NotReady`): COMMIT comes first.

## Status page

The page belongs to the [original firmware](../reverse-engineering/flash.md#mcu-flash-512-kb). Nothing of ours writes it: the
loader lists it read only, and neither the app nor the bootloader writes the internal flash. A unit that once ran an
earlier version of our firmware may hold a log of arm and disarm words behind word 3; nobody reads it now.

## Not run on a scope yet

Built, with host tests or emulator runs, but never done on a scope:

- the USB cable pulled, or the power cut, during a write;
- the FPGA going to slot B by itself, through the jump record that the loader wrote, after a cut write of slot A;
- the start of an erased slot A at power-on, with or without Save, and the refusal `BusBusy`;
- Save held at power-on with our bootloader;
- the start of the loader from our bootloader's port, and the light of the Run/Stop key in that mode;
- the port at the third watchdog start in a row, with the present bootloader (an earlier version did it);
- the page `install.html` with a scope, in any browser;
- a write of DRIVE;
- a first install that also writes the restore image.
