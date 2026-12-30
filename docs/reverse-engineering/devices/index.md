# Other OWON devices

Re:OWON was written on an HDS307S. OWON sells a line of handheld scopes that share parts of its design, and other
brands sell some of them under their own names. This page says which devices there are, how they group, and for each
group what is known, what an owner of such a scope would have to read out, and what stays open.

**Can you install it on another scope?** Yes, on the models in the table of the
[installation page](https://github.com/Re-OWON/installer/blob/HEAD/INSTALL.md). The installer refuses every other scope (section 6): find its row by
tag and version in [section 2](#2-devices-and-groups); with a read-out ([section 5](#5-what-an-owner-would-read-out)) you can help to change that.

**Tried on an HDS307S only.** The comparison rests on OWON's update files, on one flash read-out of one HDS2102S, on published teardowns and on forum reports.

- [Firmware of the devices](firmware.md): update files, bootloaders, what the original app does per model.
- [Boards and FPGA images](boards.md): converters, clocks, FPGA pins, which image fits which board.
- [Balls by FPGA image](board-pins.md): the ball tables behind that page.

## Grades

| grade | meaning |
|---|---|
| SEEN | read here in a file of OWON, in a read-out or on a published photo |
| SIMULATED | a run of the original app or of a decoded FPGA image in an emulator or simulator shows it |
| SAID | one person's word (forum post, teardown text, another project); not checked here |
| GUESS | concluded, no direct proof |
| OPEN | not known; the row says what would settle it |

A file shows what a program or an FPGA image does. It does not show which part is soldered on a board. "Same image"
and "same app" are SEEN; "same board" is a GUESS in every row until an owner has read out one unit and
photographed its board.

## 1. Three marks tell a unit's group

A model name alone does not tell the group: an HDS272S can belong to two of them.

| mark | where | what it tells | grade |
|---|---|---|---|
| tag | identity record in the MCU flash ([where](../flash.md#mcu-flash-512-kb)), answer to `:MODel?`; the update file carries the same text | characters 5 and 6: bandwidth (`42`, `52`, `72`, `10`, `20`); `S`: generator; `E`: the HDS300 series; ending `_1` or `_LS`: converter family | SEEN in the original app, SAID by owners |
| first number of the version | About page, `*IDN?` | the board line inside one tag family. The bootloader refuses a file with another first number (SIMULATED, two bootloaders) | SAID by OWON's support; the board prints below do not follow it one to one |
| flash size of the MCU | chip marking | 512 KB or 1 MB. 1 MB chips were fitted before the 1 MB layout came, so the size alone proves nothing | SEEN on photos |

The first number is a key only inside one tag family: V4.6.1 (tag `HDS272S_1`) and V4.7.1 (tag `HDS2102S_LS`) share
neither app nor FPGA image.

An HDS307S answers `OWON,HDS307S,<serial>,V8.8.2` to `*IDN?` (model, serial number, version) and `HDS272SE_1` to `:MODel?` (the tag).

Which update file of OWON a scope takes: [What an update file must pass](firmware.md#what-an-update-file-must-pass). A forced
file can put the FPGA image of another board on the scope.

Board prints that owners reported for the version lines (all SAID):

| version line | board print | models |
|---|---|---|
| V3.x | HDS200-MAIN-V2.0, V2.1 | HDS272S, HDS242S, Multicomp MP720781 |
| V4.6 | V2.1 | HDS272S |
| V5.x | V3.0 | HDS272S |
| V7.1.1 | V2.1 | HDS272S |
| V8.x | 3.2, V3.3, V3.4 | HDS242S, Hanmatek HO52, HDS272S |
| V4.x of the 100 MHz models | main_V1.1.1, V1.3 | HDS2102S, Hanmatek HO102S |
| V11.x | a board with 1 MB flash | HDS242S |

The board print of an HDS307S has never been read.

## 2. Devices and groups

Board groups, named after the path from the converter to the FPGA:

- **Parallel**: two 8-bit sample buses, single-ended, clock from the FPGA. The HDS307S.
- **Parallel, older image**: the same FPGA pins in older FPGA images of the 40 and 70 MHz models.
- **Nine-pair**: 9 LVDS pairs, the first 100 MHz models (tag `_1`).
- **LS-4** and **LS-8**: 16 LVDS lanes (a lane = one pair that carries one bit of each sample), capture clock
  from the board (tag `_LS`). Per channel and main clock (the 125 MHz clock of the FPGA's sample logic) 4 samples at the
  100 MHz models, 8 at the 200 MHz models.
- **1 MB board**: the later board with 1 MB flash and another memory map.

| devices | tag | versions of OWON's files | FPGA image | group | strongest evidence |
|---|---|---|---|---|---|
| HDS307S | `HDS272SE_1` | V8.8.2 | 62732C27 | parallel | the reference; own unit |
| HDS272S, HDS272, HDS242S, HDS242 on V8.x | `HDS272S_1`, `HDS272_1`, `HDS242S_1`, `HDS242_1` | V8.8.2 | 62732C27 | parallel | SEEN: the files hold the app and the FPGA image of the HDS307S, byte for byte; they differ in tag and header check value only |
| Hanmatek HO52 on V8.x | `HDS252_1` | none at hand | 62732C27 (SAID) | parallel (SAID) | SAID: holds the app and FPGA image of the HDS242 V8.8.2 file under its own tag (how they got on it is not known), answers `OWON,HO52,...`; no generator; battery soldered in |
| HDS25S, HDS25 | not known | none | not known | parallel (GUESS) | SAID: one HDS25S came with V8.8.2. SEEN: the app has a test that fits a tag like `HDS2-25`; that it is this model is a GUESS |
| Abestop AT252 | not known | none | not known | parallel (SAID) | SAID: OWON sent a file with tag `HDS272_1`, V8.8.1, for it; the board carries the OWON name |
| HDS272S, HDS242 line on V5.6 to V6.1 | `_1` tags | V5.6.2zz, V5.6.3, V5.7.1, V6.1.0 | AD27BB6C, 2B7C123F, ABEE3D3F | parallel, older image | SEEN: every FPGA pin in the same direction as ours |
| the same on V3.3 and V4.6 | `_1` tags | V3.3.3, V4.6.1 | E2D087CB, A60655C3 | parallel, older image | SEEN: the same but one display line (data enable) is unused there |
| HDS272S, HDS242S on V1.7 | `HDS272S`, `HDS242S` (no ending) | V1.7.0, V1.7.0zz | 65C83F62 | parallel, older image | SEEN: as V3.3; other input register mode; one MCU analog channel differs |
| the same models on V7.x | not known | none | not known | parallel, older image (GUESS) | SAID: 512 KB MCU, board V2.1, V7.1.1 |
| HDS2102S, HDS2102 with tag `_1` | `HDS2102S_1`, `HDS2102_1` | V1.4.1, V1.5.1 | 65393868, 52D0CDF5 | nine-pair | SEEN: converter marked HAD1511 and DAC904E on a teardown photo; own FPGA images with a pin-out of their own |
| HDS2102S, HDS2102, HDS310S with tag `_LS`; Hanmatek HO102S | `HDS2102S_LS`, `HDS2102_LS`, `HDS2102SE_LS` | V2.0.4, V4.7.1 | 13B04F4A, 6B9C037A | LS-4 | SEEN: V4.7.1 holds the app of the HDS307S and its own FPGA image with 16 LVDS inputs. SAID: EG4X20BG256, a converter marked "LINSI" |
| HDS2202S, HDS2202, HDS3202S | `HDS2202S_LS`, `HDS2202_LS`, `HDS2202SE_LS` | V2.5.1 | 1A8279E0 | LS-8 | SEEN on photos: EG4X20BG256, converter LS08D1500, clock chip 8V97051, GD32F303VET6. SEEN: the app of the HDS307S, own FPGA image with 16 LVDS inputs |
| HDS320S on V6.1.0 | `HDS2202SE_LSc` (SAID) | none at hand | none in the file (SAID) | 1 MB board (GUESS) | SAID: a file with the app only, 1 MB layout. Nobody has opened one in public |
| HDS242S and others on V11.x | not known | none at hand | not known | 1 MB board | SAID: 1 MB flash, 96 KB RAM, app at 0x0800D000, identity at 0x080FD000 |
| Victor VC240S | not known | none | not known | OPEN | SAID: board "MB V3.3.2", like an HDS242 board |
| Multicomp Pro MP720780 to MP720783 | not known | none | not known | OPEN | SAID: one MP720781 is an HDS242S with board V2.0 and V3.0.0 |
| Voltcraft DSO-2072H | not known | none | not known | OPEN | GUESS from equal figures in a shop |
| HDS241, HDS271 (one channel), HDS2102A | not known | none | not known | OPEN | SEEN on OWON's pages only: 24000 counts and one channel; the same PC program as the HDS200 |

The HDS310S and the HDS3202S stand in the LS-4 and LS-8 rows because OWON's files for them carry the tags `HDS2102SE_LS`
and `HDS2202SE_LS`. That their boards equal those of the HDS2102S and HDS2202S is not shown. Against a forum claim,
the HDS310S file is not the HDS2202S file: the app is the same, the FPGA image is not (SEEN).

Not of this platform (SAID, nothing more is needed): OWON HDS120 and HDS160 (meter chip HY3131, 2.8 inch), the
OWON HDS-N line (Samsung SC32442, Xilinx XC3S400A), Hantek 2D72 (STM32F103, Lattice XO2), FNIRSI 1013D and 1014D
(Allwinner F1C100s, Anlogic EF2). No handheld of another company with a GD32F303 and an EG4X20 was found.

## 3. Part by part

| item | HDS307S | 242, 272 on V8 | 272S, board V2.1 | 2102S `_1` | 100 MHz `_LS` | 2202S | V11, HDS320S |
|---|---|---|---|---|---|---|---|
| MCU | GD32F303, 512 KB, 64 KB RAM (read from the unit) | same app (SEEN) | GD32F303VET6 (SAID) | GD32F303VGT6 (SEEN, photo) | 512 KB (SAID, HO102S) | VET6 (SEEN, photo) | 1 MB, 96 KB (SAID) |
| FPGA | EG4X20BG256 | same image (SEEN) | EG4X20BG256 (SEEN, photo); other image | marking not legible; other image | EG4X20BG256 (SAID); other image | EG4X20BG256 (SEEN, photo); other image | OPEN |
| chip code in the FPGA image | 0x00014C35 | same (SEEN) | same (SEEN) | same (SEEN) | same (SEEN) | same (SEEN) | OPEN |
| converter inputs of the image | 16, single-ended 1.8 V | same image | same pins (SEEN) | 9 LVDS pairs, other pins (SEEN) | 16 LVDS pairs (SEEN) | 16 LVDS pairs (SEEN) | OPEN |
| converter | MXT2088 (type likely) | GUESS: same, from the same image | MXT2088 (SAID) | HAD1511 (SEEN, photo) | "LINSI NTAY3" (SAID, HO102S) | LS08D1500 and clock chip 8V97051 (SEEN, photo) | OPEN |
| generator converter | DAC904E (type likely) | S models only | DAC904E (SAID) | DAC904E (SEEN, photo) | OPEN | DAC904E (SEEN, photo) | OPEN |
| meter chip | marking removed | same protocol in the app (SEEN) | "DM1106EN" (SAID) | same (SAID) | same protocol in the app (SEEN) | same (SAID) | program differs (SAID) |
| display | 320 x 240, kind "type 1" | kind not known | 320 x 240 (SAID) | "slightly different model" (SAID) | one unit: kind letter U (SEEN) | OPEN | OPEN |
| FPGA flash | 2 MB | OPEN | OPEN | OPEN | OPEN | GD25Q16 (SEEN, photo) | no FPGA part in the file (SAID) |
| charger | SGM41511 | OPEN | BQ25616J (SAID) | OPEN | OPEN | SGM41521 (SAID) | OPEN |
| app base in the MCU flash | 0x0800C800 | same (SEEN) | same (SEEN) | same (SEEN) | same (SEEN) | same (SEEN) | 0x0800D000 (SAID) |
| update file format | `Scope.upp` | same (SEEN) | same (SEEN) | same (SEEN) | same (SEEN) | same (SEEN) | same, app only (SAID) |

The oscillator beside the FPGA of an HDS2202S is marked 10.000M (SEEN, photo).

## 4. Per group: shown without a unit, what an owner must give, open

### Parallel, V8.x: HDS272S, HDS272, HDS242S, HDS242

| | |
|---|---|
| shown without a unit | The update files hold the app and the FPGA image of the HDS307S (SEEN). The original app, booted in an emulator once per tag, writes the same FPGA registers, serial words and MCU pins for all five `_1` tags (SIMULATED, boot with default settings). What it does differently: generator up to 25 MHz and not 30, no generator without `S`, lower frequency limit of the counter, other meter ranges, shorter menus (SEEN, [firmware](firmware.md#5-what-the-app-does-per-tag)). |
| result | Nothing was found against our FPGA image. Our MCU firmware would need the model from the unit's record and a row of limits per tag; today it shows and does the HDS307S on any unit. |
| an owner must give | Items 1 to 3 of section 5. |
| open | The bootloader (only that of the HDS307S was read), the display kind, the parts on a V8 board, any analog fact. |

### Parallel, older image: 40 and 70 MHz models on V1 to V7

| | |
|---|---|
| shown without a unit | Six FPGA images of their own; none is the image of V8.8.2 (SEEN). V5.6 to V6.1: every FPGA pin in the same direction as ours. V1.7 to V4.6: the same but the display line "data enable" is unused, and two of the images run the display at an 8 MHz pixel clock (SEEN). Same app base, bus, key and meter pins in all older apps; one MCU pin (PC3) is a pulled-up input there and analog in V8.8.2; V1.7.0 uses another MCU analog channel (SEEN). |
| result | Nothing was found against the pins of our FPGA image. For V1.7 to V4.6 the display scan is not shown to fit. |
| an owner must give | A read-out over SWD (the debug port of the MCU, section 5). No other way in is known. |
| open | **Deferred until one such unit has been read over SWD.** No bootloader of these units was read. The two that were read refuse a file with another first version number, unless its version text ends in `z` ([rules](firmware.md#what-an-update-file-must-pass)); so OWON's V8.8.2 is not expected to go on (GUESS). The original apps before V8.8.2 lack the command that our installer starts through ([firmware](firmware.md#6-the-start-from-ram)). A way that erases the original firmware before a backup exists is not offered. Also open: what hangs on PC3, the converter type, the charger. |

### Nine-pair: HDS2102S, HDS2102 with tag `_1`

| | |
|---|---|
| shown without a unit | Own FPGA images with a pin-out of their own: LVDS inputs on other pins than LS-4. Our image would drive 5 pins that are inputs of the FPGA there (SEEN); that the converter drives them is a GUESS. The app of these versions knows no `_LS` and sets up the converter over a serial bus (SEEN). |
| result | Needs an FPGA image of its own, and not the one of LS-4. |
| open | Everything a unit shows: bootloader, clock source, front-end parts. No design work is planned for it. |

### LS-4 and LS-8: HDS2102(S), HDS310S, HO102S, HDS2202(S), HDS3202S

| | |
|---|---|
| shown without a unit | V4.7.1 and V2.5.1 hold the app of the HDS307S (SEEN). Their FPGA images take the samples over 16 LVDS lanes, 8 bit, 4 samples per channel and main clock at 100 MHz models, 8 at 200 MHz models (SIMULATED), with the capture clock coming from the board. The image for the HDS307S would drive 10 pins that are inputs of the FPGA there (SEEN); that the converter drives them is a GUESS. **It must never be started on such a scope.** The app sends set-up words to the converters, and on 200 MHz tags to a clock chip on a second serial bus (SIMULATED). One HDS2102S read-out: another bootloader than in the HDS307S, the same memory map, display kind U (SEEN). |
| result | Each group has an FPGA image of ours and a release file (section 6). The designs: [LVDS board](../../developer/50-lvds-board.md) for LS-4, [second LVDS board](../../developer/51-lvds-board-2202.md) for LS-8. |
| an owner can give | Items 1 to 3 of section 5. |
| open | Whether the clock circuit of the FPGA locks on the board's clock, the timing of 500 Mbit/s and 1 Gbit/s per lane, which lane group is channel 1, what the FPGA answers during the converter start, every analog fact. None of these can be shown without a unit. |

### 1 MB board: V11.x, HDS320S

| | |
|---|---|
| shown without a unit | Nothing. No file was obtained. |
| open | Bootloader, memory map (SAID: app at 0x0800D000), FPGA and converter type. Nobody has confirmed the FPGA type. |

## 5. What an owner would read out

In this order, per model. Nothing in it writes to the scope. Send it as an
[issue on GitHub](https://github.com/Re-OWON/firmware/issues). Do not attach the read-out of the flash there: the identity
record holds the serial number and the calibration of your scope. Say that you have it.

1. Model and version: System, System, page 2/2, About; over USB `*IDN?` and `:MODel?`. Never send a bare `#` or a
   set-only command with `?` to the original firmware: it hangs.
2. A read-out of the unit: a backup of the MCU flash, the check value of the bootloader, the identity record with
   tag, model text, version and the four display bytes (two type bytes, a letter, a voltage), the ID of the FPGA flash and the check value of the FPGA
   image in it. On the models and versions of the first row of section 6 the installer reads this over USB and writes these values
   to `report.txt`, without the serial number. Another model or version needs an SWD probe.
   The debug header of the HDS307S is in [Board and chips](../board.md), its flash layout in
   [Flash layouts](../flash.md#mcu-flash-512-kb): read all of 0x08000000 to 0x0807FFFF. Whether the header is the same on
   the other models, and whether their flash is protected against reading, is not known. If the probe reports a
   protection, stop there and change nothing.
3. A photo of the board with its prints and chip markings.

## 6. What keeps our firmware off another device today

| gate | effect |
|---|---|
| the installer reads `*IDN?` | goes on only for a model and version of the table `MODELS` in `installer/common/rl_stock.js`: the five parallel models with V8.8.2, HDS2102(S) and HDS310S with V4.7.1, HDS2202(S) and HDS3202S with V2.5.1 |
| the installer reads the model tag in the backup | each release file names its board, and the installer writes it only to a scope with a tag of that board: the five `_1` tags, the three of LS-4 or the three of LS-8 (`BOARDS` in `installer/common/rl_session.js`) |
| the installer reads the original FPGA image in the backup | an image that `ORIGINAL_IMAGES` in `installer/common/rl_session.js` does not list for the board: the install stops before the first write and goes on only with a yes of the owner |
| the RAM loader ([what it is](../stock-ram-launch.md)) checks the bootloader | writes only when the check value of the bootloader is that of a known original (CRC-32 D859BAE6 or DD1252DB over 0x8004 bytes) or the bootloader is the one of Re:OWON; any other: every area stays read-only |
| the tag in our file for the original bootloader | `HDS272SE_1`; an original bootloader with another tag refuses it (SIMULATED) |
| the identity record | read-only for the loader |

The rule for LS-4 is three marks together: the model tag (`HDS2102S_LS`, `HDS2102_LS` or `HDS2102SE_LS`), the original
firmware V4.7.1 and the original FPGA image 6B9C037A. For LS-8 they are the tag `HDS2202S_LS`, `HDS2202_LS` or `HDS2202SE_LS`,
V2.5.1 and 1A8279E0. A release has a file for each: `REOWON-HDS2102-HDS310S.UPP` for LS-4, `REOWON-HDS2202-HDS3202S.UPP` for LS-8, and
`REOWON-HDS307S-HDS272-HDS242.UPP` for the parallel board.

A scope of the LS-4 models with V2 or V3 has no way to our loader over USB: the loader starts only from V4.7.1, and OWON's
update takes only a file with the same first number of the version. Such a scope needs a read-out by debug probe (section 5)
before anything can be said about our firmware on it. The installer asks its owner for the model, the version and a photo
of the board.

Known gaps: the table of models in our app (`mcu/scope-core/src/model.rs`) has the five `_1` tags only. With an `_LS` tag
the app shows `unknown model` and offers no generator. The
loader does not hold the ID of the FPGA flash against a known one before it writes an image. An FPGA loads its image
by itself at power-on, so a wrong image cannot be stopped by the MCU after it was written.

## Sources

- OWON's update files: its download page `en.owon.com.cn/download.html` and forum posts; which files:
  [firmware](firmware.md#1-update-files).
- Teardowns by Kerry Wong, `kerrywong.com`: HDS272S (2021), HDS2102S (2022), HDS2202S (2023).
- EEVblog forum, thread "OWON HDS-200 handheld oscilloscope w/ builtin DMM/AWG": board prints, version lines, the
  rule of OWON's support on the first version number.
- The project OpenHDS (`github.com/FromAtotheZ/OpenHDS`), which patches the original app: its model list, issues
  and discussions are the source of most SAID rows on tags, memory maps and rebadged units. It runs on HDS2202S,
  HDS2102S, HDS242S, HDS242, HDS272, HO52 and HO102S; that shows the shared app, not a shared FPGA design.
- The project FreeHDS (`github.com/jlpoltrack/FreeHDS`), an FPGA image and firmware of its own on one HDS2202S: which half
  of the converter is which channel.
- Reviews of the HDS160 (Hackaday, Elektor), of the HDS3102M-N (EEVblog), of the Hantek 2D72 and the FNIRSI scopes.
