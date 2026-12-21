# 17 MCU flash layout, bootloader and brick safety

The GD32F303's internal flash as the stock bootloader lays it out, what the bootloader does with an update package, and
when a unit can no longer receive a file. This firmware runs as the app behind the unchanged stock bootloader:
`mcu/fw/memory.x` takes its regions from the table below. The scope runs a small bootloader patch
(`toolchain/flash/blpatch/bl_patch.S`: stubs in the erased bootloader gap at 0x08008800, e.g. the PA1 power hold at
reset); flashing over SWD is `toolchain/flash/swd_app_flash.py` (`toolchain/README.md`). Sections that described
patches of the stock app are in [history/17-stock-app-patches.md](history/17-stock-app-patches.md).
Sources: bootloader and app disassembly of the stock firmware, ../docs/15. Tags: **C** confirmed, **L** likely,
**G** guess.

## Flash layout (C)

| Range | Size | Content |
|---|---|---|
| 0x08000000–0x08007FFF | 32 KB | bootloader code + data (never written by a `.upp`) |
| 0x08008004–0x0800C7FF | **18,428 B** | erased, unused (inside the bootloader region) |
| 0x0800C800–0x0807CFFF | **460,800 B** (0x70800) | app region: the bootloader erases exactly this range and writes the app from 0x0800C800 (hard-coded; no size check) |
| of which the stock app | 458,684 B (0x6FFBC) | ends at 0x0807C7BC |
| 0x0807C7BC–0x0807CFFF | **2,116 B** | free after the stock app (a 0x70040-byte app flashed and ran, ../docs/15) |
| 0x0807D000–0x0807D7FF | 2 KB | status page: app record (CRC, reset request, upgrade armed) + bootloader parameter block (same first 16 B) |
| 0x0807D800–0x0807FFFF | 10 KB | identity + calibration master |
| SRAM | 64 KB | almost fully used by the app (BSS 0xF5B4 + data 0x834) |

## Brick analysis (C unless noted)

- The bootloader always survives a `.upp` (never written) and verifies the package CRC **before** erasing anything.
- It has **no USB of its own**; it only reads `1:/Scope.upp` when the armed flag is set; it deletes the file after
  flashing and clears the flag *before* flashing.
- The app brings up USB only **after** waiting for FPGA reg 0x49 == 1, which has **no timeout**, and USB defaults to
  HID mode (MSC only if the user selected it).
- Therefore: an app that crashes before USB, or a golden FPGA image that never sets 0x49, leaves no way to
  deliver a file → SWD/BOOT0 (teardown).
