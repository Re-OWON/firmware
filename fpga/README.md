# fpga/ - the HDS307S FPGA design (Amaranth)

The FPGA of the OWON HDS307S (an Anlogic EG4X20, "EG4") written from scratch in Amaranth: sample capture, trigger,
record memory, host read-out, waveform generator, LCD composition and the register interface the MCU firmware
(`mcu/`) talks to over the EXMC bus (the MCU's external memory bus: 8-bit register address, 16-bit data). Every command below runs from `hds307s/`; paths are relative to it.

| path | what |
|---|---|
| `fpga/hds307s/` | the Amaranth package: one module per block, the shared interfaces, the register tables, the tops, `emit.py` |
| `fpga/hds307s/eg4_async.v` | the one hand-written Verilog cell (`eg4_latch`, the multiboot write latch); appended to the emitted chip |
| `fpga/verify/` | block verifications, chip testbench, place and route: see `fpga/verify/README.md` |
| `fpga/build/` | outputs (emitted Verilog, testbench and flow results); gitignored, produced on the build host |
| `fpga/tools/` | `name_tuple_signals.py`: helper that adds `name=` to Amaranth Signals created in tuple assignments (emit refuses unnamed signals) |

Specs live in `docs/` (overview: `docs/README.md`; terms: `docs/GLOSSARY.md`). The design rules and block list are in
`docs/30`, the shared interfaces in `docs/31`, the host register map in `docs/46` (`docs/NN` = `docs/NN-*.md`). The reverse-engineered stock design outside this tree (`../docs/10`, `../docs/14`, `../fpga/rtl`)
is reference only: comments cite it where a constant or a behaviour follows the stock design.

## Modules

Clock domains (`iface.DOMAINS`): `core` 125 MHz capture clock (almost every block), `dac` 125 MHz (generator output),
`lcd` 6.49 MHz pixel clock (compositor scan), `fe` 10 MHz (front-end serial, buzzer, backlight); `clk_io.py` adds local
pad domains.

| module | function | spec | verification |
|---|---|---|---|
| `iface.py` | shared signatures (streams, ports, records), register helpers `settings_layout` / `status_layout` / `pack_words` | docs/31 | (all blocks) |
| `frontend.py` | ADC samples: offset, clamp, gain, GND select; element former (acquisition formats DUAL = two channels, SINGLE = one channel at double rate, PEAK = min/max pairs) | docs/32 | `fpga/verify/frontend/` |
| `lowpass.py` | acquisition low-pass (two cascaded moving sums) used by frontend | docs/32 | (frontend) |
| `trigger.py` | edge trigger with hysteresis, auto / force, running means | docs/33 | `fpga/verify/trigger/` |
| `recorder.py` | record slots in the sample store (ring, pre/post trigger, deep mode, roll), take/release for the readers | docs/34 | `fpga/verify/recorder/` |
| `store.py` | sample store: 16 BRAM32K, one write port, one read port per reader; FFT work RAM | docs/34 | (recorder, readout) |
| `readout.py` | host read-out: takes a record, places the window, fills the two FIFOs the MCU reads | docs/35 | `fpga/verify/readout/` |
| `resample.py` | pass / zip (max-min) resampler used by readout | docs/35 §2 | (readout) |
| `stats.py` | streaming extremes and reciprocal frequency counter on the full-rate stream | docs/37 | `fpga/verify/stats/` |
| `xy.py` | XY display dots from a whole record into the XY plane | docs/38, docs/46 | `fpga/verify/xy/` |
| `compose.py` | LCD compositor: MCU overlay + palette, trace / REF (stored reference trace) spans, graticule, XY plane, progress bar; screenshot | docs/39 | `fpga/verify/compose/` |
| `gen.py`, `gen_core.py` | waveform generator: table upload, phase accumulator, interpolating source, gain / offset stage | docs/42, docs/29-generator-design | `fpga/verify/gen/` |
| `fectl.py` | front-end control: relay / gain pins, offset PWMs, ADC input switch, idle ser2 pins, buzzer, backlight | docs/40 | `fpga/verify/fectl/` |
| `facade.py` | host register decode on the EXMC bus: one register per settings row, COMMIT / APPLY staging, commands, write streams, read mux | docs/41 | `fpga/verify/facade/` |
| `top.py` | core top: instantiates and wires the blocks; image variants and caps word | docs/43 | `fpga/verify/chip/`, `fpga/verify/cosim/` |
| `chip.py`, `clk_io.py`, `pins.py` | chip top `hds307s_fpga`: pins, PLLs, clock buffers, pad registers, image ID, multiboot latch, PLL0 phase stepper | docs/43, docs/09 | `fpga/verify/chip/` |
| `unittest.py`, `probe.py` | unit test bank (on-device self-tests read over the bus), pull probe of unused balls | docs/44 | `fpga/verify/chip/` |
| `regmap_v3.py` | the register table (below) | docs/46 | its `check()` (`python3 -I fpga/hds307s/regmap_v3.py`), facade |
| `eg4.py` | EG4 helpers: `carry` (carry-chain adder), `carry_split`, `block_ram`, `lut_ram`, `mult18`, `keep_reg` | - | - |
| `emit.py` | Verilog emit (below) | - | - |

## Register table

- `regmap_v3.py` - the host interface ("interface v3", image ID 0x53C3, `docs/46`), the one register table: every
  register the MCU sees, owner windows, caps / status / event bits, the write path of each written row (block settings
  field `NATIVE`, command `COMMANDS`, write stream `WSTREAM`) and the source of each read row (`STATUS_FIELDS`,
  `OWN_READS`). `top.py` builds the facade with it (one register per settings row at its own address); the block
  settings / status records and `iface.Commands` are built from it; the MCU constants (`regs`) are generated from it at
  every build (`mcu/regs/build.rs` runs `gen_regs.py`); the docs/46 register tables (§1-§4) are generated from it
  (`DOC_*` notes, `IMAGE_CAPS`): `python3 -I fpga/hds307s/regmap_v3.py --write-docs` rewrites them, the plain run fails
  when docs/46 is stale.

## Build

Emit, simulation and synthesis run on any machine with Python + Amaranth, iverilog and yosys, but they are heavy: the
maintainers run them on a build host through `toolchain/gf.sh` (read its header and `toolchain/README.md` first; it sets
`AMARANTH_PY` there). Never edit sources on the build host; `gf.sh` mirrors this tree there.

1. Emit one block (a key of `CLASSES` in `emit.py`) or the core top, with optional constructor parameters:

       toolchain/gf.sh run -j -n <job> -i fpga -- bash -c 'cd fpga && "$AMARANTH_PY" -m hds307s.emit recorder build/emit slots=1'

2. Emit the chip top (module `hds307s_fpga`; `HDS_REDUCED=1` in front of the python command gives the on-device test
   image):

       toolchain/gf.sh run -j -n <job> -i fpga -- bash -c 'cd fpga && "$AMARANTH_PY" -m hds307s.emit chip build/emit'

3. Verify a block (emit, testbench, injected faults that must fail, quick synthesis; last log line
   `VERDICT <blk> PASS|FAIL ...`), or run place and route of the chip:

       AMARANTH_PY=<python with Amaranth> bash fpga/verify/<blk>/verify.sh     # one block, on any machine
       AMARANTH_PY=<python with Amaranth> bash fpga/verify/all.sh              # all blocks, last line ALL PASS <n>/<n>
       toolchain/gf.sh run -j -n <job> -i fpga -i toolchain -- bash fpga/verify/<blk>/verify.sh
       toolchain/gf.sh wait <job>
       toolchain/gf.sh run -j -n <job> -i fpga -- bash fpga/verify/chip/pnr.sh

Emitted Verilog lands in the job tree on the build host (`fpga/build/emit/<block>.v` above, `fpga/build/verify_<blk>/` for a verification); fetch it with
`GF_R=git/hds307s_jobs/<job> toolchain/gf.sh pull fpga/build/<dir>`. A job name is never reused.

Rules for edits: `emit.py` converts with `emit_src=False`, so comments never reach the Verilog, but Python Signal,
port and module names do - testbenches probe them and the fault injection of `fpga/verify/` edits them, so renaming one
is an interface change. The fault injections match exact source lines
(`fpga/verify/*/damages.tsv`; check with `python3 -I fpga/verify/dmg_check.py`).

## Image variants

One rule (docs/46 §1): a row with a caps name exists only with its caps bit (`regmap_v3.ROW_CAPS` / `TEST_ROWS`,
`regmap_v3.image_caps`); absent rows read 0, ignore writes and their logic is not built.
- product image (default): every block except the legacy ones, no debug row; caps 0x0030 = XY block + trigger types.
- test-flag image (`HDS_TEST_FLAG=1`): the product + the debug rows: unit test bank page 1 0x91-0x9F, screenshot
  read-back 0xA0-0xA5, BW-2 registers 0xA6-0xA8; caps 0x9C30.
- reduced image (`HDS_REDUCED=1`, the on-device unit test image): host facade, board pins, generator and LCD compose
  only (the data path is left out, its registers read 0) plus every debug row, the unit test TDC rows 0xB0-0xB8 (caps
  unit_bank) and the pull probe; caps 0x1F20.
- `HDS_BUILD=<hex>` = the build word (register 0x06); `fpga/verify/chip/pnr.sh` refuses an unset one.
