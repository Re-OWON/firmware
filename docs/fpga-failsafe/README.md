# FPGA failsafe: the redistributed image layout (history)

Category: FPGA failsafe, history. Multiboot basics: `docs/18`.

**This page is history.** It records the glitch method and its unit runs, made for a layout with the vendor's image in slot A
(never erased) and ours in slot B. That layout is not the one in use: the RAM loader writes our image into slot B first and then
into slot A (`docs/17` "Install and way back", `docs/INSTALL.md`), so both slots hold our image. The glitch itself and the
evidence below are valid for the layout in use; the runs below were made with an earlier image of ours, whose ID was 0x53C3
(today 0x53C4).

## Layout in use
| SPI1 (config flash) | Content of an installed unit |
|---|---|
| 0x000000 slot A | our FPGA image, written second |
| 0x0D0000 | TD "Dual Boot" jump record -> 0x100000 |
| 0x100000 slot B | our FPGA image, written first (its reload address is B, not 0) |

Our bootloader glitches A when Save is held at power-on, so the FPGA rejects A (CRC) and loads B through the record. Without
Save, A loads.

## How the glitch works (proven on the dev unit)
- At power-on the FPGA is already reading A when the MCU's first instruction runs (no early window): A is one
  CS# frame, ~885 ms after the MCU start.
- The MCU drives PB14 (= flash SO / MISO, shared with the FPGA) push-pull for ~4 us (2 us low, 2 us high) inside A's
  frame body. A few bits of one frame change -> its CRC16 fails -> the FPGA stops reading A at once (0.4 ms later),
  reads the record (~0.065 ms CS# frame, ~16 ms after the abort), then reads B in full. Flash is never written.
- Our bootloader (`docs/17` "Save held at power-on"): armed only while Save (PC13) is held at power-on; glitch at 385 ms after the
  MCU start. The earlier patch stub of the stock bootloader (magic 0xD201) did the same and also monitored CS# to 2.0 s, record in BKP DATA0..41.

## Evidence (unit runs)
| Run | Result |
|---|---|
| probe | probe: FPGA already reading A at the MCU's first sample (no early window) |
| read end | A's read ends 884.9 ms after the MCU start; nothing read after it |
| stub, second build | Save-armed glitch: emulator PASS 183, no blocking defect in review, written over SWD |
| no Save | power-on without Save: not armed, no record, A (53c3) |
| Save, A == B | Save, A == B: A aborted 0.4 ms after the glitch, record read, 990 ms image read |
| proof | **proof**, B = a golden test image: Save + power-on -> FPGA id 0001 (B); B read 939 ms (smaller image) |
| reload | RELOAD from the B-booted golden reloads B (id 0001) |
| both glitched | A and B both glitched: B aborts 0.27 ms after its glitch, ~16 ms later the FPGA reads offset 0 again in full (989.8 ms, no record read) -> A (53c3) configures |

## Tools
- Host tools under `toolchain/flash/` (not published): a stub page builder, an emulator of the power-ons, an SWD page
  writer (with `--old` and `--rollback` to the previous stub), and a read-only reader of the record.

## Open for distribution
- Per-boot contention budget: shorter / one-polarity pulse that still fails the CRC.
- Many-cycle reliability (power-on N/N).
- Glitch early (~30 ms, just past A's header) to save ~355 ms per boot.
- Block stock update packages with an FPGA section (they chip-erase SPI1: B and the record gone).
- Both slots glitched (run "both glitched"): the FPGA re-reads offset 0 and configures A, so with our image in both slots a bad B still boots A.

## State of the development unit
A = our image ni14 (id 53c4, build c1c1), record -> B, B = ni14; our own bootloader runs (`docs/17`); RELOAD B reloads B (`docs/18`).
