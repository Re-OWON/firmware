# fpga/ - the HDS307S FPGA design (Amaranth)

The FPGA of the OWON HDS307S (an Anlogic EG4X20, "EG4") written from scratch in Amaranth: sample
capture, trigger, record memory, host read-out, waveform generator, LCD composition and the register
interface the MCU firmware (`mcu/`) talks to over the EXMC bus (the MCU's external memory bus: 8-bit
register address, 16-bit data). Every command below runs from the directory that holds `fpga/`,
`mcu/` and `toolchain/`; paths are relative to it.

| path | what |
|---|---|
| `fpga/hds307s/` | the Amaranth package: one module per block, the shared interfaces, the register tables, the tops, `emit.py` |
| `fpga/verify/` | block verifications, chip testbench, place and route: see `fpga/verify/README.md` |
| `fpga/requirements.txt` | the Python packages with their versions |
| `fpga/build/` | outputs (emitted Verilog, testbench and flow results); gitignored, written by the commands below |
| `fpga/tools/` | `name_tuple_signals.py`: helper that adds `name=` to Amaranth Signals created in tuple assignments (`emit.py` refuses a net without a functional name: `$signal`, `$signature__...`); `gen_restore_text.py`: writes `restore_text.py`, the text bitmap of the restore chip, from the device font |

Specs live in `docs/` (overview: `docs/README.md`; terms: `docs/GLOSSARY.md`; facts taken from the
original device: [docs/reverse-engineering/PROVENANCE.md](../docs/reverse-engineering/PROVENANCE.md)). The design rules and block list are
in `docs/developer/30-amaranth-fpga`, the shared interfaces in `docs/31`, the host register map in `docs/46`
(`docs/NN` = `docs/NN-*.md`).

## Quick start

Five steps from a fresh copy of this tree to a bitstream, in the order of the flow. Steps 1 to 3
work from this tree today; steps 4 and 5 do not (what is missing is named there). Every command runs
from the directory that holds `fpga/`, `mcu/` and `toolchain/`.

### 1. Tools and forks

Needs Python 3.13 or newer (used with 3.15), iverilog (`iverilog` and `vvp` in the same directory)
and the GNU tools `timeout` and `stdbuf`. The flow also needs forks of four tools. Only the Amaranth
fork is needed to emit and check the design; the yosys, nextpnr and prjeagle forks are not
published, so a bitstream cannot be built from this tree. This table is the only place that lists
them.

| release order | tool | used for | address | needed from step |
|---|---|---|---|---|
| 1 | Amaranth fork (upstream main plus two small fixes: `toolchain/amaranth-fork.patch`) | the Verilog; `emit.py` refuses any other Amaranth, so this fork comes first | `https://github.com/Re-OWON/amaranth.git` (`toolchain/amaranth_pin.txt`) | 2 |
| 2 | yosys fork | synthesis for the EG4 (`synth_anlogic -eg4`) | not published | 3 (quick synthesis), 4 |
| 3 | nextpnr fork | place and route for the EG4 | not published | 4 |
| 4 | prjeagle fork | bitstream writer and reader, chip database importer | not published | 4, 5 |

The revision to install is the one the fork's release names; for Amaranth it is also in
`toolchain/amaranth_pin.txt` (commit, version, patch checksum). Install Amaranth:

    python3 -m venv venv && venv/bin/pip install -r fpga/requirements.txt
    pin() { sed -n "s/^$1=//p" toolchain/amaranth_pin.txt; }
    venv/bin/pip install "amaranth @ git+$(pin url)@$(pin commit)"
    export AMARANTH_PY=$PWD/venv/bin/python

`pip` derives the version from the upstream tag `v0.6.0.dev0`, so the fork needs that tag, else the
install fails. The Amaranth version matters: `emit.py` uses internal modules of it and exits with
the install line on any other.

### 2. Make the Verilog

    # Verilog of the whole chip: fpga/build/emit/chip.v (top module hds307s_fpga) and clocks.sdc
    (cd fpga && "$AMARANTH_PY" -m hds307s.emit chip build/emit)

`HDS_IMAGE=debug` or `HDS_IMAGE=unit` in front of the command emits the test images (see "Image
variants").

### 3. Run the checks

    # one testbench: emit the statistics block, compile it with its testbench, simulate
    O=fpga/build/stats; mkdir -p $O
    (cd fpga && "$AMARANTH_PY" -m hds307s.emit stats build/stats && "$AMARANTH_PY" verify/native/mk_fields_vh.py stats > build/stats/fields.vh)
    iverilog -g2005 -I $O -o $O/tb.vvp fpga/verify/stats/tb_stats.v $O/stats.v toolchain/sim/eg4_prims.v
    vvp -n $O/tb.vvp            # last line: RESULT ok=<checks> bad=0

    # emit a block and the chip, compile both, check the register table and four deliberate faults
    bash fpga/verify/emit_check.sh chip          # last line: EMIT_CHECK chip PASS

`bash fpga/verify/stats/verify.sh` runs the testbench of the statistics block, repeats it with
injected faults and adds a quick synthesis. That last step needs the quick-synthesis script of the
build tools, which is not in this tree: the step is skipped and the last line then reads
`VERDICT stats PASS ... synth=not-run`. `bash fpga/verify/all.sh` does this for every block.

### 4. Place and route (not possible from this tree today)

`fpga/verify/chip/pnr.sh` goes from the Amaranth sources to a routed design, a bitstream, a timing
report and the checks on all three. It needs the three forks of step 1, the chip data of step 5
(make them first) and the scripts that connect these tools. Those scripts (the directories
`nextpnr_eg4`, `bitstream`, `data`, `check` (all but `mcu_arch.sh`) and `package` of `toolchain/`,
the job script and the synthesis cache) are not published; "Bitstream" below and
`fpga/verify/README.md` (section "Flow scripts") say which script needs which of them.

### 5. Chip data (not possible from this tree today)

The numbers about the EG4X20 chip that only the vendor tool contains (speed model, delay table, chip
database) are not shipped. A script reads them from your own install of the vendor tool (Anlogic TD
5.0.3) and writes them to a directory of the toolchain that git does not track; the flow reads them
from there. That script and its callers are not published.

## Modules

Clock domains (`iface.DOMAINS`): `core` 125 MHz capture clock (almost every block, the generator and
the DAC pads), `lcd` 6.49 MHz pixel clock (compositor scan); the front-end slow outputs (buzzer,
backlight) count ticks of `core`. No domain has a reset. `pads.py` adds local pad domains,
`clocks.py` the 125 MHz clock of the PLL0 start and the phase stepper, `testbank.py` the clocks it
counts.

| module | function | spec | verification |
|---|---|---|---|
| `iface.py` | shared signatures (streams, ports, commands, two packed rows); no register table | docs/31 | (all blocks) |
| `regrecords.py` | settings / status struct registry, status packing (`pack_words`) | docs/31, Settings, commands, write streams | facade, emit |
| `frontend.py` | ADC samples: offset, clamp, gain, GND select; element former (acquisition formats DUAL = two channels, SINGLE = one channel at double rate, PEAK = min/max pairs) | docs/32 | `fpga/verify/frontend/` |
| `lowpass.py` | acquisition low-pass (two cascaded moving sums) used by frontend | docs/32 | (frontend) |
| `trigger.py` | seven trigger types (edge with hysteresis, pulse width, timeout, runt, slope, window, serial pattern; docs/46 row 0x3F), auto / force, running means | docs/33 | `fpga/verify/trigger/` |
| `trigser.py` | serial pattern trigger engine (trigger type 6: start condition, N samples, pattern and mask) used by trigger | docs/33, Serial pattern trigger | (trigger) |
| `record_capture.py`, `slot_manager.py`, `record_writer.py`, `segment_table.py` | the recorder: `slot_manager.py` (which ring, who owns it), `record_writer.py` (writes one record), `segment_table.py` (docs/47) | docs/47 | `fpga/verify/record_capture/`, `record_writer/`, `slot_manager/` |
| `store.py` | sample store: 16 BRAM32K, one write port, one read port per reader | docs/47, Store read port | (recorder, readout) |
| `readout.py` | host read-out: takes a record, places the window, fills the FIFO the MCU reads | docs/47, Host read-out | `fpga/verify/readout/` |
| `reader.py`, `prefetch.py` | the stages of the read-out: `reader.py` fetches the store words of one record in order, `prefetch.py` turns a window position into the 1024-word FIFO (zip stage, head FIFO) | docs/47, Window and FIFO | `fpga/verify/prefetch/`, `readout/`, `xy/` |
| `stats.py` | streaming extremes and reciprocal frequency counter on the full-rate stream | docs/37 | `fpga/verify/stats/` |
| `xy.py` | XY display dots from a whole record into the XY plane | docs/38, docs/46 | `fpga/verify/xy/` |
| `compose.py` | LCD compositor: MCU overlay + palette, trace / REF (stored reference trace) spans, graticule, XY plane, progress bar; screenshot | docs/39 | `fpga/verify/compose/` |
| `gen.py`, `gen_core.py` | waveform generator: table upload, phase accumulator, interpolating source, gain / offset stage | docs/42, docs/developer/29-generator-design | `fpga/verify/gen/` |
| `fectl.py` | front-end control: relay / gain pins, offset PWMs, ADC input switch, serial bus of the display, buzzer, backlight | docs/40 | `fpga/verify/fectl/` |
| `facade.py` | host register decode on the EXMC bus: one register per settings row, the values that wait (trigger times, APPLY rows), commands, write streams, read mux | docs/41 | `fpga/verify/facade/` |
| `top.py` | core top: instantiates and wires the blocks; image variants and the image kind | docs/43 | `fpga/verify/chip/`, `fpga/verify/cosim/` |
| `chip.py`, `clocks.py`, `clock_table.py`, `pads.py`, `multiboot.py`, `pins.py` | chip top `hds307s_fpga`: pins, PLLs, clock buffers, pad registers, image ID, ready and lock-lost rows, reload trigger, PLL0 start and phase stepper | docs/43, docs/09 | `fpga/verify/chip/` |
| `restore.py`, `restore_text.py` | restore chip `hds307s_fpga` for flash slot B (`HDS_IMAGE=restore`): PLL3, LCD scan with two text lines (bitmap generated by `gen_restore_text.py`), four bus rows, reload trigger, fixed levels on every other output pin | docs/43, Restore image | `fpga/verify/restore/` |
| `testbank.py` | unit test bank (on-device self-tests read over the bus) | docs/44 | `fpga/verify/chip/` |
| `regmap_v3.py` | the register table (below) | docs/46 | its `check()` (`python3 -I fpga/hds307s/regmap_v3.py`), facade |
| `eg4.py` | EG4 helpers: `down_counter`, `pwm`, `block_ram`, `bram32k_x8_outreg`, `lut_ram`, `lut_rom`, `read_port` / `write_port` (memory ports whose nets carry a given name), `mult18`, `kept_inverter` (an inverter the synthesis keeps), `keep_reg` | - | - |
| `cdc.py` | clock-domain crossing helpers: toggle hand-over of a 16-bit word (`handover_words`), one-clock event to another domain (`pulse_to`), a level to another domain (`cross_flag`), register chain (`delayed`); every synchroniser is made here | docs/31, Settings, commands, write streams | (blocks that cross domains) |
| `noreset.py` | the registers that have no reset, each named in its class (the chip testbench is built from them) | docs/43 | `fpga/verify/chip/mk_held_vh.py` |
| `flash_map.py` | the SPI1 configuration flash map and the reload slots, the one source (`regmap_v3.py` re-exports it; the MCU constants and `multiboot.py` take them from there) | docs/18 | `mcu/regs` tests, `regmap_v3.py` `check()` |
| `regtypes.py`, `regmap_scan.py`, `regmap_doc.py` | parts of the register table (below): the `Row` type and image constants (`regtypes.py`); the reader of the block sources that works without Amaranth, which the MCU build uses (`regmap_scan.py`); the generator of the docs/46 tables (`regmap_doc.py`) | docs/46 | `regmap_v3.py` `check()` |
| `rows_base.py`, `rows_frontend.py`, `rows_trigger.py`, `rows_trigser.py`, `rows_recorder.py`, `rows_readout.py`, `rows_xy.py`, `rows_stats.py`, `rows_compose.py`, `rows_gen.py`, `rows_fectl.py`, `rows_pads.py`, `rows_unit_test.py` | one file of rows of the register table per owner window (the base window, then one per block, the pad layer and the unit-test image) | docs/46 | `regmap_v3.py` `check()` |
| `__init__.py` | marks `hds307s` as a package (empty) | - | - |
| `emit.py`, `port_check.py` | Verilog emit (below); check of the emitted text for block inputs that nothing drives | - | `fpga/verify/emit_check.sh` |

## Register table

- `regmap_v3.py` - the host interface ("interface v3", image ID 0x53C4, `docs/46`), the one register
  table: every register the MCU sees, owner windows, image kinds, status / event bits, the write
  path of each written row (block settings field `NATIVE`, command `COMMANDS`, write stream
  `WSTREAM`) and the source of each read row (`STATUS_FIELDS` or `own_read`). `top.py` builds the
  facade with it (one register per settings row at its own address); the block settings / status
  records and `iface.Commands` are built from it; the MCU constants (`regs`) are generated from it
  at every build (`mcu/regs/build.rs` runs `gen_regs.py`); the docs/46 register tables ("Base ABI"
  to "Block windows") are generated from it (`DOC_*` notes, `IMAGE_KINDS`):
  `python3 -I fpga/hds307s/regmap_v3.py --write-docs` rewrites them, the plain run fails when
  docs/46 is stale.

## Build

0. Python environment: `emit.py` needs the Amaranth fork pinned in `toolchain/amaranth_pin.txt`
   (upstream main plus two small fixes: missing clock domains are created in sorted order, and the
   name tracer reads `STORE_FAST_STORE_FAST`). On any other Amaranth it exits with the install line;
   the pin file explains it. The other packages: `fpga/requirements.txt`.

1. Emit one block (a key of the dict returned by `classes()` in `emit.py`) or the core top (`top`),
   with optional constructor parameters, or the chip (`HDS_IMAGE=unit` in front of the command gives
   the on-device test image):

       (cd fpga && "$AMARANTH_PY" -m hds307s.emit record_capture build/emit)
       (cd fpga && "$AMARANTH_PY" -m hds307s.emit chip build/emit)

2. Verify a block (emit, testbench, injected faults that must fail, quick synthesis; last line
   `VERDICT <block> PASS|FAIL ...`), or all blocks (last line `ALL PASS <n>/<n>`, from this tree
   with ` synth=not-run` behind it):

       bash fpga/verify/<block>/verify.sh
       bash fpga/verify/all.sh

The simulations with all faults take long. Run them on a machine that can stay busy: copy the tree
there, set `AMARANTH_PY` and run the same scripts, for example `bash fpga/verify/<block>/verify.sh`.

## Bitstream

`fpga/verify/chip/pnr.sh` goes from the Amaranth sources to a bitstream. It cannot run from this
tree today. What it needs and the tree does not contain:

- the yosys fork (synthesis for the EG4), the nextpnr fork (place and route) and the prjeagle fork
  (the bitstream writer and reader, and the chip database that it and nextpnr need): see "Tools and
  forks" above for the placeholders,
- the chip data made from the reader's own vendor tool (quick start, step 5),
- the co-simulation harness (the directory `cosim` of `toolchain/`: a Verilator model of the core
  top with its C++ driver) that `fpga/verify/cosim/` builds and `fpga/verify/v3stim/` replays,
- the scripts that connect them (the job script and the directories `nextpnr_eg4`, `bitstream`,
  `data` and `package` of `toolchain/`), including the program that packs a bitstream into an update
  file.

Until then this tree ends at the Verilog, which the testbenches check.

Rules for edits: `emit.py` converts with `emit_src=False`, so comments never reach the Verilog, but
Python Signal, port and module names do - testbenches probe them and the fault injection of
`fpga/verify/` edits them, so renaming one is an interface change. The fault injections match exact
source lines (`fpga/verify/*/damages.tsv`; check with `python3 -I fpga/verify/dmg_check.py`).

## Image variants

One rule (docs/46, Base ABI): the images differ in the unit test rows only; a unit test row names
the image kinds that have it (`Row.images`, `regmap_v3.has_row`, `regmap_v3.IMAGE_KINDS`); an absent
row reads 0, ignores writes and its logic is not built. Register 0x05 `image_kind` reads the kind
(product 1, debug 2, unit 3).
- product image (default): every block, with the screenshot read-back 0x60-0x64, without test rows.
- debug image (`HDS_IMAGE=debug`): the product + unit test bank page 1 (0x91-0x9F).
- unit image (`HDS_IMAGE=unit`, the on-device unit test image): the product + unit test bank page 1,
  the unit test TDC rows 0x90 and 0xD8-0xDF.
- `HDS_BUILD=<hex>` = the build word (register 0x06); `fpga/verify/chip/pnr.sh` refuses an unset
  one.
