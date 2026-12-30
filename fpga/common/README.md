# fpga/common - what both images use

A file lies here only if a run of the restore image reads it. What only the scope needs lies in `fpga/scope/`.
The constants of the board are in `fpga/boards/`. This package imports neither `scope` nor `restore`; `fpga/common/verify/structure_check.py` refuses it.

| what | where |
|---|---|
| modules: clocks, chip primitives, clock crossings, reload trigger, Verilog output | a row per file in `fpga/README.md`, "Modules" |
| base rows every image answers | `rows_base.py`, `regtypes.py`, `flash_map.py`; the rest of the register map is the scope's: `fpga/scope/regmap_v3.py` |
| place and route, bitstream, timing | `flow/`, see `fpga/common/flow/README.md` |
| shared scripts of the benches | `verify/`, see `fpga/common/verify/README.md` |
