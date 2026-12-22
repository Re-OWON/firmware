# 30 - FPGA design overview

The FPGA design of this firmware: an Amaranth (Python HDL) design for the Anlogic EG4X20 on the HDS307S board, written
from scratch. The stock bitstream and its reverse-engineered description (`../docs/10`, `../docs/14`) are evidence of
what the board and the firmware need, never a template: no recovered RTL is instantiated or ported.

- **Code:** `fpga/hds307s/` (one Python module per block, `top.py` wires them, `chip.py` = chip top, `emit.py` writes
  Verilog). Start with `fpga/README.md`.
- **Verification:** `fpga/verify/<blk>/verify.sh` per block, `fpga/verify/chip/` for the whole chip (testbench, place
  and route, bitstream, timing); how to run them: `toolchain/README.md` "Recipes".
- **Specs:** this document (overview), docs/31 (shared interfaces), docs/46 (register map), one document per block
  (table in §2).

## 1. The design in one paragraph

Fixed by the board: the MCU's EXMC bus (16-bit data, 8-bit address, no interrupt line: the MCU polls; docs/46 §0), a dual
8-bit ADC at 125 MSa/s per channel (interleaved 250 MSa/s on one channel), a 14-bit DAC at 125 MSa/s, a 320 x 240 LCD at
6.49 MHz with a 16-colour palette, a 10 MHz serial front-end control, PLL clocks 125 MHz (with phase steps) / 10 MHz /
6.49 MHz. The EG4X20 has 64 BRAM9K, 16 BRAM32K (= the 64K x 8 sample store) and 32 MULT18. Four mechanisms carry
everything (docs/31):
- **A sample numbers:** every sample carries a running number; the trigger reports a number and the recorder computes
  the record window from it, so any stage may add pipeline registers without moving the trigger point.
- **B record slots with an owner:** free -> filling -> done -> being read -> free; a slot is freed when all its readers
  have released it.
- **C settings at a boundary:** MCU writes land in the facade and are applied at a defined boundary (record start, frame
  start, immediately); a multi-word value applies with its last (high) word; the DAC, LCD and 10 MHz domains receive
  settings by toggle hand-over.
- **D one register decode:** the host facade decodes the register interface (docs/46) into per-block settings records,
  commands and write streams; status and events are views of block state.

Division of work with the MCU: the FPGA acquires, triggers, records and streams records to the MCU; the MCU computes the
trace spans, measurements and FFT and draws grid, text and menus into the overlay; the FPGA composes overlay, trace spans,
REF traces and XY dots onto the LCD. The generator plays a 1024-point table uploaded by the MCU. Deep memory uses one
record slot of 32K / 64K samples.

## 2. Components

Each block = one module in `fpga/hds307s/`, one design document, one verification directory `fpga/verify/<dir>/`.
| Block | Module(s) | Clock (MHz) | Spec | Verification |
|---|---|---|---|---|
| shared interfaces | `iface.py` | - | docs/31 | (used by all) |
| sample front end: 2 samples/clock + sample number, decimation, interleave, PEAK, offset / clamp / gain | `frontend.py` | 125 | docs/32 | `frontend/` |
| trigger: edge / level compare on the stream, reports the trigger sample number | `trigger.py` | 125 | docs/33 | `trigger/` |
| recorder + sample store: record slots, window from the trigger number, roll ring, deep memory | `recorder.py`, `store.py` | 125 | docs/34 | `recorder/` |
| host read-out: take window, zip, FIFOs; resampler | `readout.py`, `resample.py` | 125 | docs/35 | `readout/` |
| streaming stats: record extremes, frequency counter | `stats.py` | 125 | docs/37 | `stats/` |
| XY plot | `xy.py` | 125 | docs/38 (y model), docs/46 §4 | `xy/` |
| compositor: overlay + trace spans + REF + palette -> LCD, screenshot read port | `compose.py` | 6.49 | docs/39 | `compose/` |
| front-end control + board outputs: relays / gain serial, offset PWMs, backlight, buzzer, DMM aux | `fectl.py` | 10 / bus | docs/40 | `fectl/` |
| host facade: EXMC decode, settings, commands, write streams, read mux | `facade.py`, `regmap_v3.py` | bus / 125 | docs/41, docs/46 | `facade/`, `v3stim/` |
| generator: outer contract + core | `gen.py`, `gen_core.py` | 125 (DAC) | docs/42, docs/29-generator-design | `gen/` |
| top and chip: pads, PLLs, global clocks, multiboot, DDR IO, async latches | `top.py`, `chip.py`, `clocks.py`, `clock_table.py`, `pads.py`, `multiboot.py`, `pins.py`, `eg4_async.v` | all | docs/43, docs/09 | `chip/` |
| unit test bank (test and unit images), pin pull probe (unit image) | `testbank.py`, `probe.py` | - | docs/44 | `probes/` |
| EG4 primitive helpers | `eg4.py` | - | - | - |

Trace render (docs/38), measurement engine (docs/36) and FFT (docs/45) are MCU work in interface v3 (docs/46 §3): their
FPGA modules and testbenches are gone (ADAPTER-RETIRE V1816, DEAD-FFT-PORTS); the docs stay as the behaviour reference.

One register table: `regmap_v3.py` (interface v3, docs/46); the stock register map table and its shadows are gone
(UT-D14 D21).

Budget (BRAM9K / BRAM32K / MULT18) and register ownership: docs/31 §8 / §9.

## 3. (removed)

## 4. Block document template

Every block document (docs/31 .. docs/45, after the docs/29-generator-design pattern) has:
1. **Contract:** the registers the block serves (write order, read side effects) and the observable behaviour, as a table
   with a provenance column; per value its semantics (signed / unsigned, unit, range). Latency that the firmware
   compensates with constants is exact at the boundary.
2. **New inside:** the structure on mechanisms A-D, the block's settings record (fields, apply boundary), its ports.
3. **Not kept:** stock behaviours deliberately not reproduced (scenario + why the firmware cannot see it).
4. **Verification:** the block testbench (directed + random against the contract), at least one injected fault that
   must make it fail ("damage"), quick synthesis of the emitted module (cells, BRAM, MULT18, logic depth).

Provenance classes of a contract row, strongest first: FW (stock firmware listing), stock simulation (black-box
simulation of the stock bitstream), DS (datasheet), OWN (own design, no stock counterpart), RTL-IF (interface of the
recovered stock RTL). RTL-IF rows are HYPOTHESIS with a named scenario; what the firmware cannot observe is not a
contract row. HYPOTHESIS marks every contract item that is not proven by ../docs/10, ../docs/14 or a simulation.

## 5. (removed)

## 6. (removed)

## 7. Layout and tools

`fpga/hds307s/`: `iface.py` (shared interfaces), one module per block, `top.py`; the emitted Verilog is generated
(`fpga/build/`), never hand-edited. Amaranth 0.5 on the build host (`~/amaranth-venv`), 0.6-compatible style
(`lib.memory`, `lib.wiring`, explicit domains); every state element is a `Signal(init=...)` with the power-up value of
the contract. The chip reads an open primitive input as 1 (the OPEN-1 rule, headers of `fpga/hds307s/clocks.py` and `pads.py`): every
used primitive input is driven explicitly, unused ports stay open as in the stock design. Emit, simulation and synthesis run on the build host through `toolchain/gf.sh`
(`toolchain/README.md`).
