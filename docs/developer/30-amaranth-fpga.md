# 30 - FPGA design overview

The FPGA design of this firmware: an Amaranth (Python HDL) design for the Anlogic EG4X20 on the HDS307S board, written
from scratch. The stock bitstream and its reverse-engineered description are evidence of
what the board and the firmware need, never a template: no recovered RTL is instantiated or ported.

- **Code:** `fpga/scope/` (one Python module per block, `top.py` wires them, `chip.py` = chip top, `emit.py` writes
  Verilog); `fpga/common/` = what it shares with the restore image (`fpga/restore/`). Start with `fpga/README.md`.
- **Verification:** `fpga/*/verify/<blk>/verify.sh` per block, `fpga/scope/verify/chip/` for the whole chip,
  `fpga/common/flow/` for place and route, bitstream and timing; how to run them: the recipes of the toolchain (not published).
- **Specs:** this document (overview), docs/31 (shared interfaces), docs/46 (register map), one document per block
  (table in §2).

## 1. The design in one paragraph

Fixed by the board: the MCU's EXMC bus (16-bit data, 8-bit address, no interrupt line: the MCU polls; docs/46 §0), a dual
8-bit ADC at 125 MSa/s per channel (interleaved 250 MSa/s on one channel), a 14-bit DAC at 125 MSa/s, a 320 x 240 LCD at
6.49 MHz with a 16-colour palette, slow front-end control pins (relays, offset PWMs; driven from the core clock), PLL clocks 125 MHz (with phase steps) /
6.49 MHz from the 10 MHz board oscillator. The EG4X20 has 64 BRAM9K, 16 BRAM32K (= the 64K x 8 sample store) and 32 MULT18. Four mechanisms carry
everything (docs/31):
- **A sample numbers:** every sample carries a running number; the trigger reports a number and the recorder computes
  the record window from it, so any stage may add pipeline registers without moving the trigger point.
- **B rings with an owner:** the sample store is split into 2^n rings (n = 0 .. 4); a record is written into one ring and a
  reader owns the ring it was given until it releases it (take port); the recorder never takes a ring away.
- **C settings at a boundary:** MCU writes land in the facade and are applied at a defined boundary (record start, frame
  start, immediately); a multi-word value applies with its last (high) word; the LCD domain (compose) receives its
  settings by toggle hand-over, every other block runs in the core clock.
- **D one register decode:** the host facade decodes the register interface (docs/46) into per-block settings records,
  commands and write streams; status and events are views of block state.

Division of work with the MCU: the FPGA acquires, triggers, records and streams records to the MCU; the MCU computes the
trace spans, measurements and FFT and draws grid, text and menus into the overlay; the FPGA composes overlay, trace spans,
REF traces and XY dots onto the LCD. The generator plays a 1024-point table uploaded by the MCU. Deep memory uses one
ring over the whole store (32K samples per channel, 64K on one channel).

## 2. Components

Each block = one module in `fpga/scope/`, one design document, one verification directory `fpga/scope/verify/<dir>/`.
| Block | Module(s) | Clock (MHz) | Spec | Verification |
|---|---|---|---|---|
| shared interfaces | `iface.py` | - | docs/31 | (used by all) |
| sample front end: 2 samples/clock + sample number, decimation, interleave, PEAK, offset / clamp / gain | `frontend.py` | 125 | docs/32 | `frontend/` |
| trigger: edge / level compare on the stream, reports the trigger sample number | `trigger.py` | 125 | docs/33 | `trigger/` |
| recorder + sample store: rings, record from the trigger number, roll, deep memory, segments | `record_capture.py` (`slot_manager.py`, `record_writer.py`, `segment_table.py`), `store.py` | 125 | docs/47 | `record_capture/`, `record_writer/`, `slot_manager/` |
| host read-out: take window, zip, FIFOs | `readout.py`, `prefetch.py`, `reader.py` | 125 | docs/47 §7, docs/31 §5 | `readout/` |
| streaming stats: record extremes, frequency counter | `stats.py` | 125 | docs/37 | `stats/` |
| XY plot | `xy.py` | 125 | docs/38 (y model), docs/46 §4 | `xy/` |
| compositor: overlay + trace spans + REF + palette -> LCD, screenshot read port | `compose.py` | 6.49 | docs/39 | `compose/` |
| front-end control + board outputs: relays / gain, offset PWMs, backlight, buzzer, DMM aux | `fectl.py` | 125 | docs/40 | `fectl/` |
| host facade: EXMC decode, settings, commands, write streams, read mux | `facade.py`, `regmap_v3.py` | bus / 125 | docs/41, docs/46 | `facade/`, `v3stim/` |
| generator: outer contract + core | `gen.py`, `gen_core.py` | 125 | docs/42, docs/developer/29-generator-design | `gen/` |
| top and chip: pads, PLLs, global clocks, multiboot, DDR IO | `top.py`, `chip.py`, `clocks.py`, `clock_table.py`, `pads.py`, `multiboot.py`, `pins.py` | all | docs/43, docs/09 | `chip/` |
| unit test bank (test and unit images) | `testbank.py` | - | docs/44 | `probes/` |
| EG4 primitive helpers | `eg4.py` | - | - | - |

Trace render, measurements and FFT (docs/45) are MCU work in interface v3 (docs/46 §3): their
FPGA modules and testbenches are gone; the docs stay as the behaviour reference.

One register table: `regmap_v3.py` (interface v3, docs/46).

Budget (BRAM9K / BRAM32K / MULT18) and register ownership: docs/31 §8 / §9.

## 3. Block document template

Every block document (docs/31 .. docs/47, after the docs/developer/29-generator-design pattern) has:
1. **Contract:** the registers the block serves (by row name; addresses are in docs/46), write order, read side effects
   and the observable behaviour, as a table; per value its semantics (signed / unsigned, unit, range). Latency that the
   firmware compensates with constants is exact at the boundary.
2. **Structure:** the block on mechanisms A-D, its settings record (fields, apply boundary), its ports.
3. **Verification:** the block testbench (directed + random against the contract), at least one injected fault that
   must make it fail ("damage"), quick synthesis of the emitted module (cells, BRAM, MULT18, logic depth).

HYPOTHESIS marks every contract item that is not proven by a simulation or a measurement; what the firmware cannot
observe is not a contract row.

## 4. Layout and tools

`fpga/scope/`: `iface.py` (shared interfaces), one module per block, `top.py`; the emitted Verilog is generated
(`fpga/build/`), never hand-edited. Amaranth = the fork of `toolchain/amaranth_pin.txt`, 0.6 style
(`lib.memory`, `lib.wiring`, explicit domains); every state element is a `Signal(init=...)` with the power-up value of
the contract. The chip reads an open primitive input as 1 (the OPEN-1 rule: docs/GLOSSARY.md, headers of `fpga/common/clocks.py` and `pads.py`): every
used primitive input is driven explicitly, unused ports stay open. Emit and simulation run from this tree (`fpga/README.md`); synthesis and place and route also need the chip data, which is not published.
