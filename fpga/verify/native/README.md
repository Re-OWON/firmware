# Verilog defines for the testbenches

`mk_fields_vh.py` prints the file `fields.vh` that a block testbench includes. The verify script of
the block runs it (cwd = `fpga/`, Python with Amaranth):

    python verify/native/mk_fields_vh.py BLOCK > fields.vh

| Define | Value | Source |
|---|---|---|
| `SETTINGS_W` | width of the settings record of the block | `SETTINGS` in `fpga/hds307s/regrecords.py` |
| `F_<FIELD>`, `F_<FIELD>_LSB` | the bits `settings[hi:lo]` of one field, and its offset | the same |
| `CMD_W`, `C_<NAME>` | width of the command record, bit offset of one command | `Commands` in `fpga/hds307s/iface.py` |
| `WS_<NAME>` | address of one write-stream row | `WSTREAM` in `fpga/hds307s/regmap_v3.py` |
| `STATUS_W` | width of the emitted status port: 16 bits per read word of the block, in address order; for a block without read words the size of its status record | `read_groups` in `fpga/hds307s/regrecords.py`, `Packed` in `fpga/hds307s/emit.py` |
| `S_<FIELD>_LSB` | bit offset of the low word of one status field in that port | `STATUS_FIELDS` in `fpga/hds307s/regmap_v3.py` |

Event fields are one-bit output ports with their own names and have no define.

A testbench with a second block, for example the recorder in the `readout` testbench, calls the
script again with `--prefix R --vec rset`: the settings and status defines get the prefix (`RF_*`,
`RS_*`, `RSETTINGS_W`, `RSTATUS_W`) and the settings vector is named `rset`. `CMD_W`, `C_*` and
`WS_*` are left out, because the `fields.vh` of the first block has them.
