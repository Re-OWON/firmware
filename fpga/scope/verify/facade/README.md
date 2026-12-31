# facade/ - bench of the host register interface

The facade is the block between the bus of the microcontroller (EXMC) and the settings, commands
and status words of all other blocks (spec: `docs/developer/41-facade.md`). Two benches in Amaranth
simulation drive only its ports; `verify.sh` runs both, and `tb_rows.py` a second time for the board
with a serial link to the ADC (`HDS_BOARD=hds2102_ls`, variant `link`).

| File | What it does |
|---|---|
| `tb_rows.py` | every row of the register table, in clock steps |
| `tb_v3.py` | runs `tb_rows.py`, then the bus timing on a nanosecond time base |
| `rows.tsv` | the expected register table: the rows every board has |
| `rows_<board>.tsv` | the rows only that board has; `hds2202_ls` has those of `hds2102_ls` |
| `sim_dff.py` | simulation model of the flip-flop cell the facade instantiates |

## Expected table

`rows.tsv` and the file of the board list every row by name: kind, width, sign, apply rule, sinks (the block fields it
feeds), sub-fields, address; the row `map_rev` also holds the revision. It is a recorded copy of
`fpga/scope/regmap_v3.py`: a renumbered row or a new revision shows as a difference until the
file is recorded again with `--print-map`. The register model (class `Model`) is built from
these files and takes only the address of a name from `regmap_v3.py`, so an error in the table and
an error in the facade both show as a difference. The board code that `image_kind` reads is typed in
the bench.

A write row whose registers are in its block (all of `link`) is compared up to the write stream,
address and word; `fpga/scope/verify/link/` shows what the block does with it. A row of another board
is an address without a row.

## Checks of tb_rows.py

A failed check prints `BAD <label>: ...`, for each label only once. `<image>` is `product`, `debug`
or `unit`; every image has every row of the board. An address without a row reads 0 and ignores
writes; its label is `unmapped_0xNN`.

| Label | What is checked |
|---|---|
| `table check` | `regmap_v3.check()` accepts the table (no address or name twice, field words, adjacency, windows, apply rules); a refusal by one of `TABLE_RULES` prints `table check <rule>` |
| `map <name>` | the row in `regmap_v3.py` equals the recorded row; the `fields` cell of `image_kind` also holds the value of every image kind |
| `field <name>` | width and sign of the settings fields the row feeds |
| `<image> power-up <name>` | before the first write the settings bits of the row are 0, and there is no command and no event |
| `<image> read <name>` | read of all 256 addresses while every status field has a random value, then its complement: the right word, at most one pop and only of the row's own FIFO, no other effect |
| `<image> write <name>` | write to all 256 addresses, then a pattern and its complement to every written row, then random writes. After each write all settings fields, the commands, the write stream and the event word equal the model. A write to a settings row of the trigger window gives one pulse in the clock of the new value, `thresholds_written` for the four threshold rows and `trigger_restart` for the others, any other write none |
| `<image> bus idle` | the data lines are driven only inside a read; a strobe without chip select has no effect at any address |
| `<image> fifo read, valid drops during the read` | the FIFO turns empty inside the read: the facade still pops, and the read counts as an underrun |
| `<image> read <name> while its source changes` | a status field changes while NOE is low: the word is the one taken at the start of the read |
| `event <name>` | a one-clock event at each clock offset around the write that clears its bit is cleared when it comes earlier than one clock before the clear, kept from then on, and changes no other bit |

## Checks of tb_v3.py

The strobe phase against the core clock is swept in steps of 1 ns over all 8 ns; a line
`SWEEP <path> <shape> pass=n/8 fail=[..]` gives the result per phase.

- Writes: a settings row and a write-stream row, alone and four back to back; the segment time
  after a write of `seg_sel`.
- FIFO bursts of 8 reads against a model of the record FIFO, prefilled and with a live source.
- One element that becomes valid inside a read, at offsets 0 to 40 ns after NOE falls: the read
  either returns it and pops it, or counts as an underrun and keeps it. These checks have their own
  result line, `RESULT f1`.
- The limits of `docs/developer/41-facade.md`, "Bus timing": distance of two writes, gap between two reads,
  late read address, one stray sample on NOE, on NWE and on the address.
