# docs/ - specifications of the hds307s firmware

Each document states the current design: what it specifies, the code that implements it, the verification that covers
it and, where the behaviour is modelled on the stock firmware, the reference documents outside this tree. Paths are
relative to `hds307s/` (MAP.md "Path convention"); terms are in [GLOSSARY.md](GLOSSARY.md).

## Reading order for a newcomer

1. [30-amaranth-fpga.md](30-amaranth-fpga.md) - FPGA overview: the four mechanisms, the block list.
2. [31-interfaces.md](31-interfaces.md) - the interfaces every FPGA block uses.
3. [46-register-map.md](46-register-map.md) - the MCU <-> FPGA register interface (interface v3).
4. The block documents 32-45 in data-path order, and [mcu/README.md](../mcu/README.md) with
   [30-take-plan.md](30-take-plan.md) for the MCU side.
5. The system documents (05, 09, 16, 17, 18, 29-dmm) when you work on board, USB, flash or DMM topics.

Register numbers: docs/46 uses the MCU-visible (interface v3) addresses; the block documents 32-45 use stock word
addresses, which key the facade's shadows (docs/31, introduction).

## Documents

| doc | title | specifies | code |
|---|---|---|---|
| [05](05-hardware.md) | Hardware | board chips, data paths, memory limits | - |
| [09](09-fpga-pinout.md) | FPGA pinout and clocks | balls, IO standards, PLLs, every stock output pin | `fpga/hds307s/pins.py`, `toolchain/data/pins.csv` |
| [16](16-usb-scpi.md) | USB SCPI | the stock SCPI tree (command reference) and this firmware's deliberate differences; stock power-off behaviour | `mcu/scpi`, `mcu/ui/src/scpi_tree.rs`, `mcu/usbtmc` |
| [17](17-dualboot-mcu.md) | MCU flash layout, bootloader and brick safety | internal flash map, bootloader behaviour | `mcu/fw/memory.x`, `toolchain/flash/` |
| [18](18-fpga-multiboot.md) | FPGA multiboot, SPI1 layout, reload | the one image at offset 0, slot B A/B target, reload sequence, persist bit | `mcu/fpgamap/src/image.rs`, `mcu/fw/src/fpga_reload.rs`, `fpga/hds307s/multiboot.py` |
| [28](28-stock-screen-layout.md) | Screen layout | stock screen geometry + own menu bar | `mcu/ui/src/main_screen.rs`, `mcu/ui/src/menu.rs` |
| [29-dmm](29-dmm.md) | DMM interface | stock DMM link, frames, switch lines, key map; contract rows C1-C10 | `mcu/dmm`, `mcu/fw` |
| [29-generator-design](29-generator-design.md) | Generator (AWG) core | phase accumulator, 1024-point table + jumps | `fpga/hds307s/gen_core.py` |
| [30-amaranth-fpga](30-amaranth-fpga.md) | FPGA design overview | mechanisms, block list, document template, layout | `fpga/hds307s/` |
| [30-take-plan](30-take-plan.md) | MCU take plan | MCU reads of a record for display, measure, FFT; MCU FFT view | `mcu/fpgamap/src/take.rs`, `fft_mcu.rs` |
| [31](31-interfaces.md) | Shared interfaces | streams, trigger, slots, store, settings, read path, budget, ownership | `fpga/hds307s/iface.py` |
| [32](32-frontend.md) | Sample front end | offset / clamp / gain, element former | `fpga/hds307s/frontend.py` |
| [33](33-trigger.md) | Trigger | edge / level, auto, force, running mean | `fpga/hds307s/trigger.py` |
| [34](34-recorder.md) | Recorder + sample store | record slots, window, roll, deep memory, stop | `fpga/hds307s/recorder.py`, `store.py` |
| [35](35-readout.md) | Host read-out + resampler | take window, zip, FIFOs | `fpga/hds307s/readout.py`, `resample.py` |
| [36](36-measure.md) | Measurement engine (not in v3 images) | FPGA measurements | `fpga/hds307s/measure.py` |
| [37](37-stats.md) | Streaming stats | extremes, frequency counter | `fpga/hds307s/stats.py` |
| [38](38-render.md) | Display renderer and XY plot | trace render (removed), y model, XY | `fpga/hds307s/xy.py` |
| [39](39-compose.md) | Compositor | overlay, layers, graticule, LCD timing, screenshot | `fpga/hds307s/compose.py` |
| [40](40-fectl.md) | Front-end control + board outputs | relays, PWMs, buzzer, serial frame | `fpga/hds307s/fectl.py` |
| [41](41-facade.md) | Host facade | bus capture, decode, read mux | `fpga/hds307s/facade.py` |
| [42](42-gen.md) | Generator outer contract | hand-over, upload, output stage, band PWMs | `fpga/hds307s/gen.py` |
| [43](43-top.md) | Chip top | pads, clocks, reload trigger, ready and lock-lost rows, image ID | `fpga/hds307s/chip.py`, `clocks.py`, `clock_table.py`, `pads.py`, `multiboot.py` |
| [44](44-unittest.md) | Unit test bank and test image | test registers, unit image, TDC, pull probe | `fpga/hds307s/testbank.py`, `probe.py` |
| [45](45-fft.md) | FFT (not in v3 images) | FPGA FFT; numerics the MCU FFT reproduces | `fpga/hds307s/fft.py`, `fftview.py` |
| [46](46-register-map.md) | FPGA register map (interface v3) | every MCU-visible register | `fpga/hds307s/regmap_v3.py`, `facade.py` |
| [47](47-record-contract.md) | Record and read-out contract | recorder, slot hand-over and read-out as they are to be rebuilt (not the design built today) | `fpga/verify/model/` |
| [48](48-tool-data.md) | Tool data | origin of every chip-data file; making the chip data from your own vendor tool install | `toolchain/chipdata.sh`, `toolchain/data/`, `toolchain/nextpnr_eg4/timing/` |
| [49](49-tool-upstream-news.md) | Tool upstream news | what changed in yosys, nextpnr and Amaranth since our versions, what to take, what breaks our code | `toolchain/nextpnr_eg4/`, `fpga/hds307s/emit.py` |
| [GLOSSARY](GLOSSARY.md) | Glossary | terms and abbreviations | - |

Folders:
- [planning/](planning/README.md) - plans for upcoming work; `TODO(<id>)` markers refer to its rows.
- [fpga-failsafe/](fpga-failsafe/README.md) - FPGA failsafe: the redistributed image layout (A = stock, B = ours, glitch into B), proof V2201.
- [history/](history/README.md) - superseded text kept for its facts (not maintained; not the current design).

## Reference documents outside this tree (read-only)

The live documents point to these reverse-engineering documents of the stock firmware and bitstream:
| doc | what |
|---|---|
| [../docs/08](../../docs/08-eg4-database.md) | EG4 chip database decode, PLL memory blocks, stock resource use |
| [../docs/10](../../docs/10-mcu-fpga-interface.md) | the stock MCU <-> FPGA register interface (registers, bus, display path, read-out sequences) |
| [../docs/11](../../docs/11-fpga-design.md) | the stock FPGA design overview |
| [../docs/14](../../docs/14-fpga-behaviour.md) | stock FPGA behaviour from black-box simulation (ADC input, trigger, sample memory, LCD, screenshot) |
| [../docs/15](../../docs/15-no-teardown-dump.md) | reading the unit's flash without a teardown; stock flash contents |
| [../docs/22](../../docs/22-cosim.md) | the stock cosim (palette codes, LCD timing) |
