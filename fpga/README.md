# fpga/ - the HDS307S FPGA design (Amaranth)

The FPGA of the OWON HDS307S (an Anlogic EG4X20, "EG4") written from scratch in Amaranth: sample
capture, trigger, record memory, host read-out, waveform generator, LCD composition and the register
interface the MCU firmware (`mcu/`) talks to over the EXMC bus (the MCU's external memory bus: 8-bit
register address, 16-bit data). Every command below runs from the directory that holds `fpga/`,
`mcu/` and `toolchain/`; paths are relative to it.

| path | what |
|---|---|
| `fpga/scope/` | the Amaranth package of the scope: one module per block, the shared interfaces, the register tables, the tops, `emit.py` |
| `fpga/boards/` | the constants of the board: pins, pad settings, clock parameters, LCD scan |
| `fpga/common/` | what the scope and the restore chip share: clocks, chip primitives, flash map; `flow/`: place and route |
| `fpga/restore/` | the restore image (flash slot B): code, bench, pin and built file, see `fpga/restore/README.md` |
| `fpga/*/verify/` | the benches of a package; the shared scripts and the formats: see `fpga/common/verify/README.md` |
| `fpga/requirements.txt` | the Python packages with their versions |
| `fpga/build/` | outputs (emitted Verilog, testbench and flow results); gitignored, written by the commands below |

Specs live in `docs/` (overview: `docs/README.md`; terms: `docs/GLOSSARY.md`; facts taken from the
original device: [docs/reverse-engineering/PROVENANCE.md](../docs/reverse-engineering/PROVENANCE.md)). The design rules and block list are
in `docs/developer/30-amaranth-fpga`, the shared interfaces in `docs/31`, the host register map in `docs/46`
(`docs/NN` = `docs/NN-*.md`).

## Quick start

Five steps from a fresh copy of this tree to a bitstream, in the order of the flow. Steps 1 to 3
work from this tree alone; step 5 needs the chip data of step 4, which is not published. Every command runs
from the directory that holds `fpga/`, `mcu/` and `toolchain/`.

### 1. Tools and forks

Needs Python 3.13 or newer (used with 3.15), iverilog (`iverilog` and `vvp` in the same directory)
and the GNU tools `timeout` and `stdbuf`. The flow also needs forks of four tools. Only the Amaranth
fork is needed to emit and check the design; the other three make the bitstream. This table is the
only place that lists them.

GitHub runs its checks in a container that holds all of this ready built, without the chip data (`toolchain/ci/Containerfile`);
`bash toolchain/ci/container.sh tag` prints its name for the pins of this tree.

| release order | tool | used for | address | needed from step |
|---|---|---|---|---|
| 1 | Amaranth fork (upstream main plus two small fixes: `toolchain/amaranth-fork.patch`) | the Verilog; `emit.py` refuses any other Amaranth, so this fork comes first | `https://github.com/Re-OWON/amaranth.git` (`toolchain/amaranth_pin.txt`) | 2 |
| 2 | yosys fork | synthesis for the EG4 (`synth_anlogic -eg4`) | `https://github.com/Re-OWON/yosys-eg4.git` (`toolchain/yosys_pin.txt`) | 3 (quick synthesis), 5 |
| 3 | nextpnr fork | place and route for the EG4 | `https://github.com/Re-OWON/nextpnr-eg4.git` (default row of `fpga/common/flow/forks.tsv`) | 5 |
| 4 | prjeagle fork | bitstream writer and reader, chip database importer | `https://github.com/Re-OWON/prjeagle.git` (`toolchain/prjeagle_pin.txt`) | 4, 5 |

The revision to install is the one in the file that the column "address" names. For nextpnr it is the commit
behind `-g` in the column `tar` of the default row: it has no tag and is on the public branch `eg4-8520994`.
Install Amaranth:

    python3 -m venv venv && venv/bin/pip install -r fpga/requirements.txt
    pin() { sed -n "s/^$1=//p" toolchain/amaranth_pin.txt; }
    venv/bin/pip install "amaranth @ git+$(pin url)@$(pin commit)"
    export AMARANTH_PY=$PWD/venv/bin/python

`pip` derives the version from the upstream tag `v0.6.0.dev0`, so the fork needs that tag, else the
install fails. The Amaranth version matters: `emit.py` uses internal modules of it and exits with
the install line on any other.

### 2. Make the Verilog

    # Verilog of the whole chip: fpga/build/emit/chip.v (top module hds307s_fpga) and clocks.sdc
    (cd fpga && "$AMARANTH_PY" -m scope.emit chip build/emit)

`HDS_IMAGE=debug` or `HDS_IMAGE=unit` in front of the command emits the test images (see "Image
variants").

### 3. Run the checks

    # one testbench: emit the statistics block, compile it with its testbench, simulate
    O=fpga/build/stats; mkdir -p $O
    (cd fpga && "$AMARANTH_PY" -m scope.emit stats build/stats && "$AMARANTH_PY" scope/verify/native/mk_fields_vh.py stats > build/stats/fields.vh)
    iverilog -g2005 -I $O -o $O/tb.vvp fpga/scope/verify/stats/tb_stats.v $O/stats.v toolchain/sim/eg4_prims.v
    vvp -n $O/tb.vvp            # last line: RESULT ok=<checks> bad=0

    # emit a block and the chip, compile both, check the register table and four deliberate faults
    bash fpga/common/verify/emit_check.sh chip          # last line: EMIT_CHECK chip PASS

`bash fpga/scope/verify/stats/verify.sh` runs the testbench of the statistics block, repeats it with
injected faults and adds a quick synthesis. That last step needs the quick-synthesis script of the
build tools, which is not in this tree: the step is skipped and the last line then reads
`VERDICT stats PASS ... synth=not-run`. `bash fpga/common/verify/all.sh` does this for every block.

### 4. Chip data (not possible from this tree today)

The numbers about the EG4X20 chip that only the vendor tool contains (speed model, delay table, chip
database) are not shipped. A script reads them from your own install of the vendor tool (Anlogic TD
5.0.3) and writes them to a directory of the toolchain that git does not track; the flow reads them
from there. That script and its callers are not published.

### 5. Place and route (needs the chip data)

`fpga/common/flow/pnr.sh` goes from the Amaranth sources to a routed design, a bitstream, a timing
report and the checks on all three. It needs the forks of step 1 and the chip data of step 4.
`bash toolchain/ci/image_tools.sh TOOLS_DIR` fetches and builds the forks at their pins (needs nix),
`PRJEAGLE_DB=DATA_DIR/eagle_20 sh toolchain/nextpnr_eg4/fork_chipdb.sh` makes the chip database of
nextpnr, `bash toolchain/ci/fpga_image.sh DATA_DIR` builds the image of `toolchain/package/image.pin`.

## Modules

Clock domains (`iface.DOMAINS`): `core` 125 MHz capture clock (almost every block, the generator and
the DAC pads), `lcd` 6.49 MHz pixel clock (compositor scan); the front-end slow outputs (buzzer,
backlight) count ticks of `core`. No domain has a reset. `pads.py` adds local pad domains,
`clocks.py` the 125 MHz clock of the PLL0 start and the phase stepper, `testbank.py` the clocks it
counts; `lvds_capture.py` (LVDS boards) has `lane_word`, the clock of the ADC (with 8 samples a word also
`lane_pad`, the same clock at twice the rate),
and `link_pads.py` besides `lane_fast` and `adc_out`.

| module | function | spec | verification |
|---|---|---|---|
| **`fpga/scope/`** | **the scope image** | | |
| `iface.py` | shared signatures (streams, ports, commands, two packed rows); no register table | docs/31 | (all blocks) |
| `regrecords.py` | settings / status struct registry, status packing (`pack_words`) | docs/31, Settings, commands, write streams | facade, emit |
| `frontend.py` | ADC samples: offset, clamp, gain, GND select; element former (acquisition formats DUAL = two channels, SINGLE = one channel at double rate, PEAK = min/max pairs) | docs/32 | `fpga/scope/verify/frontend/` |
| `lvds_capture.py` | capture part of the LVDS boards: 16 lanes on the ADC's clock to samples on `core`, lane check, link status | docs/50 | `fpga/scope/verify/lvds_capture/` |
| `lowpass.py` | acquisition low-pass (two cascaded moving sums) used by frontend | docs/32 | (frontend) |
| `trigger.py` | seven trigger types (edge with hysteresis, pulse width, timeout, runt, slope, window, serial pattern; docs/46 row 0x3F), auto / force, running means | docs/33 | `fpga/scope/verify/trigger/` |
| `trigser.py` | serial pattern trigger engine (trigger type 6: start condition, N samples, pattern and mask) used by trigger | docs/33, Serial pattern trigger | (trigger) |
| `record_capture.py`, `slot_manager.py`, `record_writer.py`, `segment_table.py` | the recorder: `slot_manager.py` (which ring, who owns it), `record_writer.py` (writes one record), `segment_table.py` (docs/47) | docs/47 | `fpga/scope/verify/record_capture/`, `record_writer/`, `slot_manager/` |
| `store.py` | sample store: 16 BRAM32K, one write port, one read port per reader | docs/47, Store read port | (recorder, readout) |
| `readout.py` | host read-out: takes a record, places the window, fills the FIFO the MCU reads | docs/47, Host read-out | `fpga/scope/verify/readout/` |
| `reader.py`, `prefetch.py` | the stages of the read-out: `reader.py` fetches the store words of one record in order, `prefetch.py` turns a window position into the 1024-word FIFO (zip stage, head FIFO) | docs/47, Window and FIFO | `fpga/scope/verify/prefetch/`, `readout/`, `xy/` |
| `stats.py` | streaming extremes and reciprocal frequency counter on the full-rate stream | docs/37 | `fpga/scope/verify/stats/` |
| `xy.py` | XY display dots from a whole record into the XY plane | docs/38, docs/46 | `fpga/scope/verify/xy/` |
| `compose.py` | LCD compositor: MCU overlay + palette, trace / REF (stored reference trace) spans, graticule, XY plane, progress bar; screenshot | docs/39 | `fpga/scope/verify/compose/` |
| `gen.py`, `gen_core.py` | waveform generator: table upload, phase accumulator, interpolating source, gain / offset stage | docs/42, docs/developer/29-generator-design | `fpga/scope/verify/gen/` |
| `fectl.py` | front-end control: relay / gain pins, offset PWMs, ADC input switch, serial bus of the display, buzzer, backlight | docs/40 | `fpga/scope/verify/fectl/` |
| `setup_bus.py` | LVDS board only, in no image yet: the senders of the two set-up buses (24 and 32 bits) and three level lines | docs/50, Set-up buses | `fpga/scope/verify/setup_bus/` |
| `link.py` | LVDS board only, beside the core: registers of the window 0xE0 with `lvds_capture.py` and `setup_bus.py`, on / off of the ADC clock | docs/50 | `fpga/scope/verify/link/` |
| `facade.py` | host register decode on the EXMC bus: one register per settings row, the values that wait (trigger times, APPLY rows), commands, write streams, read mux | docs/41 | `fpga/scope/verify/facade/` |
| `top.py` | core top: instantiates and wires the blocks; image variants and the image kind | docs/43 | `fpga/scope/verify/chip/`, `fpga/scope/verify/cosim/` |
| `scope/chip.py`, `pads.py` | chip top `hds307s_fpga` of the scope: pad registers, image ID, ready and lock-lost rows | docs/43, docs/09 | `fpga/scope/verify/chip/` |
| `testbank.py` | unit test bank (on-device self-tests read over the bus) | docs/44 | `fpga/scope/verify/chip/` |
| `regmap_v3.py` | the register table (below) | docs/46 | its `check()` (`python3 -I fpga/scope/regmap_v3.py`), facade |
| `regmap_scan.py`, `regmap_doc.py` | parts of the register table (below): the reader of the block sources that works without Amaranth, which the MCU build uses (`regmap_scan.py`); the generator of the docs/46 tables (`regmap_doc.py`) | docs/46 | `regmap_v3.py` `check()` |
| `rows_frontend.py`, `rows_trigger.py`, `rows_trigser.py`, `rows_recorder.py`, `rows_readout.py`, `rows_xy.py`, `rows_stats.py`, `rows_compose.py`, `rows_gen.py`, `rows_fectl.py`, `rows_link.py` (only a board with a link), `rows_pads.py`, `rows_unit_test.py` | one file of rows of the register table per owner window (one per block, the pad layer and the unit-test image); the base window is in `fpga/common/` | docs/46 | `regmap_v3.py` `check()` |
| `noreset.py` | the registers that have no reset, each named in its class (the chip testbench is built from them) | docs/43 | `fpga/scope/verify/chip/mk_held_vh.py` |
| `emit_store.py` | the Verilog of the undamaged design made once (`make`), taken by `emit.py` with `HDS_VERILOG=<store>`; other sources, another board or a changed byte are refused | - | every `fpga/*/verify/<block>/verify.sh` run with `HDS_VERILOG`, `fpga/common/verify/emit_store_test.py` |
| `scope/emit.py` | Verilog emit of the blocks, the core top and the chip top (below) | - | `fpga/common/verify/emit_check.sh` |
| `scope/__init__.py` | marks the package (empty) | - | - |
| **`fpga/boards/`** | **the constants of the board, read as `from boards import BOARD`; imports no other package** | | |
| `link_chip.py`, `link_pads.py` | what the chip of a board with `BOARD.has_link` has instead: `link.py` beside the core; the 16 lane pads, the ADC clock outputs, the pins of the set-up buses. Product image only | docs/50 | none yet |
| `boards/__init__.py` | the board of the build, chosen by `HDS_BOARD=<board>` (default `hds307s`; another name than a package below `fpga/boards/` is refused); `__init__.py` of the board's package makes the object `BOARD` | - | - |
| `pins.py`, `board_pins.py` | in `fpga/boards/hds307s/`: the pins of the chip with their pad settings (balls: `pins.csv` beside it); which pin carries which signal of the LCD, the board and the bus | docs/43, docs/09 | `fpga/common/flow/pad_table_test.py`, `fpga/scope/verify/chip/` |
| `boards/pad_classes.py` | keys of a pad-table row, shared by the boards; classes of LVDS pairs and slow 3.3 V outputs | docs/50 | `common/flow/pad_table_test.py` |
| `converter_pads.py`, `clock_params.py`, `lcd_timing.py` | in `fpga/boards/hds307s/`: pad sites of the ADC and DAC interface; oscillator, PLL parameters and clock buffers; the LCD scan | docs/43, docs/09, docs/39 | `fpga/scope/verify/chip/`, `fpga/restore/verify/restore/` |
| `boards/crossing.py`, `crossings.py` | row type of a clock crossing; in each board's package: which clock pairs the routed design has to show, with their bound, their number of end points, the reset pins they may end in and the longest path out of a LUT RAM | docs/43 | `common/flow/cross_specs_test.py`, `common/flow/ram_paths_test.py` |
| `boards/pll_reference_rows.py`, `pll_reference.py` | row types of the PLL comparison; in each board's package: the reference image with its sha256 (a PLL can have one of its own), the outputs that are off in our design and every other difference that is meant, with its reason | docs/50 | `common/flow/pll_ref_cmp_test.py` |
| `boards/hds2102_ls/` | board code 1, the models with an LVDS converter link: the same modules; core clock from the 10 MHz input, PLL0 for the link alone; scope image and restore image are built, neither has run on such a scope | docs/50 | `fpga/scope/verify/chip_lvds/`, assertions in its modules and in `common/clock_table.py` |
| `boards/hds2202_ls/` | board code 2, the HDS2202 models: `hds2102_ls` with twice the rate on the link, the pad words in a clock domain of their own (`lane_pad`) and no clock output to the ADC; PLL0 from `boards/lvds_pads_2202/`; scope image and restore image are built, neither has run on such a scope | docs/51 | `fpga/scope/verify/link/`, `fpga/common/verify/ball_check_test.py`, `common/flow/pad_table_test.py`, assertions in `common/clock_table.py` |
| `boards/lvds_pads/`, `pad_bits.py`, `clocks_test.py` | test design, no product: the two PLLs of the LVDS board, 16 LVDS lanes with 1:4 input register, two LVDS outputs with an output DDR register, two slow 3.3 V outputs; `build.sh` builds it with the flow of the product and runs its PLL rules, `timing.sh` reports the timing of its pads and registers, `tables.sh` names the timing tables of both, `pad_bits.py` in it compares the bits of its pads with a reference image, `verdict.tsv` holds the result, `clocks_test.py` holds its PLL settings to the clock parameters; `boards/lvds_pads_2202/` is the same design with the clocks of the HDS2202 board (`HDS_BOARD=lvds_pads_2202` for `build.sh`), its PLL0 compared with a reference image of its own | docs/50 | `build.sh` |
| **`fpga/common/`** | **what both images use, see `fpga/common/README.md`** | | |
| `clocks.py`, `clock_table.py`, `multiboot.py` | PLLs, clock buffers, PLL0 start and phase stepper; the clock lists of both images, computed from the clock parameters of the board; reload trigger | docs/43 | `fpga/scope/verify/chip/`, `fpga/restore/verify/restore/` |
| `link_clocks.py` | the clock part of a board with `BOARD.has_link`: PLL3 for the core, PLL0 for the lane pads alone | docs/50 | none yet |
| `strobe_rows.py`, `ranges.py` | the bus rows answered at the pads; `within`, a position between two bounds | docs/46, docs/39 | `fpga/scope/verify/chip/`, `fpga/restore/verify/restore/` |
| `eg4.py` | EG4 helpers: `down_counter`, `pwm`, `block_ram`, `bram32k_x8_outreg`, `lut_ram`, `lut_rom`, `read_port` / `write_port` (memory ports whose nets carry a given name), `mult18`, `kept_inverter` (an inverter the synthesis keeps), `keep_reg` | - | - |
| `cdc.py` | clock-domain crossing helpers: toggle hand-over of a 16-bit word (`handover_words`), one-clock event to another domain (`pulse_to`), a level to another domain (`cross_flag`), register chain (`delayed`); every synchroniser is made here | docs/31, Settings, commands, write streams | (blocks that cross domains) |
| `rows_base.py`, `regtypes.py`, `flash_map.py` | base rows every image answers; the `Row` type and image constants; the SPI1 configuration flash map and the reload slots, the one source (`regmap_v3.py` re-exports it, the MCU constants take it from there) | docs/46, docs/18 | `regmap_v3.py` `check()`, `mcu/regs` tests |
| `netlist.py`, `port_check.py`, `ball_check.py` | what the two `emit.py` share: the check of the Amaranth install, the conversion and the writing of the files; check of the emitted text for block inputs that nothing drives; check that no output is on a ball that the board drives | - | `fpga/common/verify/emit_check.sh`, `ball_check_test.py` there |
| `name_tuple_signals.py` | helper that adds `name=` to Amaranth Signals created in tuple assignments (the emit refuses a net without a functional name: `$signal`, `$signature__...`) | - | - |
| `common/__init__.py` | marks the package (empty) | - | - |
| **`fpga/restore/`** | **the restore image, see `fpga/restore/README.md`** | | |
| `restore/chip.py`, `text.py`, `gen_restore_text.py`, `restore/emit.py` | restore chip `hds307s_fpga` for flash slot B with its own Verilog emit (below): PLL3, LCD scan with two text lines (`text.py`, the bitmap that `gen_restore_text.py` makes from the device font), four bus rows, reload trigger, fixed levels on every other output pin | docs/43, Restore image | `fpga/restore/verify/restore/` |
| `restore/__init__.py` | marks the package (empty) | - | - |

## Register table

- `regmap_v3.py` - the host interface ("interface v3", image ID 0x53C4, `docs/46`), the one register
  table: every register the MCU sees, owner windows, image kinds, status / event bits, the write
  path of each written row (block settings field `NATIVE`, command `COMMANDS`, write stream
  `WSTREAM`) and the source of each read row (`STATUS_FIELDS` or `own_read`). `top.py` builds the
  facade with it (one register per settings row at its own address); the block settings / status
  records and `iface.Commands` are built from it; the MCU constants (`regs`) are generated from it
  at every build (`mcu/regs/build.rs` runs `gen_regs.py`); the docs/46 register tables ("Base ABI"
  to "Block windows") are generated from it (`DOC_*` notes, `IMAGE_KINDS`):
  `python3 -I fpga/scope/regmap_v3.py --write-docs` rewrites them, the plain run fails when
  docs/46 is stale.

## Build

0. Python environment: `emit.py` needs the Amaranth fork pinned in `toolchain/amaranth_pin.txt`
   (upstream main plus two small fixes: missing clock domains are created in sorted order, and the
   name tracer reads `STORE_FAST_STORE_FAST`). On any other Amaranth it exits with the install line;
   the pin file explains it. The other packages: `fpga/requirements.txt`.

1. Emit one block (a key of the dict returned by `classes()` in `emit.py`) or the core top (`top`),
   with optional constructor parameters, or the chip (`HDS_IMAGE=unit` in front of the command gives
   the on-device test image):

       (cd fpga && "$AMARANTH_PY" -m scope.emit record_capture build/emit)
       (cd fpga && "$AMARANTH_PY" -m scope.emit chip build/emit)

   The restore chip has an entry of its own:

       (cd fpga && "$AMARANTH_PY" -m restore.emit build/restore)

2. Verify a block (emit, testbench, injected faults that must fail, quick synthesis; last line
   `VERDICT <block> PASS|FAIL ...`), or all blocks (last line `ALL PASS <n>/<n>`, from this tree
   with ` synth=not-run` behind it):

       bash fpga/*/verify/<block>/verify.sh
       bash fpga/common/verify/all.sh

The simulations with all faults take long. Run them on a machine that can stay busy: copy the tree
there, set `AMARANTH_PY` and run the same scripts, for example `bash fpga/*/verify/<block>/verify.sh`.

## Bitstream

`fpga/common/flow/pnr.sh` goes from the Amaranth sources to a bitstream (quick start, step 5). What it needs and the
tree does not contain: the chip data (step 4). The co-simulation harness that `fpga/scope/verify/cosim/` builds and
`fpga/scope/verify/v3stim/` replays (the directory `cosim` of `toolchain/`) is not published either.

Rules for edits: `emit.py` converts with `emit_src=False`, so comments never reach the Verilog, but
Python Signal, port and module names do - testbenches probe them and the fault injection of
`fpga/*/verify/` edits them, so renaming one is an interface change. The fault injections match exact
source lines (`fpga/*/verify/*/damages.tsv`; check with `python3 -I fpga/common/verify/dmg_check.py`).

## Image variants

One rule (docs/46, Base ABI): the images differ in the unit test rows only; a unit test row names
the image kinds that have it (`Row.images`, `regmap_v3.has_row`, `regmap_v3.IMAGE_KINDS`); an absent
row reads 0, ignores writes and its logic is not built. Register 0x05 `image_kind` reads the kind
(product 1, debug 2, unit 3).
- product image (default): every block, with the screenshot read-back 0x60-0x64, without test rows.
- debug image (`HDS_IMAGE=debug`): the product + unit test bank page 1 (0x91-0x9F).
- unit image (`HDS_IMAGE=unit`, the on-device unit test image): the product + unit test bank page 1,
  the unit test TDC rows 0x90 and 0xD8-0xDF.
- `HDS_BUILD=<hex>` = the build word (register 0x06); `fpga/common/flow/pnr.sh` refuses an unset
  one.
