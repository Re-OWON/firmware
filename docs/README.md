# docs/ - specifications of the hds307s firmware

Each document states the current design: what it specifies, the code that implements it, the verification that covers
it and, where the behaviour is modelled on the stock firmware, the reference documents outside this tree. Paths are
relative to the root of the tree (the directory that holds `fpga/`, `mcu/` and `docs/`); terms are in [GLOSSARY.md](GLOSSARY.md).

## Reading order for a newcomer

1. [30-amaranth-fpga.md](30-amaranth-fpga.md) - FPGA overview: the four mechanisms, the block list.
2. [31-interfaces.md](31-interfaces.md) - the interfaces every FPGA block uses.
3. [46-register-map.md](46-register-map.md) - the MCU <-> FPGA register interface (interface v3).
4. The block documents 32-45 in data-path order, and [mcu/README.md](../mcu/README.md) with
   [30-take-plan.md](30-take-plan.md) for the MCU side.
5. The system documents (09, 17, 18) when you work on pinout, flash or FPGA configuration topics.

Two documents carry the number 30: [30-amaranth-fpga.md](30-amaranth-fpga.md) (the FPGA design overview) and
[30-take-plan.md](30-take-plan.md) (the MCU take plan). Other documents name them with their stem, `docs/30-amaranth-fpga`
and `docs/30-take-plan`; the number 29 is the generator core, `docs/29-generator-design`.

Register numbers: docs/46 lists the MCU-visible (interface v3) addresses. The block documents 32-45 name a register
row by its name only and repeat no address (docs/31, introduction).

## Documents

| doc | title | specifies | code |
|---|---|---|---|
| [09](09-fpga-pinout.md) | FPGA pinout and clocks | balls, IO standards, PLLs, every stock output pin | `fpga/hds307s/pins.py` |
| [17](17-dualboot-mcu.md) | MCU flash layout, bootloader and brick safety | internal flash map, bootloader behaviour | `mcu/fw/memory.x`, `toolchain/flash/` |
| [18](18-fpga-multiboot.md) | FPGA multiboot, SPI1 layout, reload | the one image at offset 0, slot B A/B target, reload sequence, persist bit | `mcu/fpgamap/src/image.rs`, `mcu/fw/src/fpga_reload.rs`, `fpga/hds307s/multiboot.py` |
| [28](28-stock-screen-layout.md) | Screen layout | stock screen geometry + own menu bar | `mcu/ui/src/main_screen.rs`, `mcu/ui/src/menu/mod.rs` |
| [29-generator-design](29-generator-design.md) | Generator (AWG) core | phase accumulator, 1024-point table + jumps | `fpga/hds307s/gen_core.py` |
| [30-amaranth-fpga](30-amaranth-fpga.md) | FPGA design overview | mechanisms, block list, document template, layout | `fpga/hds307s/` |
| [30-take-plan](30-take-plan.md) | MCU take plan | MCU reads of a record for display, measure, FFT; MCU FFT view | `mcu/fpgamap/src/take.rs`, `mcu/scope-core/src/fft_mcu.rs` |
| [31](31-interfaces.md) | Shared interfaces | streams, trigger, slots, store, settings, read path, budget, ownership | `fpga/hds307s/iface.py` |
| [32](32-frontend.md) | Sample front end | offset / clamp / gain, element former | `fpga/hds307s/frontend.py` |
| [33](33-trigger.md) | Trigger | edge / level, auto, force, running mean | `fpga/hds307s/trigger.py` |
| [37](37-stats.md) | Streaming stats | extremes, frequency counter | `fpga/hds307s/stats.py` |
| [38](38-render.md) | XY plot and y model | XY plot, y model (also used by the MCU trace render) | `fpga/hds307s/xy.py` |
| [39](39-compose.md) | Compositor | overlay, layers, graticule, LCD timing, screenshot | `fpga/hds307s/compose.py` |
| [40](40-fectl.md) | Front-end control + board outputs | relays, PWMs, buzzer, serial frame | `fpga/hds307s/fectl.py` |
| [41](41-facade.md) | Host facade | bus capture, decode, read mux | `fpga/hds307s/facade.py` |
| [42](42-gen.md) | Generator outer contract | hand-over, upload, output stage, band PWMs | `fpga/hds307s/gen.py` |
| [43](43-top.md) | Chip top | pads, clocks, reload trigger, ready and lock-lost rows, image ID | `fpga/hds307s/chip.py`, `clocks.py`, `clock_table.py`, `pads.py`, `multiboot.py` |
| [44](44-unittest.md) | Unit test bank and test image | test registers, unit image, TDC | `fpga/hds307s/testbank.py` |
| [45](45-fft.md) | FFT (not in v3 images) | FPGA FFT (modules removed); numerics the MCU FFT reproduces | - |
| [46](46-register-map.md) | FPGA register map (interface v3) | every MCU-visible register | `fpga/hds307s/regmap_v3.py`, `facade.py` |
| [47](47-record-contract.md) | Record and read-out contract | recorder, slot hand-over, host read-out and XY reader | `fpga/hds307s/record_capture.py`, `readout.py`, `xy.py`, `fpga/verify/model/` |
| [GLOSSARY](GLOSSARY.md) | Glossary | terms and abbreviations | - |

Folders:
- [fpga-failsafe/](fpga-failsafe/README.md) - FPGA failsafe: the redistributed image layout (A = stock, B = ours, glitch into B).

## Reverse-engineering documents of the stock unit (not part of this tree)

The live documents rest on these documents about the stock firmware and bitstream; they are not published:
- EG4 chip database decode, PLL memory blocks, stock resource use.
- The stock MCU <-> FPGA register interface (registers, bus, display path, read-out sequences).
- The stock FPGA design overview.
- Stock FPGA behaviour from black-box simulation (ADC input, trigger, sample memory, LCD, screenshot).
- Reading the unit's flash without a teardown; stock flash contents.
- The stock co-simulation (palette codes, LCD timing).
