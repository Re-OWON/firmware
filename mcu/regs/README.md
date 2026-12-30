# regs

The FPGA register table of the HDS307S app (interface v3, `docs/46`) and the bus access to it.
`no_std`, no dependencies.

## Contents

- The table, generated at build time by `gen_regs.py` (run by `build.rs`) from the FPGA register
  map module `regmap_v3` (`fpga/scope/regmap_v3.py`; the base rows: `fpga/common/rows_base.py`): one typed constant per row, the `addr` module of row
  addresses, write slices, wide values, field packers, CH1/CH2 and A/B row pairs, status and
  event bits, image kinds and the SPI1 map. No generated copy is committed.
- `link_rows`: the rows only an image for a board with an LVDS ADC has, from the table generated for
  the board hds2102_ls in every build, so that the code of that ADC compiles for each board.
- The `Bus` trait: one 16-bit register access plus one typed method per row kind.
  `mcu/fw/src/fpga_bus.rs` implements it on the EXMC bus.
- `Burst`: a FIFO burst read into a slice.
- The row kinds, named after the kinds of `regmap_v3`: `Setting`, `Strobe`, `ReadRow`, `Fifo`,
  `Events`, `Pointer`, `Stream`, `Wide` (a value spread over N words), `ReadWide`, `Field`. A
  `Fifo` has no address accessor, so a `read_row` / `read_raw` of it does not compile; its one
  CPU read is `Bus::pop`.

The sequences over `Bus` are in `fpgamap`; the model and the pure analysis (no bus access, no row
address; register values and the generated field packers only) are in `scope-core`.

Tests: `src/lib.rs` tests the bus traffic of each row kind and the generated pairs and packers;
`fpgamap` tests the generated table: `src/tests/reg_tables.rs` (write slices, wide values, start and
unit-test rows) and `tests/readers.rs` (every read item has a reader in the firmware).
