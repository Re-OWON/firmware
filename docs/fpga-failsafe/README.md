# FPGA failsafe: the redistributed image layout

Category: FPGA failsafe, the redistributed image layout. Multiboot basics: `docs/18`.

This is the layout planned for distributed units. The layout in use today is in `docs/18`: A = our image, B = the frozen golden image.
The unit runs below were made with an earlier image of ours, whose ID was 0x53C3 (today 0x53C4).

## Goal (distribution target)
An own bootloader will glitch by default and never erase A = stock.

| SPI1 (config flash) | Content on a distributed unit |
|---|---|
| 0x000000 slot A | the stock FPGA image, **never erased** |
| 0x0D0000 | TD "Dual Boot" jump record -> 0x100000 |
| 0x100000 slot B | our FPGA image (its reload address must be B, not 0) |

Our bootloader glitches A on every power-on, so the FPGA rejects A (CRC) and loads B through the record. A recovery
key skips the glitch -> stock A boots (stock FPGA image under our app: console alive, B can be rewritten).
Uninstall = remove our bootloader patch -> stock boots unchanged.

## How the glitch works (proven on the dev unit)
- At power-on the FPGA is already reading A when the MCU's first instruction runs (no early window): A is one
  CS# frame, ~885 ms after the MCU start.
- The MCU drives PB14 (= flash SO / MISO, shared with the FPGA) push-pull for ~4 us (2 us low, 2 us high) inside A's
  frame body. A few bits of one frame change -> its CRC16 fails -> the FPGA stops reading A at once (0.4 ms later),
  reads the record (~0.065 ms CS# frame, ~16 ms after the abort), then reads B in full. Flash is never written.
- Dev build (the bootloader patch stub, magic 0xD201): armed only while Save (PC13) is held at power-on;
  glitch at 385 ms after the MCU start; CS# monitored to 2.0 s, record in BKP DATA0..41.

## Evidence (unit runs)
| Run | Result |
|---|---|
| probe | probe: FPGA already reading A at the MCU's first sample (no early window) |
| read end | A's read ends 884.9 ms after the MCU start; nothing read after it |
| build 2 | Save-armed glitch: emulator PASS 183, no blocking defect in review, written over SWD |
| no Save | power-on without Save: not armed, no record, A (53c3) |
| Save, A == B | Save, A == B: A aborted 0.4 ms after the glitch, record read, 990 ms image read |
| proof | **proof**, B = edited-stock golden: Save + power-on -> FPGA id 0001 (B); B read 939 ms (smaller image) |
| reload | RELOAD from the B-booted golden reloads B (id 0001) |
| both glitched | A and B both glitched: B aborts 0.27 ms after its glitch, ~16 ms later the FPGA reads offset 0 again in full (989.8 ms, no record read) -> A (53c3) configures |

## Tools
- Host tools under `toolchain/flash/` (not published): a stub page builder, an emulator of the power-ons, an SWD page
  writer (with `--old` and `--rollback` to the previous stub), and a read-only reader of the record.

## Open for distribution
- Per-boot contention budget: shorter / one-polarity pulse that still fails the CRC.
- Many-cycle reliability (power-on N/N).
- Glitch early (~30 ms, just past A's header) to save ~355 ms per boot.
- Aim per stock FPGA version (A's layout per released stock image).
- Block stock update packages with an FPGA section (they chip-erase SPI1: B and the record gone).
- Our image's reload address = B (our STATIC-0 image reloads offset 0).
- (answered by the run with both glitched) B fails too -> the FPGA re-reads offset 0 (A) and configures it: with A = stock, a bad B still boots stock.
- Own bootloader (replaces the BL-PATCH stub).

## State of the development unit
A = our image, record -> B, B = edited-stock golden (id 0001); bootloader = build 2 (Save-armed).
