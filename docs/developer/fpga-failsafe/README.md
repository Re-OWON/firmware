# FPGA failsafe: how Save at power-on starts the restore image

A scope whose product image loads but does not work must still get a picture. Hold Save at power-on: our bootloader disturbs the read
of FPGA slot A, and the FPGA loads the restore image from slot B. Multiboot basics: `docs/18`; the bootloader's side: `docs/17` "Save
held at power-on".

**Not run on a scope yet:** the pulse from our bootloader, and the FPGA going to slot B through the record our loader wrote. The runs
under "Evidence" show the method; they were made with a patched original bootloader, with an earlier image of ours (ID 0x53C3, today
0x53C4) and with a jump record that our loader did not write.

## Flash layout

| SPI1 (config flash) | Content of an installed unit |
|---|---|
| 0x000000 slot A | the product image, written last |
| 0x0D0000 | TD "Dual Boot" jump record -> 0x100000, written once by the RAM loader after slot B is checked |
| 0x100000 slot B | the restore image, written first (its reload address is B, not 0) |

Our bootloader glitches A when Save is held at power-on, so the FPGA rejects A (CRC) and loads B through the record. Without
Save, A loads.

## How the glitch works (proven on the dev unit)
- At power-on the FPGA is already reading A when the MCU's first instruction runs (no early window): A is one
  CS# frame, ~885 ms after the MCU start.
- The MCU drives PB14 (= flash SO / MISO, shared with the FPGA) push-pull for ~4 us (2 us low, 2 us high) inside A's
  frame body. A few bits of one frame change -> its CRC16 fails -> the FPGA stops reading A at once (0.4 ms later),
  reads the record (~0.065 ms CS# frame, ~16 ms after the abort), then reads B in full. Flash is never written.
- Our bootloader (`docs/17` "Save held at power-on"): armed only while Save (PC13) is held at power-on, at no other reset; glitch at 385 ms after the
  MCU start. The stub of the runs below, a patch of the original bootloader, did the same and also
  recorded CS# for 2.0 s.

## Evidence (unit runs)
| Run | Result |
|---|---|
| probe | probe: FPGA already reading A at the MCU's first sample (no early window) |
| read end | A's read ends 884.9 ms after the MCU start; nothing read after it |
| stub, second build | Save-armed glitch: passed in the emulator, then written over SWD |
| no Save | power-on without Save: not armed, no record, A (53c3) |
| Save, A == B | Save, A == B: A aborted 0.4 ms after the glitch, record read, 990 ms image read |
| proof | **proof**, B = a golden test image: Save + power-on -> FPGA id 0001 (B); B read 939 ms (smaller image) |
| reload | RELOAD from the B-booted golden reloads B (id 0001) |
| both glitched | A and B both glitched: B aborts 0.27 ms after its glitch, ~16 ms later the FPGA reads offset 0 again in full (989.8 ms, no record read) -> A (53c3) configures |

## Open
- Per-boot contention budget: shorter / one-polarity pulse that still fails the CRC.
- Many-cycle reliability (power-on N/N).
- Glitch early (~30 ms, just past A's header) to save ~355 ms per boot.
- After a return to the original firmware, an update by the original bootloader can erase slot B and the record
  ([Flash layouts](../../reverse-engineering/flash.md#update-by-the-original-bootloader)).
- Both slots glitched (run "both glitched"): the FPGA re-reads offset 0 and configures A, so a glitch that also spoils B ends in A when A is whole.
