# FPGA failsafe: the redistributed image layout

Category: FPGA failsafe (user 12-12 03:2x: "create folder in docs for the redistributed image. this is the FPGA failsafe
category"). Policy home: `docs/planning/RULES.md` 'Slot policy' (Distribution target). Multiboot basics: `docs/18`.

## Goal (distribution target, user 12-12 03:1x)
"We will eventually have a own Bootloader. That way we can safely glitch by default, and never erase A=stock."

| SPI1 (config flash) | Content on a distributed unit |
|---|---|
| 0x000000 slot A | the stock FPGA image, **never erased** |
| 0x0D0000 | TD "Dual Boot" jump record -> 0x100000 |
| 0x100000 slot B | our FPGA image (its reload address must be B, not 0) |

Our bootloader glitches A on every power-on, so the FPGA rejects A (CRC) and loads B through the record. A recovery
key skips the glitch -> stock A boots (stock FPGA image under our app: console alive, B can be rewritten).
Uninstall = remove our bootloader patch -> stock boots unchanged.

## How the glitch works (proven on the dev unit)
- At power-on the FPGA is already reading A when the MCU's first instruction runs (no early window, V2192): A is one
  CS# frame, ~885 ms after the MCU start (V2193).
- The MCU drives PB14 (= flash SO / MISO, shared with the FPGA) push-pull for ~4 us (2 us low, 2 us high) inside A's
  frame body. A few bits of one frame change -> its CRC16 fails -> the FPGA stops reading A at once (0.4 ms later),
  reads the record (~0.065 ms CS# frame, ~16 ms after the abort), then reads B in full. Flash is never written.
- Dev build (`toolchain/flash/blpatch/bl_patch.S`, magic 0xD201): armed only while Save (PC13) is held at power-on;
  glitch at 385 ms after the MCU start; CS# monitored to 2.0 s, record in BKP DATA0..41.

## Evidence (process/VLOG.md)
| V | Result |
|---|---|
| V2192 | probe: FPGA already reading A at the MCU's first sample (no early window) |
| V2193 | A's read ends 884.9 ms after the MCU start; nothing read after it |
| V2195-V2197 | build 2 (Save-armed glitch) emu PASS 183, Fable review no blocking defect, written over SWD |
| V2198 | power-on without Save: not armed, no record, A (53c3) |
| V2199 | Save, A == B: A aborted 0.4 ms after the glitch, record read, 990 ms image read |
| V2201 | **proof**, B = edited-stock golden: Save + power-on -> FPGA id 0001 (B); B read 939 ms (smaller image) |
| V2203 | RELOAD from the B-booted golden reloads B (id 0001) |
| V2205 | A and B both glitched: B aborts 0.27 ms after its glitch, ~16 ms later the FPGA reads offset 0 again in full (989.8 ms, no record read) -> A (53c3) configures |

## Tools
- `toolchain/flash/blpatch/build.py` (stub page), `emu_window_probe.py` (emulated power-ons), `write_stub_page.py`
  (SWD page write, `--old`, `--rollback` to V1242), `window_probe_swd.sh` + `window_probe_read.py` (read-only record).
- Reports: `process/reports/2026-12-12-spi-glitch-d2d4.md`, `-d10-probe.md`, `-d10-build2.md`; reviews
  `process/reviews/2026-12-12-spi-glitch-fable.md`, `-d10b2-fable.md`.

## Open for distribution (RULES Slot policy)
- Per-boot contention budget: shorter / one-polarity pulse that still fails the CRC.
- Many-cycle reliability (power-on N/N).
- Glitch early (~30 ms, just past A's header) to save ~355 ms per boot.
- Aim per stock FPGA version (A's layout per released stock image).
- Block stock update packages with an FPGA section (they chip-erase SPI1: B and the record gone).
- Our image's reload address = B (V2183: our STATIC-0 image reloads offset 0).
- (answered V2205) B fails too -> the FPGA re-reads offset 0 (A) and configures it: with A = stock, a bad B still boots stock.
- Own bootloader (replaces the BL-PATCH stub).

## Dev unit state (12-12 03:2x)
A = our image (53c3), record -> B, B = edited-stock golden (id 0001); bootloader = build 2 (Save-armed).
