# Firmware of the other devices

What OWON's update files hold, how the bootloaders decide, how the original apps differ, and what the app
of V8.8.2 does for each model tag. Devices and groups: [Other devices](index.md). Boards and FPGA images:
[Boards and FPGA images](boards.md).

Grades as on the [overview](index.md#grades): SEEN = read in a file, SIMULATED = shown by a run in an emulator,
SAID, GUESS, OPEN. Parts are named by the CRC-32 that the update file stores for
them. No code of OWON is listed here; addresses are given only where a design of our own needs them.

## 1. Update files

30 different files were at hand, and a second copy of one (HDS272S V8.8.2). They hold 12 distinct FPGA images and 10 distinct apps (SEEN). Every check value
in them is right.

- A file is a header of 0xC8 bytes, the FPGA image, then the app. No file has bytes after the app.
- The header holds a version text, the title, a tag, and per part its offset, size and CRC-32. Between two files with
  the same parts nothing differs but tag and header check value. The header holds no hardware number and no lowest
  version.
- All files of one version in the 40 and 70 MHz family differ in tag and header check value only (SEEN for the ones
  at hand; for six files that were not obtained, the hashes of another project's list were reproduced by changing
  only these two fields).
- Two files carry another tag than their name says: the HDS307S file has `HDS272SE_1`, the file named HDS272S V8.8.2
  has `HDS272S_1`. A tag without an ending (`HDS242S`, `HDS272S`) exists only at V1.7.0.
- "zz" is part of OWON's version text (`V1.7.0zz`, `V5.6.2zz`), not of a file name. Both parts of the HDS242S
  V1.7.0zz file equal those of HDS272S V1.7.0. A version text that ends in `z` makes the
  two bootloaders that were read skip the version compare ([section 2](#what-an-update-file-must-pass)). Why OWON
  shipped such files is OPEN.

| version | tags of the files | file size | FPGA image | app |
|---|---|---|---|---|
| V1.7.0, V1.7.0zz | `HDS272S`, `HDS242S` | 1,176,159 | 65C83F62 | 03E6ADF8 |
| V3.3.3 | `HDS272S_1`, `HDS272_1` | 1,198,343 | E2D087CB | 1565742D |
| V4.6.1 | `HDS272S_1`, `HDS272_1`, `HDS242S_1`, `HDS242_1` | 1,193,295 | A60655C3 | 3C906D3F |
| V5.6.2zz | `HDS272S_1` | 1,193,295 | AD27BB6C | A2CE5A69 |
| V5.6.3 | `HDS272S_1` | 1,196,019 | 2B7C123F | 1565742D |
| V5.7.1 | `HDS272S_1`, `HDS242S_1` | 1,196,019 | 2B7C123F | 11179B4E |
| V6.1.0 | `HDS272S_1`, `HDS242S_1` | 1,197,671 | ABEE3D3F | 2A6D3111 |
| V8.8.2 | `HDS272SE_1` (HDS307S), `HDS272S_1`, `HDS272_1`, `HDS242S_1`, `HDS242_1` | 1,201,321 | 62732C27 | 42DB5015 |
| V1.4.1 | `HDS2102S_1` | 1,197,645 | 65393868 | 4231275B |
| V1.5.1 | `HDS2102S_1`, `HDS2102_1` | 1,199,265 | 52D0CDF5 | C7D37430 |
| V2.0.4 | `HDS2102S_LS`, `HDS2102_LS` | 1,202,717 | 13B04F4A | 55807EC3 |
| V4.7.1 | `HDS2102S_LS`, `HDS2102_LS`, `HDS2102SE_LS` | 1,201,321 | 6B9C037A | 42DB5015 |
| V2.5.1 | `HDS2202S_LS`, `HDS2202_LS`, `HDS2202SE_LS` | 1,201,321 | 1A8279E0 | 42DB5015 |

- **One app for three version lines.** The app 42DB5015 is the same bytes in all 11 files of V8.8.2, V4.7.1 and
  V2.5.1 (SEEN, SHA-256). What differs between these lines is the FPGA image.
- The app 1565742D goes with two FPGA images (V3.3.3 and V5.6.3), which fits "first number = board line" (SAID). The
  FPGA image 2B7C123F goes with two apps; they differ in 47 bytes of one function, the gain trim.
- Not obtained: six files of OWON's download page (40 and 70 MHz, V3.3.3 to V6.1.0, see above), any V7 or V11
  file, the HDS320S file (SAID: 643,912 bytes, app only), a file of the HO52.
- Where the files came from: 22 from OWON's file server, one was the HDS307S file, eight from forum posts
  (V1.4.1, V1.5.1 for the HDS2102S, both V1.7.0, V5.6.2zz, V5.6.3, HDS272S V8.8.2 twice).

SHA-256 of the parts, to tell a file at hand:

| FPGA image | size | SHA-256 |
|---|---|---|
| 13B04F4A | 742,437 | `b2bc8134bb952012978eca3467a597bbe1c35e24b397ec6bcda3f01816deea27` |
| 1A8279E0 | 742,437 | `502512eb56da4d2bf50ee40a035bfe39d9a555fd0aaa9e3d6ff49a037509f2c2` |
| 2B7C123F | 739,307 | `63e9adb436b3eb651d6324d6c92634590a278487577aade992c66e16118afb6f` |
| 52D0CDF5 | 742,437 | `f8f0646eb8cc7e1b4f4f8bb6c33992003ef3d0cf8de8d1f9019bf08e7e8b5395` |
| 62732C27 | 742,437 | `e62e776b2fd539d228096aa97e0b4a1f9ff804344947cf9879cb2eaa5af8ed2b` |
| 65393868 | 742,437 | `d00584ea74af9edc3fb2e54eb55fb0ce14c8104880fb96c066620f3127862e33` |
| 65C83F62 | 741,631 | `afd0185af6e4ceee5738959692f48f5a10e112db6408a16d05be4fe2ab194162` |
| 6B9C037A | 742,437 | `2810bec7e914a6803f49f284af121f1ee0a6378e91a6598974edcdbd251f87d2` |
| A60655C3 | 739,307 | `c13a29b17386d19655d72e4c8ec7419ecd8210a1a2925551ae69b88e8f6d22be` |
| ABEE3D3F | 739,307 | `41da9f2a7b8471bf947f6c2f2296ce294bf37ea845bc5310377bccdefd48a013` |
| AD27BB6C | 739,307 | `8274863a66ec14f2433adced368fab662d50113e105e14825c740c251f295d5f` |
| E2D087CB | 741,631 | `7c758b499e94b363be3d4a42b3e5a7ad8a08caa51823e6f08047309a3ce8cd3d` |

| app | size | SHA-256 |
|---|---|---|
| 03E6ADF8 | 434,328 | `dc1365e276de5b11c5cfe40fd1784b7df336dedd834e2a0099f23e99e0fc688f` |
| 11179B4E | 456,512 | `265c0267c8c8f6208c60ecc39d0c862d6464c9fec1e84a016ab17ccc05212550` |
| 1565742D | 456,512 | `1f5586a80ef14cc51ef36651ef4bdf4620334363c38ac85c75172b67a44c4475` |
| 2A6D3111 | 458,164 | `3c961c32189a57862380f8ac94ea2fbd96063d4af897fcafe45fcde744073cf2` |
| 3C906D3F | 453,788 | `c2c59f61fd503511640c1b5b6bbfb37bb34301ad513e0f696c87f28799664db2` |
| 4231275B | 455,008 | `dbb25e118dbbfa9126c505ac9ff84def6b63ba872e9320938054ea1dea765f10` |
| 42DB5015 | 458,684 | `23f322cc4e8a143450fb2d9317530d2cc31cbee430ed073ee417b1fd859151c8` |
| 55807EC3 | 460,080 | `c0bc8243e68ad074d28ab129fb5d5372fddc0a3a19270c214257dd6eac88b00f` |
| A2CE5A69 | 453,788 | `f97434d2349a62494f0f16ec0d9fdca0f17ca3c8ac458351b020f9731331d7de` |
| C7D37430 | 456,628 | `f393a243b7b42ae3ec493d8c02dbc58df0c5df77d4d7242bd68e2c48633461e8` |

### The apps as files

| fact | grade |
|---|---|
| All 10 apps, and the app V3.0.1 of the read-out unit, are linked at 0x0800C800 and start at 0x0800C945. Found three ways that agree: text pointers, the write of the vector table address, the vectors and the start-up table. | SEEN |
| All use one RAM block of 64 KB from 0x20000000 and fill it to between 65,000 and 65,496 bytes. The first stack word is the end of the used RAM, a result of the link, not a chip size. | SEEN |
| How much RAM the MCU of a unit has does not follow from this. | OPEN; 64 KB read from the unit on the HDS307S |

### The FPGA images as files

The same in all 12 (SEEN): the chip code 0x00014C35 of the EG4X20, 1259 frames of 488 bytes, one full write of all
frames, two memory blocks with content (both hold settings of the clock circuits). No part of the design is absent
in a shorter file.

| file size | images | header kind | extra frame writes before the full write | memory blocks |
|---|---|---|---|---|
| 742,437 | 62732C27, 6B9C037A, 1A8279E0, 13B04F4A, 52D0CDF5, 65393868 | A: one more command, security bit clear | 14 writes, 17 frames | 92 |
| 741,631 | 65C83F62, E2D087CB | B: without that command, security bit set | 8 writes, 13 frames | 94 |
| 739,307 | 2B7C123F, A60655C3, ABEE3D3F, AD27BB6C | B | 8 writes, 13 frames | 92 |

- The three sizes come from these counts alone; the differences add up to the byte (SEEN).
- The extra writes go to frames that the full write covers again and add no content (SEEN). That they set up some
  cells early is a GUESS. That the two header kinds come from two versions or settings of OWON's build tool is
  a GUESS.
- The user code in the header does not name an image: one value stands in five images, another in four.

## 2. Bootloaders

Two bootloaders of OWON were read: the one of the HDS307S (V8.8.2) and the one of the read-out HDS2102S (tag `HDS2102S_LS`, app
V3.0.1). Which other units carry which bootloader is OPEN for every model.

| | HDS307S | HDS2102S read-out | grade |
|---|---|---|---|
| CRC-32 of the first 0x8004 bytes | D859BAE6 | DD1252DB | SEEN |
| used bytes | 0x8004 | 0x7FD0 | SEEN |
| first stack word, start address | 0x2000FA68, 0x08000145 | the same | SEEN |
| app base, status page, identity record ([what they hold](../flash.md#mcu-flash-512-kb)) | 0x0800C800, 0x0807D000, 0x0807D800 | the same, all fields at the same offsets | SEEN |
| family text, company text | `HDS200`, `OWON` | the same | SEEN |
| model text | `HDS307S` | `HDS2102S` | SEEN |
| display bytes of the record | type 1 | no type, letter U | SEEN |

It is the same program. One check of the main loop is shorter in the HDS2102S one (0x2C bytes of code and two limit
words), the rest is moved by 0x34 bytes: file system, both flash drivers, the flasher and all texts are equal (SEEN,
instruction by instruction with every branch target and constant).

The check that differs: if the third word of the status page holds a number inside certain ranges, the bootloader
writes it as text into the serial number field of the identity record. That of the HDS307S accepts five ranges, the other
three narrower ones that lie inside them, so that of the HDS307S is the later build (GUESS). The word is erased in both units, so the
check does nothing there (SEEN; the behaviour SIMULATED). It is not a model or downgrade check.

### What an update file must pass

The same in both bootloaders (SEEN; every row below SIMULATED):

1. The title text, then the CRC-32 of the file.
2. The tag of the file equals the tag of the identity record, as exact text. Else error 3.
3. A version text that ends in `z`: "Forced upgrade", no compare. Else the first number must be **equal**, and the
   second and third together not lower. Else error 4.

Neither the model text nor a board number is read. So "not older" is too weak: a newer first number is refused too.

| unit | file | answer |
|---|---|---|
| HDS2102S V3.0.1 | OWON's V4.7.1 for the same tag | error 4, nothing written |
| HDS2102S V3.0.1 | OWON's V2.0.4 for the same tag | error 4 |
| HDS2102S V3.0.1 | the HDS307S file V8.8.2 | error 3 |
| HDS2102S V3.0.1 | a file made for the test: same tag, version text V3.0.0 | error 4 |
| HDS2102S V3.0.1 | made for the test: V3.0.1, V3.1.0 | accepted, written, app started |
| HDS2102S V3.0.1 | made for the test: version text ending in `z` | "Forced upgrade", written |
| HDS307S V8.8.2 | its own V8.8.2 | accepted |
| HDS307S V8.8.2 | OWON's `HDS2102S_LS` V4.7.1 | error 3 |
| HDS307S V8.8.2 | made for the test: V9.0.0, V7.9.9, V8.8.1 | error 4 |

The `Scope.upp` of Re:OWON, one file for each tag (`toolchain/package/upp.py`), all SIMULATED; a release has those of the board `hds307s`. "With the tag" = the test wrote this tag
and version into the identity record. A bootloader of these other models was not read.

| bootloader and record | file | answer |
|---|---|---|
| that of the HDS307S, with the tags `HDS272SE_1`, `HDS272S_1`, `HDS272_1`, `HDS242S_1`, `HDS242_1`, V8.8.2 | the V8.8.2 of the same tag | accepted, written, loader started |
| that of the HDS2102S, with the tags `HDS2102S_LS`, `HDS2102_LS`, `HDS2102SE_LS`, V4.7.1 | the V4.7.1 of the same tag | accepted, written, loader started |
| that of the board of the file, with the tag of another model (two for each file) | each of the eight files | error 3, nothing written |
| HDS307S with V8.0.1, HDS2102S with V4.0.0 | the one of the same tag | accepted; the record then holds the version of the file |
| HDS2102S as read out, V3.0.1 | V4.7.1 for `HDS2102S_LS` | error 4, nothing written |
| HDS2102S as read out, V3.0.1 | V4.7.1 for `HDS2102_LS`, `HDS2102SE_LS` | error 3, nothing written |

- An accepted run does the same in both: the app is written from 0x0800C800, no reset. With an FPGA image in the file
  the whole FPGA flash is erased and the image written from 0. A file without one (that of Re:OWON) leaves the FPGA
  flash as it is: no erase, no write. Afterwards the bootloader is unchanged; in the identity area only the version text and
  one more word change.
- The accepted runs show the way through the bootloader only. They do not show that a V4.7.1 fits a board that came
  with V3.0.1. The first number is the board line (SAID), so a forced file is no proposal.
- SAID by owners: units on V8.0.1, V8.1.0 and V8.6.4 took OWON's V8.8.2.

### The Re:OWON loader on the bootloader of the HDS2102S

It would write nothing (SEEN in our source; not run against the read-out). The installer stops at `*IDN?`. If it did
not, the loader finds neither the Re:OWON bootloader nor the original one of the HDS307S, takes the layout as unknown and keeps every
area read-only. The check value is the one check of the loader that stops it: the app base and the erased page before
it are as in the HDS307S. A second known bootloader would need its own check value over its own length.

### Every way through the bootloader

Read in both bootloaders to the end of the main loop at 0x080041F8 (SEEN, not run). Addresses are those of the HDS307S; behind the
serial number check the HDS2102S one lies 0x34 lower.

- **The flag is the only entry into the updater.** The third word of the status page (0x0807D008) must be 1 at the start.
  The updater is called from one place, and only the flag leads there.
- **The flag is cleared before the update starts** (0x0800424C). Then the updater waits until FPGA register 0x49
  reads 1, without a time limit (0x080075A8). If the FPGA does not answer, nothing is erased; the watchdog resets, and the next start goes to the app.

| what could be an entry | what it does | grade |
|---|---|---|
| power key (PA0) | pressed again after it was released: power off. No other key is read | SEEN |
| app empty, or its first word is no RAM address | no jump. The loop runs on, feeds the watchdog and tries again until the power key | SEEN |
| app with a good first word but a wrong start address | the jump is made (0x08000D78 tests the first word only). A fault then ends in the watchdog reset | SEEN; the reset itself GUESS |
| watchdog | started before the loop, about 19 s by its settings. No reset cause is read and no starts are counted | SEEN |
| USB | code for its interrupt is there, but nothing on the way through the main loop sets the USB block up | SEEN |
| serial port, 115200 baud | the interrupt compares the bytes with the word `start` and stores a mark that the main loop never reads | SEEN |

So a scope whose app area holds something that starts but cannot set the flag has no way back through OWON's bootloader.

### From power-on to the update flag in the app 42DB5015

SEEN in the app unless a line says else; not run for this question.

1. Pins, clock, power hold (PA1). No FPGA answer is used.
2. **Wait until FPGA register 0x49 reads 1** (0x080445CC), without a time limit and without feeding the watchdog.
3. Settings, identity record, file system, USB. The app compares a check value over itself and the FPGA flash with the
   status page; if it differs, it stores the new one and goes on.
4. Main loop: keys, menu, screen, commands.
5. The flag is set in two places: the upgrade item of the menu (0x08022866), and one key held for 3.5 s (0x08037594). Both write the
   status page at once and look for no file. Which key it is was not read.
6. The app does not restart by itself there. The user switches it off and on; a command that resets the MCU exists too.

| FPGA | what the app does | grade |
|---|---|---|
| none, or register 0x49 does not read 1 | stops at step 2 with no message. The watchdog of the bootloader resets it about every 19 s. The flag is never set | SEEN; the resets GUESS |
| an older OWON image | passes step 2 if the image answers 1. The nine other apps of the files and V3.0.1 wait for the same value of the same register, so their images should | the waits SEEN, the answer of the images GUESS |
| the same, after step 2 | no wait without a limit up to the main loop, and no compare of an FPGA id or version was found. Waits for the converters have a count | SEEN |

- One wait without a limit is left in the main loop: saving a picture of the screen waits for an FPGA register. The way to the flag does not need it.
- Whether the menu can be read on the screen with an older image is OPEN: the FPGA drives the display, and the registers of the older images were not compared.
  The held key needs no menu.
- The code of the measuring pages that is reached only through tables was not checked for waits.

**What the start depends on.** Pins, clock, power hold and the wait for the FPGA run before the identity record is read, so
they cannot depend on it (SEEN). The kind of USB device is chosen by a setting, not by the tag (SEEN). The code of the
palette and the first screen does not read the record (SEEN). The tag is used after the wait, for the functions of section 5. This fits the boots per tag, with equal
pins and clocks ([section 5](#a-boot-per-tag), SIMULATED). It says nothing about other wiring on a board that was not seen.

### The app of the read-out unit

V3.0.1, 432,952 bytes, CRC-32 22825AA2. It is none of the ten apps of the files. Its end follows from the start-up
table, the same rule that gives the exact size in all ten (SEEN). Whether it was read without a fault is not shown:
the unit's check word covers app and FPGA flash together, and the FPGA flash is not in the read-out.

## 3. The original apps against each other

Eleven apps: the ten of the files and V3.0.1. Static reading, function by function, against 42DB5015; it does not
show which chips are fitted. "Absent" means that the search did not find it.

| | V1.7.0 | V4.6.1 to V5.7.1, V1.4.1, V1.5.1 | V6.1.0 | V2.0.4 | V3.0.1 | 42DB5015 |
|---|---|---|---|---|---|---|
| tags it ships for | no ending | `_1` | `_1` | `_LS` 100 MHz | `_LS` (one unit) | all of V8.8.2, V4.7.1, V2.5.1 |
| FPGA registers written / read | 116 / 33 | 123 / 61 | 123 / 61 | 125 / 61 | 126 / 61 | 126 / 61 |
| samples per clock it can set | 1, 2 | 1, 2, 4 | 1, 2, 4 | 1, 2, 4 | 1, 2, 4, 8 | 1, 2, 4, 8 |
| meter | same protocol; no cap of the top range | same | same | same | same | same; range names by tag |
| display set-up | none | by letter | by letter | by letter | by letter | type bytes first, then letter |
| front end: relay and gain codes of the 15 ranges | common | common | common | common | common, in two tables | common, in two tables; a third with other codes |
| channel order and bandwidth bit | plain | plain | plain | swapped, inverted | by tag | by tag |
| converter set-up words | none | path A | path A | path B | A or B by tag | A or B by tag |
| generator rest values | set | set | set | not set | by tag | by tag |
| tests on the tag | `S`, `E` | also `10`, digits, `_1` | also `_1` or `_LS` | as V6.1.0 | also `20`, `_LS` | also `-5`, `U` |
| functions equal to 42DB5015 | 548 of 1006 | 598 to 604 of about 1095 | 614 of 1099 | 608 of 1106 | 632 of 1123 | 1253 |

Common to all eleven (SEEN):

- The memory map: app at 0x0800C800, status page 0x0807D000, identity record 0x0807D800.
- The FPGA bus: same MCU pins and modes, same access functions, same timing set-up. The register map is one map that
  only grew: a register keeps its number in every app.
- The key matrix pins, the meter line (9600 baud) and its range switch lines, the pins of the light, the flash chips,
  power and USB.
- The meter protocol: receive, commands and frame decode. No app checks a sum in the frame. Same protocol: SEEN; same
  chip: GUESS.
- The picture: 320 x 240, sent to the FPGA. No app sets up a display bus on the MCU.

What differs between the apps (SEEN; that hardware is the reason is a GUESS in every row):

- **MCU pins.** PC3 and PC5 are analog inputs in V3.0.1 and 42DB5015. In the nine others PC3 is an input with
  pull-up (and once an open-drain output in all but V1.7.0), PC5 is not set. V1.7.0 reads analog channel 10 in place
  of 13. 42DB5015 ships for tags whose earlier app was V4.6.1 or V6.1.0, which speaks against a board difference
  there. What hangs on PC3 is OPEN.
- **Converter set-up.** Two paths to the same serial register, never both in one app before V3.0.1. Path A serves
  the first 100 MHz converter, path B the converter of the `_LS` boards. V2.0.4 is the only app that takes path B
  without a tag test (GUESS: built for that converter only).
- **Key scan.** V2.0.4, V6.1.0 and V3.0.1 share the scan function of 42DB5015; the seven others have an older one.
- **Gain trim.** The same code from V1.5.1 on. Before it there are four other forms: V1.7.0; V4.6.1 and V5.6.2; V1.4.1; V5.6.3 and
  V5.7.1.
- V3.0.1 is the first app with the 1 GSa/s setting.

Descent (GUESS from the shares of equal functions; version numbers count per product line, not in time): V1.7.0,
then V4.6.1 and V5.6.2, V1.4.1, V5.6.3 and V5.7.1, V1.5.1, then two branches V6.1.0 and V2.0.4, then V3.0.1, then
42DB5015 after a larger rework. The three product lines are one source tree.

Not compared: the offset path and its calibration fields, the amplitude bands and shapes of the generator, the
places of menus.

## 4. Display kinds

The kind is read from the identity record, not from the tag (SEEN).

| kind | named by | what the app sends to the display port of the FPGA | which apps |
|---|---|---|---|
| type 1, type 2 | two type bytes | 48 words of 16 bits; the two types differ in three of them | 42DB5015 only, before the letter |
| letter U | the letter byte | one word of 16 bits: one panel register with the voltage byte of the record | all but V1.7.0 |
| letter Z | the letter byte | nothing | all but V1.7.0 |
| any other letter | the letter byte | six words of 32 bits: index and value for three panel registers, the last value is the voltage byte | all but V1.7.0 |
| (V1.7.0) | reads none of the bytes | nothing | |

- The lamp curve is one square curve in all apps; letter U raises it by 130 per mille.
- Known units: the HDS307S is type 1, the read-out HDS2102S is letter U. No unit with another letter is known.
- Our firmware sends for the letters U and Z what the original app sends (SIMULATED run against our host test).
- For any other letter ours sends nothing. The FPGA image of the HDS307S cannot carry the six words: it sends only
  the upper half of each (SIMULATED). So on an HDS307S OWON's app does not set up such a panel either. That such
  a panel needs the words is a GUESS. How each FPGA image sends these words: [boards](boards.md#7-display-port).

## 5. What the app does per tag

The app 42DB5015 holds no model name. 174 places depend on the model: 171 test the tag, 3 the display letter
(SEEN, counted in the binary). Characters are counted from 1.

| test | true for | places | carries |
|---|---|---|---|
| `10` at characters 5, 6 | HDS2102, both `_1` and `_LS` | 34 | acquisition |
| `20` there | HDS2202 | 23 | acquisition, fastest time bases |
| `-` at character 5 and `5` at character 7, as in `HDS2-25` | no tag of the files (GUESS: HDS25) | 8 | limits, no bandwidth item |
| `4`, `5`, `7` at character 5 | HDS242, HDS252 (HO52), HDS272 | 3 each | frequency limit, gain trim path |
| `S` before the `_` | every S and SE tag | 4 | generator |
| `E` anywhere | SE tags | 21 | generator top, meter, limits |
| `_LS` | `_LS` tags | 45 | acquisition |
| `_1` or `_LS` | all but the tags without ending | 2 | offset calibration limits |
| `U` anywhere | no tag of the files | 25 | meter range names and overload limits, two menu items |
| display kind letter U (not the tag) | by record | 3 | gain trim path, a hidden menu step |

23 of the places only draw menu text. One more test in the menu code always answers yes, so three menu choices that
look tag dependent are the same for every tag. No test switches the meter off.

### By function

| function | 40, 70 MHz `_1` | HDS307S (`HDS272SE_1`) | HDS2102 `_1` | HDS2102 `_LS` | HDS2202 `_LS` | grade |
|---|---|---|---|---|---|---|
| generator present | with `S` | yes | with `S` | with `S` | with `S` | SEEN |
| generator top frequency | 25 MHz | 30 MHz | 25 MHz | 25 MHz, 30 with `E` | 25 MHz, 30 with `E` | SEEN |
| built-in waveforms | 3 pages | 6 pages | 3 | 3, 6 with `E` | 3, 6 with `E` | SEEN |
| generator rest values at on and off | set | set | set | not set | not set | SEEN |
| meter | top range capped | full ranges | capped | capped, full with `E` | capped, full with `E` | SEEN |
| counter limit, one channel / both | `4`: 48 / 24 MHz; `7`: 84 / 42 MHz | 96 / 48 MHz | 120 / 60 MHz | 120 MHz | 240 MHz | SEEN |
| samples per clock the code can set | 1, 2, 4 | 1, 2, 4 | 1, 2, 4 | 1, 2, 4 | up to 8 (1 GSa/s) | SEEN |
| fastest time bases | common | common | own start | own start | also 1 ns and 2 ns | SEEN |
| [range table](../frontend.md#ranges) (relay, gain code) | first | first | first | the same codes, channel bits swapped | second or third by a text in the record, swapped | SEEN |
| bandwidth limit bit | plain | plain | plain | inverted | inverted | SEEN, SIMULATED |
| gain trim | two FPGA registers | the same | the same, other cells | six serial words per channel | six serial words per channel | SEEN, SIMULATED |
| offset calibration | limits 10 to 30000 | the same | the same | the same | the same | SEEN |
| converter set-up | none | none | serial words, also per range | serial words by the other writer | the same, more words | SEEN |
| clock phase | one value, FPGA registers 0xD0 and 0xD1 | the same | not written at load | two delays inside the converter, by serial words | the same, and 0xD0, 0xD1 | SEEN, SIMULATED |

- Samples per clock on the HDS307S: 1 with two channels, 2 with one. The value 4 belongs to 500 MSa/s, which the HDS307S does
  not use; the register has only 2 bits in its FPGA image.
- Clock phase: 0xD0 holds the value, a write of 0xD1 applies it. The boot writes 0xD1 for `_LS` tags too, and 0xD0 for
  HDS2202, but no such register was found in the FPGA images of these boards ([registers](boards.md#5-registers)).
- A tag like `HDS2-25`: generator top 10 MHz, counter limit 30 MHz, bandwidth setting not stored.
- A tag without ending: other sign and limits in the offset calibration.
- The 40 and 70 MHz `_1` tags differ from the HDS307S in no acquisition register. They differ in the generator,
  the meter, the counter limit and menus.

### A boot per tag

The app was booted in an emulator once per tag, with the flash of an HDS307S and only the tag changed, to the main
loop, with default settings. All rows SIMULATED. Each boot ran twice with equal logs.

| tags | boot |
|---|---|
| `HDS272SE_1`, `HDS272S_1`, `HDS272_1`, `HDS242S_1`, `HDS242_1` | A: all five write exactly the same FPGA registers, serial words and MCU pins |
| `HDS2102_LS`, `HDS2102S_LS`, `HDS2102SE_LS` | B |
| `HDS2202_LS`, `HDS2202S_LS`, `HDS2202SE_LS` | C |
| `HDS320S_1` (assumed for this run; the tag that owners report for the HDS320S is `HDS2202SE_LSc`) | D |

| step | A | B | C | D |
|---|---|---|---|---|
| words on the second serial bus (clock chip 8V97051) | none | none | 8 words of 32 bits, sent twice | as C |
| words to register 0xF9 (link reset and two control lines) | none | 6 | 6 | none |
| converter set-up words | none | 32 | 32, four differ from B | 11 others, one converter only |
| bandwidth limit register | 0 | all ones | all ones | 0 |
| gain trim | two registers | 12 serial words | 12 serial words | two registers |
| first gain code | one value | another | as B | as A |
| two set-up registers of the capture | both written | one | both | both |
| trigger and depth registers | reference | same | three differ by 1 | four differ |

- `S` and `E` change nothing in this boot. The MCU pin set-up, pin levels and clock enables are the same for all
  tags.
- `*IDN?` answers the model text of the record, not the tag. `:MODel?` answers the tag.
- The set-up words are given as counts and places. Their values and most of their meaning are not published here.
- **The record decides how the converters start.** With the record of the read-out HDS2102S, the boot sends the 12
  gain words only. The set-up comes with a later start. One pass is 6 words to 0xF9 and 38 converter words, then a wait
  on one FPGA register; if that register answers 0 there is one pass, else five. After the last pass 16 converter words
  follow once: 4 that switch the test pattern off and the 12 gain words. That makes 54 or 206 converter words. One byte of the record selects this way; the HDS307S has the other value. GUESS: the later start aligns the
  converter clock with a test pattern and the register reports the result. What a real FPGA answers is OPEN.
- Limits of the runs: no acquisition, no key, no change of time base or range, no saved settings. Every tag but
  one ran on the calibration record of an HDS307S, so trim values are not those of such a unit. The boot waits on
  one FPGA register without a time limit; the emulator answers it at once. 62 of the 174 test places are reached.
- The generator set-up at boot is skipped without `S` only on the path with saved settings (SEEN); the run with
  defaults does not show it, because the tag is read later than these tests.

The order of the samples in the LVDS images and the lane group of each channel:
[boards](boards.md#lanes-of-the-two-ls-groups).

## 6. The start from RAM

Our installer starts its loader from RAM through one service command of the original app
([how](../stock-ram-launch.md)).

| app | versions | the download command | grade |
|---|---|---|---|
| 42DB5015 | V8.8.2, V4.7.1, V2.5.1 | present, with six more service commands | SEEN |
| the nine other apps of the files, V1.4.1 to V6.1.0 | | absent | SEEN |
| V3.0.1 (read-out) | | absent | SEEN |

- The scan that finds the command finds the common commands in every app, so the absence is real.
- The start is proven on a unit only for the HDS307S with V8.8.2. The installer accepts no other answer to `*IDN?`.
- V4.7.1 and V2.5.1 are the same app bytes, so the addresses that the start uses are the same there. Whether the
  start works on such a unit is not shown, and our FPGA image must not follow it there.
- An older unit can probably not take OWON's V8.8.2 first: the two bootloaders that were read refuse another first
  version number (section 2). That the ones of older units do so too is a GUESS; none was read.
- For the nine older apps there is nothing to start through. A way in would need SWD.

In the emulator the app 42DB5015 starts and takes the download command (SIMULATED). The copy to RAM and the jump
have not run there, and the older apps have not been started in it: the emulator is built for 42DB5015.

## 7. What our firmware ties to the HDS307S

- Model and tag are constants: the USB names, the About page, `*IDN?`, `:MODel?` and the tag in the screen data.
  The tag of the record is read in one place, for `_LS`, for the bandwidth bit.
- The generator range, the meter ranges, the counter limit and the menus are those of the HDS307S.
- The gates that stop an install elsewhere: [overview](index.md#6-what-keeps-our-firmware-off-another-device-today).
