# docs/ - specifications of the hds307s firmware

Each document states the current design: what it specifies, the code that implements it, the verification that covers
it and, where the behaviour is modelled on the original firmware, the reference. Paths are
relative to the root of the tree (the directory that holds `fpga/`, `mcu/` and `docs/`); terms are in [GLOSSARY.md](GLOSSARY.md).

To install the firmware on a scope, and to go back to the original one: [INSTALL.md](https://github.com/Re-OWON/installer/blob/HEAD/INSTALL.md).

## Reading order for a newcomer

1. [30-amaranth-fpga.md](30-amaranth-fpga.md) - FPGA overview: the four mechanisms, the block list.
2. [31-interfaces.md](31-interfaces.md) - the interfaces every FPGA block uses.
3. [46-register-map.md](46-register-map.md) - the MCU <-> FPGA register interface (interface v3).
4. The block documents 32-45 in data-path order, and [mcu/README.md](../mcu/README.md) with
   [34-take-plan.md](34-take-plan.md) for the MCU side.
5. The system documents (09, 17, 18) when you work on pinout, flash or FPGA configuration topics.

[30-amaranth-fpga.md](30-amaranth-fpga.md) is the FPGA design overview, [34-take-plan.md](34-take-plan.md) the MCU take plan.
Other documents name a page with its stem, `docs/30-amaranth-fpga` and `docs/34-take-plan`; the number 29 is two pages, the
DMM `docs/29-dmm` and the generator core `docs/29-generator-design`.

Register numbers: docs/46 lists the MCU-visible (interface v3) addresses. The block documents 32-45 name a register
row by its name only and repeat no address (docs/31, introduction).

## Documents

| doc | title | specifies | code |
|---|---|---|---|
| [09](09-fpga-pinout.md) | FPGA pinout and clocks | balls, IO standards, PLLs, every stock output pin | `fpga/hds307s/pins.py` |
| [17](17-dualboot-mcu.md) | MCU flash layout, bootloader and brick safety | internal flash map, bootloader behaviour | `mcu/fw/memory.x`, `toolchain/flash/` |
| [18](18-fpga-multiboot.md) | FPGA multiboot, SPI1 layout, reload | the image in slot A, the restore image in slot B, the jump record, reload sequence, persist bit | `mcu/fpgamap/src/image.rs`, `mcu/fw/src/fpga_reload.rs`, `fpga/hds307s/multiboot.py` |
| [28](28-stock-screen-layout.md) | Screen layout | stock screen geometry + own menu bar | `mcu/ui/src/main_screen.rs`, `mcu/ui/src/menu/mod.rs` |
| [29-generator-design](29-generator-design.md) | Generator (AWG) core | phase accumulator, 1024-point table + jumps | `fpga/hds307s/gen_core.py` |
| [30-amaranth-fpga](30-amaranth-fpga.md) | FPGA design overview | mechanisms, block list, document template, layout | `fpga/hds307s/` |
| [34-take-plan](34-take-plan.md) | MCU take plan | MCU reads of a record for display, measure, FFT; MCU FFT view | `mcu/fpgamap/src/take.rs`, `mcu/scope-core/src/fft_mcu.rs` |
| [31](31-interfaces.md) | Shared interfaces | streams, trigger, slots, store, settings, read path, budget, ownership | `fpga/hds307s/iface.py` |
| [32](32-frontend.md) | Sample front end | offset / clamp / gain, element former | `fpga/hds307s/frontend.py` |
| [33](33-trigger.md) | Trigger | edge / level, auto, force, running mean | `fpga/hds307s/trigger.py` |
| [37](37-stats.md) | Streaming stats | extremes, frequency counter | `fpga/hds307s/stats.py` |
| [38](38-render.md) | XY plot and y model | XY plot, y model (also used by the MCU trace render) | `fpga/hds307s/xy.py` |
| [39](39-compose.md) | Compositor | overlay, layers, graticule, LCD timing, screenshot | `fpga/hds307s/compose.py` |
| [40](40-fectl.md) | Front-end control + board outputs | relays, PWMs, buzzer, display setup bus | `fpga/hds307s/fectl.py` |
| [41](41-facade.md) | Host facade | bus capture, decode, read mux | `fpga/hds307s/facade.py` |
| [42](42-gen.md) | Generator outer contract | hand-over, upload, output stage, band PWMs | `fpga/hds307s/gen.py` |
| [43](43-top.md) | Chip top | pads, clocks, reload trigger, ready and lock-lost rows, image ID | `fpga/hds307s/chip.py`, `clocks.py`, `clock_table.py`, `pads.py`, `multiboot.py` |
| [44](44-unittest.md) | Unit test bank and test image | test registers, unit image, TDC | `fpga/hds307s/testbank.py` |
| [45](45-fft.md) | FFT (not in v3 images) | FPGA FFT (modules removed); numerics the MCU FFT reproduces | - |
| [46](46-register-map.md) | FPGA register map (interface v3) | every MCU-visible register | `fpga/hds307s/regmap_v3.py`, `facade.py` |
| [47](47-record-contract.md) | Record and read-out contract | recorder, slot hand-over, host read-out and XY reader | `fpga/hds307s/record_capture.py`, `readout.py`, `xy.py`, `fpga/verify/model/` |
| [PROVENANCE](PROVENANCE.md) | Where the facts come from | facts taken from the original device, formats kept compatible | - |
| [GLOSSARY](GLOSSARY.md) | Glossary | terms and abbreviations | - |

[index.md](index.md) is the start page of these documents as web pages, https://re-owon.github.io/firmware/. A new document
gets its row above and its place in the menu there (`nav` in `mkdocs.yml`).

Folders:
- [fpga-failsafe/](fpga-failsafe/README.md) - FPGA failsafe: the glitch method and its unit runs (history; layout in use: docs/17, docs/18).

## Origin of the facts

Many board facts come from studying the original device. [PROVENANCE.md](PROVENANCE.md) lists them, the formats kept
compatible on purpose, and what is not published.
