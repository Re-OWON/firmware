# Boards and FPGA images of the handheld line

Twelve original FPGA images from OWON's update packages for its handheld scopes were compared; all are for the EG4X20. Compared were pad directions and settings, PLL settings, the register decode, and for the LVDS images the path of the samples. This page gives the results by subject; the ball tables are in [Balls by FPGA image](board-pins.md). The HDS307S itself is described in [FPGA pins and clocks](../09-fpga-pinout.md).

Some facts come from the original firmware of these versions instead; its application part is called "the app" of a version here.

**Nothing on this page was tried on another scope than the HDS307S.** An image shows how OWON uses a ball, not what is soldered on the board.

Grades, given with each statement or table: as on the [overview](index.md#grades).

## 1. Images and board groups

An image is named by the CRC-32 of its file. The version is the one of the package it came in; version numbers count per product line, not in time.

| Group | Image | Version | Tags of the files |
|---|---|---|---|
| parallel | 62732C27 | V8.8.2 | HDS272SE_1 (HDS307S), HDS272S_1, HDS272_1, HDS242S_1, HDS242_1 |
| parallel | AD27BB6C | V5.6.2zz | HDS272S_1 |
| parallel | 2B7C123F | V5.6.3, V5.7.1 | HDS272S_1; V5.7.1 also HDS242S_1 |
| parallel | ABEE3D3F | V6.1.0 | HDS272S_1, HDS242S_1 |
| parallel | E2D087CB | V3.3.3 | HDS272S_1, HDS272_1 |
| parallel | A60655C3 | V4.6.1 | HDS242_1, HDS242S_1, HDS272_1, HDS272S_1 |
| parallel | 65C83F62 | V1.7.0, V1.7.0zz | HDS242S, HDS272S |
| LS-4 | 6B9C037A | V4.7.1 | HDS2102_LS, HDS2102S_LS, HDS2102SE_LS |
| LS-4 | 13B04F4A | V2.0.4 | HDS2102_LS, HDS2102S_LS |
| LS-8 | 1A8279E0 | V2.5.1 | HDS2202_LS, HDS2202S_LS, HDS2202SE_LS |
| nine-pair | 52D0CDF5 | V1.5.1 | HDS2102_1, HDS2102S_1 |
| nine-pair | 65393868 | V1.4.1 | HDS2102S_1 |

All SEEN. The group names are ours: "parallel" = a converter with parallel data lines, "LS-4" and "LS-8" = LVDS lanes with 4 or 8 samples per channel and main clock, "nine-pair" = an LVDS link of 9 pairs.

- **Parallel:** one board pin-out as far as an image shows it. Every ball has the same direction in all seven images, except the display line DE on ball R14, which E2D087CB, A60655C3 and 65C83F62 leave unused. 65C83F62 uses another register mode on the converter inputs (section 2).
- **LS-4 and LS-8:** one pin-out except the two LVDS clock outputs, which LS-8 does not have. The two LS-4 images differ only in a driver setting of the generator DAC balls.
- **Nine-pair:** a pin-out of its own, between the parallel one and LS-4. The two images differ in one pad register.

The same in all twelve (SEEN): the MCU bus (16 data, 8 address, 3 strobe balls), the clock input on ball T7, the four configuration balls, the 14 data balls of the generator DAC and the display balls (R14 as above). The files with the tags `HDS2102SE_LS` and `HDS2202SE_LS` are the ones that OWON offers for the HDS310S and the HDS3202S.

## 2. Converters and sample formats

| | Parallel | LS-4 | LS-8 | Nine-pair | Grade |
|---|---|---|---|---|---|
| Data inputs | 16 single-ended | 16 LVDS pairs, 130 ohm termination in the pad | the same 16 pairs | 9 LVDS pairs | SEEN |
| Pad register | one bit per clock edge of the FPGA's clock; 65C83F62: the 1:4 register, of which one output is read | 1:4, 4 bits per word clock | 1:4, 4 bits per word clock | 1:4 | SEEN; that 65C83F62 uses it as a single-rate register: GUESS |
| Meaning of a line | one bit of a sample | one lane = one bit weight of the sample; one lane bit = one sample | the same | 8 data lanes and a frame clock: GUESS | SEEN for the two LS groups |
| Samples per channel and main clock | 1 (2 with one channel on) | 4 | 8 | not read | SIMULATED (LS-4, LS-8) |
| Sample clock | sent by the FPGA (balls F1, H3) | sent by the FPGA as LVDS (balls J6, K5) | not from the FPGA | sent by the FPGA as LVDS (ball F2) | SEEN |
| Capture clock | the FPGA's own | from the board, LVDS pair K3 / J4 | from the board, pair K3 / J4 | from the board, pair K3 / J4 | SEEN |
| Rate per channel | 125 MSa/s | 500 MSa/s | 1 GSa/s | not read | HDS307S measured; the others GUESS from the PLL settings |
| Converter | MXT2088 (teardown of the HDS272S; likely on the HDS307S) | the LS08D1500 family (GUESS: nearly the same set-up words as LS-8) | Linsi Micro LS08D1500 (SEEN, photo of an HDS2202S) | HAD1511 (SEEN, photo) | in the cells; an image cannot name a chip |

- A 1:4 register is the input register of a pad that takes 4 bits in a row from one line and hands them on together, once per
  word clock.
- The main clock is the clock of the sample logic, 125 MHz (GUESS on other boards, section 3). In LS-4 it is the word clock; in LS-8 the word clock is twice as
  fast.

### Lanes of the two LS groups

| | Lanes, bit 0 to bit 7 | Read by the MCU at | Grade |
|---|---|---|---|
| First group | balls B3 B2 C1 C3 D3 E2 F2 G3 | 0x4C | SEEN (weights), SIMULATED (address) |
| Second group | balls H2 J3 K2 L3 M2 N3 P2 R2 | 0x4B | SEEN (weights), SIMULATED (address) |

- The two groups are never mixed inside the FPGA: the 1 GSa/s of LS-8 is not made of two halves joined there (SEEN).
- **Order of the samples (SIMULATED, both LS groups):** the 4 bits of a lane word are 4 samples one after another, bit 0 first in time. In LS-8 two lane words make the 8 samples of a main clock, the earlier word first.
- One read of 0x4B or 0x4C gives the next sample, oldest first. The byte of the lanes comes back unchanged, with its top bit repeated in bits 8 to 15 (SIMULATED).
- Register 0x14 (samples per clock): in LS-4 the value 4 stores every sample and 1 stores one of four (SIMULATED). That 8 selects the full rate in LS-8 is a GUESS.
- On the HDS307S 0x4B is channel 1 and 0x4C channel 2. So the second group carries CH1 if the board is wired alike. GUESS: which input socket drives which lanes is a board fact.
- OPEN: lane R2 (bit 7 of the second group). The decode shows no fast clock at its pad in both LS images; the simulations connected it by hand, so they show nothing about this lane. A unit settles it.
- OPEN: which 4 bits in a row share one lane word on the chip. It depends on the phase of the word clock against the lanes; a simulation gives one case.
- The pair H4 / H3 is an LVDS input that nothing reads (SEEN); a frame clock of the converter is a GUESS.

The pairs of the nine-pair boards sit on balls B2 C1 C3 H4 J3 K2 K5 L3 M2 (SEEN). Their path inside the FPGA was not read.

## 3. Clock plans

Every image uses two of the four PLLs. PLL3 always takes ball T7 as its reference. Dividers are SEEN; every frequency is a GUESS from 10 MHz at T7 (an oscillator marked 10.000M sits beside the FPGA on a photo of an HDS2202S; measured on no other board) and, for the capture clock, from an oscillator of 1 GHz in PLL0 as on the HDS307S.

| Images | PLL3 dividers (feedback, then outputs 1 to 4) | PLL0 reference | PLL0 dividers (outputs 0 to 4) | Main clock |
|---|---|---|---|---|
| 62732C27, A60655C3, AD27BB6C, 2B7C123F, ABEE3D3F | 50, 4, 77, 4, 77 | PLL3, 125 MHz | 8, 8, 8, 8, off | PLL0 output 1, 125 MHz |
| E2D087CB | 100, 8, 125, 8, 125 | PLL3, 125 MHz | 8, 8, 8, 8, off | PLL0 output 1, 125 MHz |
| 65C83F62 | 100, 8, 125, 10, 125 | PLL3, 100 MHz | 10, 10, 8, off, off | PLL3 output 1, 125 MHz |
| 6B9C037A, 13B04F4A (LS-4) | 50, 1, 77, 4, 77 | pair K3 / J4, 250 MHz | 4, 8, 4, 8, 16 | PLL0 output 3, 125 MHz |
| 1A8279E0 (LS-8) | 50, 4, 77, 4, 77 | pair K3 / J4, 500 MHz; reference and feedback dividers 2 | 2, 4, 8, off, off | PLL0 output 2, 125 MHz |
| 52D0CDF5, 65393868 (nine-pair) | 50, 1, 77, 4, 77 | pair K3 / J4, 250 MHz | 4, 8, 4, 8, 16 | PLL0 output 3, 125 MHz |

- **Parallel:** the FPGA makes every clock from T7 and sends the sample clock to the converter. PLL0 can step its phase under MCU control (a search for the capture phase); 65C83F62 has no such step (SEEN).
- **LVDS groups:** the acquisition logic runs on the clock that comes back from the converter side, not on T7. PLL3 keeps the 10 MHz serial clock, the 125 MHz generator clock and the display clock (SEEN).
- **LS-4:** bit clock of the lanes = the K3 clock, both edges used; word clock = half of it = the main clock; a third clock at a quarter runs a re-timing stage of 179 logic cells (SEEN). 500 Mbit/s per lane with K3 at 250 MHz (GUESS).
- **LS-8:** bit clock = K3, word clock = K3 / 2, main clock = K3 / 4; 1 Gbit/s per lane with K3 at 500 MHz (GUESS). No LVDS clock output, so the sample clock comes from the board: a clock chip 8V97051 (Renesas, SEEN on a photo of an HDS2202S), set up over the bus S32. Its words set 1000 / 26 of its reference (SEEN in the words, read with the data sheet). The limits of the chip put that reference between 14.3 and 28.6 MHz, so it is not the 10 MHz of the FPGA; 26 MHz, which gives 1 GHz, is a GUESS.
- **Sample clock out:** LS-4 on balls J6 and K5, nine-pair on ball F2, all from PLL3 output 1 with divider 1 (SEEN). 500 MHz follows from the dividers (GUESS).
- **Phase step:** the nine-pair images have no dynamic phase step. The LS images have the PLL setting for it, but no register that drives it: 0xD0 and 0xD1 are absent and the set-up port of PLL0 is tied off (SEEN).
- **Reset of the link:** bit 0 of 0xF9 holds PLL0 and the 16 lane registers in reset (SEEN, both LS groups); PLL0 locks after its release (SIMULATED, LS-4).
- **Display clock:** 500 / 77 = 6.49 MHz in ten images, 8 MHz in E2D087CB and 65C83F62 (GUESS as every frequency).

## 4. Path of the samples in the LS images

| Step | LS-4 | LS-8 | Grade |
|---|---|---|---|
| Pad | 4 bits per lane and word clock | the same | SEEN |
| Re-timing | lane word registered on the main clock, through small memories into the quarter-rate domain and back | lane word through two small memories of 8 words, written in turn on the word clock, read together on the main clock | SEEN |
| Record memory | 4 large RAMs per group, 16 data bits = 2 samples; one word per RAM every 2 main clocks | 4 large RAMs per group; RAM k holds sample k in the low byte and sample k + 4 in the high byte, every main clock | SEEN (structure), SIMULATED (contents and order) |
| Slower rates | each data bit is a selection among the 4 samples of its lane | further sources by selection; which one at which value of 0x14 was not traced | SEEN |
| Trigger side | 3 compare chains per group take each sample against the one before, over the 8 lanes | not read | SEEN |

On the HDS307S the 16 inputs go into the adders of the front end directly, one sample per clock. Decimation and trigger of the LS images were not compared further.

All block RAM of all twelve images starts as zero, apart from the two PLL setting blocks (SEEN): no image holds a font or a table as initial memory content.

## 5. Registers

Addresses are those of OWON's images. Our image has a [register map](../../developer/46-register-map.md) of its own: the phase registers 0xD0 and 0xD1, for example, are 0xB0 and 0xB1 there.

The MCU bus and its address order are the same, so an address means the same register cell in every image that has it. "Same" below means the same decode and the same bits, not a proven same function.

| Address | 62732C27 (HDS307S) | LS-4 (6B9C037A) | LS-8 (1A8279E0) |
|---|---|---|---|
| 0x0A write | none | a strobe that sets or clears 3 flip-flops | a strobe that clears a 19-bit counter and 5 flags |
| 0x0B read | none | bit 0, from 2 flip-flops | bit 0 = two of those flags |
| 0x14, samples per clock | 2 bits | 3 bits | 4 bits |
| 0x59, 0x5A, gain trim | present | absent | absent |
| 0x7F | 1 bit | absent | absent |
| 0xB2 to 0xB7 write, converter trim | present | absent | absent |
| 0xD0, phase value of PLL0 | present | absent | absent |
| 0xD1, phase strobe | present | not found | absent |
| 0xF5, 0xF7 read | 9 bits | 16 bits | 16 bits |
| 0xF8 | resets 10 storage cells | same decode | resets 16 |
| 0xF9 | 5 bits | 3 bits; bit 0 = link reset | 3 bits; bit 0 = link reset |
| 0xFA, 0xFB | 0xFA only | 32-bit word of bus S32; a write of 0xFB sends it | the same registers |
| 0xFC, 0xFD | one 16-bit word of the display bus (section 7) | 0xFC 16 bits, 0xFD a strobe without data | the same |
| 0xFE, 0xFF | none | 24-bit word of bus S24 (16 + 8 bits); a write of 0xFF sends it | the same registers |

All SEEN. Counts for LS-4: 112 write addresses and 62 read addresses are common with 62732C27, 11 writes are absent, 4 writes and 1 read are new, 3 are wider. LS-8 differs from 62732C27 in 20 addresses; all 63 readable addresses of 62732C27 are readable there.

- 0x0A and 0x0B: in neither image they select a mode. 0x0B read 0 at every point of both simulations (SIMULATED). In LS-8 one of the two flags follows a function of 7 flip-flops near the lanes of the first group; a check of the lane data after a clear is a GUESS. OPEN: what sets the flag.
- The older apps write a subset of the registers that V8.8.2 writes, V1.7.0 none from 0xD0 up (SEEN in the apps). That their images hold no others is a GUESS.

## 6. Set-up buses of the LVDS boards

Two serial buses leave the FPGA for chips of the converter side. They are named by word length, as in the [design page of the LVDS board](../../developer/50-lvds-board.md).

| Bus | Data | Clock | Frame lines | Other | Word | Registers |
|---|---|---|---|---|---|---|
| S24 | ball T4 | ball P5 | balls T5, P6 | - | 24 bits | 0xFE low, 0xFF high |
| S32 | ball E8 | ball D8 | ball E7 | - | 32 bits | 0xFA low, 0xFB high |

- Balls and registers: SEEN in both LS groups. The eight balls carry the pad class that reads as 2.5 V or 3.3 V at 4 mA ([how to read a cell](board-pins.md#how-to-read-a-cell)). Of the S24 balls the nine-pair images drive T4, T5 and P5, of the S32 balls only E7, as the generator DAC clock; their buses were not read.
- **Frame (SIMULATED on 6B9C037A):** the frame line goes low, the word leaves high bit first, a bit is taken at the rising clock edge, 3.2 us per bit. S24: ball T5 or P6 low, the other stays 1. S32: ball E7 low. At rest clock and data are 0; the data changes at the falling clock edge, and the frame line goes high with the falling edge after the last bit. Both run on the 10 MHz clock of PLL3.
- **Two halves of the converter on S24:** one more bit above the 24, which is not sent, picks the frame line: 0 = T5, the half of CH2; 1 = P6, the half of CH1 (SAID by the project FreeHDS, in use on one HDS2202S).
- Both images send one frame by themselves right after the start: 24 zeros on S24 with T5 and P6 low together. A written word pulls only one of the two low (SIMULATED on 6B9C037A and 1A8279E0).
- **The word leaves as the MCU wrote it**, on both buses of both images (SIMULATED on 6B9C037A and 1A8279E0, with MCU data bit 13 on ball A14 and bit 14 on ball B15). An earlier version of this page said that bits 13 and 14 are exchanged; that simulation had the two balls exchanged.
- **Ball D6 is no line of this bus:** it carries a free-running 1 kHz square wave, 500 us per level, without any register write (SIMULATED on 6B9C037A and 1A8279E0). The HDS307S has the same signal on ball E4 (`out35`). What it feeds is OPEN.
- What the chips are: S32 = the clock chip 8V97051 of the LS-8 boards; its words have the form of that chip's registers and carry its chip ID (SEEN in the words, read with the data sheet). S24 = the converter: the original firmware sends its converter set-up there (GUESS until the lines are traced on a board).
- **How many words the original firmware sends at boot (SIMULATED, a boot with default settings):** with the record of an HDS307S, HDS2102 `_LS`: 32 converter set-up words and 12 gain words; with the record of a real HDS2102S only the 12 gain words, and the set-up with [a later start](firmware.md#a-boot-per-tag). HDS2202 `_LS`: the same and 16 more on the second bus. The values are not given here.

## 7. Display port

The display balls and their pad settings are the same in all twelve images (R14 as in section 1). The picture is 320 x 240 from a frame buffer in the FPGA in every app that was read; no app sets up a display bus on the MCU (SEEN). Line timing of 6B9C037A: 375 pixel clocks per line, 320 of them with DE (SIMULATED).

The panel's set-up words go over a three-wire bus: ball J14 clock, ball K12 data, ball J13 select, all 1 at rest (SEEN on 62732C27 and 1A8279E0). Common to both simulated images: highest bit first, clock 312.5 kHz, data changes at the falling edge and stands at the rising edge.

| | 62732C27 (V8.8.2) | 52D0CDF5 (V1.5.1, nine-pair) |
|---|---|---|
| A 16-bit write to 0xFC | one frame of 16 clocks | no frame |
| A 32-bit write (0xFC, then 0xFD) | one frame of 16 clocks with the high half; the low half is lost | one frame of 24 clocks, bits 23 to 0 |
| A write to 0xFD alone | a frame of 16 clocks with that value | a frame of 24 clocks, low 16 bits from the last 0xFC |
| Select low for | 51.2 us | 76.8 us |
| A write while a frame runs | cuts the frame off and starts a new one | the same for 0xFD |

SIMULATED, one run per column.

| Registers 0xFC and 0xFD | Images | Grade |
|---|---|---|
| One shared 16-bit register | 62732C27, 2B7C123F, A60655C3, AD27BB6C | SEEN |
| 16 bits + 8 bits and the start | 52D0CDF5, 65393868, 13B04F4A | SEEN |
| 16 bits; 0xFD is a strobe without data | ABEE3D3F, 1A8279E0, 6B9C037A | SEEN |
| Neither register | 65C83F62, E2D087CB | SEEN |

Which panel kind gets which words, and from which app: [Display kinds](firmware.md#4-display-kinds).

## 8. Generator and meter lines

| Line | Parallel | LS-4, LS-8 | Nine-pair | Grade |
|---|---|---|---|---|
| Generator DAC data, 14 balls | A10 B10 A4 A5 A6 A7 A8 A9 B5 B6 B8 C4 C7 C9 | the same | the same | SEEN |
| Generator DAC clock (pad with a double-rate output register) | ball E7 | ball C8; E7 is the frame line of S32 | ball E7 | SEEN; that the C8 pad is the DAC clock: GUESS |
| Generator control bit, register 0xB8 | ball E6 | ball F10 | not read | SEEN |
| Meter lines, register 0xAA | balls T13, T14 | the same | same direction | SEEN |
| Meter chip link on the MCU | one serial port, 9600 baud | the same | the same | SEEN in the apps |

The meter protocol is the same in all ten older apps that were read (SEEN); that the meter chip is the same is a GUESS. Generator limits differ by model in the app, not in the FPGA image: 25 MHz in place of 30 MHz on the HDS272S, no generator on models without `S` (SEEN).

## 9. Which image fits which board

"Our image" is the Re:OWON image for the HDS307S. It drives the balls of 62732C27 in the same directions.

| Board (image) | Our image against the original one | Result |
|---|---|---|
| HDS307S (62732C27) | the reference | runs |
| HDS272, HDS272S, HDS242, HDS242S with V8.8.2 (62732C27) | OWON ships the same image; the original firmware writes the same registers at boot (SIMULATED) | nothing found against it; needs the limits of the model |
| V5.6.2 to V6.1.0 (AD27BB6C, 2B7C123F, ABEE3D3F) | every ball in the same direction (SEEN) | nothing found against it; one MCU pin (PC3) is used otherwise by those apps |
| V3.3.3, V4.6.1 (E2D087CB, A60655C3) | the same, but R14 (DE) is unused there (SEEN) | balls fit; the display scan is not shown to fit |
| V1.7.0 (65C83F62) | as the row above; other input register mode | balls fit; display scan not shown to fit; the second analog channel of the MCU differs |
| LS-4: HDS2102 `_LS` (6B9C037A, 13B04F4A) | ours drives 10 balls that are inputs of the converter link (SEEN) | needs another image |
| LS-8: HDS2202 `_LS` (1A8279E0) | the same 10 balls (SEEN) | needs another image |
| Nine-pair: HDS2102 `_1` (52D0CDF5, 65393868) | ours drives 5 such balls (SEEN) | needs another image, and not the one of LS-4 |
| Other models and versions | no file was obtained | not known |

- **The image for the HDS307S must never be started on a board of the three LVDS groups.** It would drive against the outputs of the converter from power-on. The directions are SEEN; that a converter drives those balls is a GUESS until a photo.
- Our image relies on the DE line to tell the panel where a picture line starts. On a board where R14 is not wired the picture may sit wrong; the two oldest images also use an 8 MHz pixel clock.
- A row "nothing found against it" needs one owner with a memory dump and a board photo before anybody installs.

## 10. What our source would have to change per board

The board facts of the HDS307S sit in one package, `fpga/boards/hds307s/`: pin list and pad table (`pins.py`, `pins.csv`), converter pads (`converter_pads.py`), clock numbers (`clock_params.py`), display scan (`lcd_timing.py`) and the roles of the control outputs (`board_pins.py`). The core of the design, the register map, the MCU bus pads, the picture and the meter protocol can stay the same for every image that was read.

| Board | FPGA side | MCU side |
|---|---|---|
| Parallel, same image (HDS242, HDS272) | nothing | model name; generator limit; meter ranges; frequency limit |
| Parallel, older (V1.7.0 to V6.1.0) | a display scan without DE and perhaps another pixel clock, where R14 is not wired | as above; PC3 and the second analog channel are OPEN (photo or measurement of such a board) |
| LS-4 | board package of its own: 16 LVDS lanes with 1:4 registers, PLL0 fed from K3, LVDS clock out on J6 / K5, buses S24 and S32, DAC clock on C8, control outputs on other balls | start order of the link, the set-up words, model limits; no gain trim and no phase search |
| LS-8 | as LS-4, without the clock output, with reference dividers of 2, and the clock chip set up before the link starts | as LS-4 with the words for the clock chip |
| Nine-pair | a third package; its link was not read | not read |

**The sample path of the core is one sample per channel and clock.** `AdcIn` in `fpga/scope/iface.py` carries two 8-bit samples, one per group. The LVDS boards deliver 4 or 8 samples per channel and clock. A board package can pick one sample of each word and hand it to `AdcIn`; that gives 125 MSa/s and below and leaves the core untouched. The full rate needs a wider sample path in the core: front end, trigger and recorder. The rate table of the firmware already notes it: in `mcu/scope-core/src/acq.rs` the two fastest rate codes need 8 and 4 samples per clock and are unused on the HDS307S. The plan for LS-4, with its steps and what the tool flow lacks, is the [design page of the LVDS board](../../developer/50-lvds-board.md).

## 11. Open points

| Point | What settles it |
|---|---|
| What is soldered: the converter of an LS-4 board, and the converter on a V8 board | a board photo |
| Bank voltages of the FPGA | a measurement on a board of each group |
| Lane R2; the word boundary of a lane on the chip; the K3 frequency | a unit |
| Which input socket is on which lane group | a unit with a signal on one channel |
| What 0x0B reports | a unit, or the netlist read further |
| What the 1 kHz of ball D6 feeds | a trace on a board |
| The link of the nine-pair boards | its image read as the two LS images were |
| PC3, and the second analog channel of V1.7.0 | a photo or measurement of an old HDS242S or HDS272S board |
| Which panels carry which kind letter | the identity record of a second scope |
