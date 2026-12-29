# Row type of the host register table (docs/developer/46-register-map.md) and the constants of the image
# the row files need. The table itself is assembled by regmap_v3.py from one row file per owner
# window (rows_<owner>.py); this leaf module imports nothing, so the row files and regmap_v3.py
# can both import it. Standard library only: the MCU build reads the table. The columns of a Row
# are described above class Row.
from typing import NamedTuple

# image ID of interface v3; later revisions of it change MAP_REV (0x04) only
IMAGE_ID_V3 = 0x53C4
# current revision of the table: [15:8] major (an address or a meaning changed), [7:0] minor (rows
# added); the history of all revisions is in docs/46
MAP_REV = 4 << 8 | 4
# map_rev of the restore image. Major 0 = the image has no rows of this table, only the
# image ID with the reload keys, map_rev, build and fpga_ready; so no firmware takes it for its own
RESTORE_MAP_REV = 0x0001
# 0xBE key, written twice, that reboots the FPGA into slot A (MCU bit order; = 0xB007 at the pads,
# bit 13/14 swap; docs/developer/18-fpga-multiboot.md); the MCU reads it as regs::RELOAD_KEY
RELOAD_KEY = 0xD007
# 0xBE key, written twice, that reboots the FPGA into slot B (MCU bit order; = 0xB00B at the pads);
# the MCU reads it as regs::RELOAD_KEY_B
RELOAD_KEY_B = 0xD00B


class Sink(NamedTuple):
    """one place a row goes to / comes from; built by setting / status / event / stream / command /
    own_read below"""
    block: str
    field: str
    lsb: int = 0


def setting(block, field):
    return Sink(block, field)


def status(block, field, *, lsb=0):
    return Sink(block, field, lsb)


def event(block, field, *, lsb):
    return Sink(block, field, lsb)


def stream(block):
    return Sink(block, "")


def command(block):
    return Sink(block, "")


def own_read(block):
    return Sink(block, "")


class See(str):
    """doc of a row explained in the docs/46 prose, not in a table"""


class Follows(int):
    """doc of a row that continues the table row of the head row at this address"""


# Columns of a Row. Row(addr, name, kind, width, ...): the first three values are positional,
# every other column is a keyword.
#   kind "W" settings word, "S" strobe, "R" read (no side effect), "T" write stream data (at its
#        pointer, then +1), "Q" read stream (FIFO pop), "P" stream pointer, "E" events (read;
#        writing 1 clears the bit)
#   width = the bits the FPGA uses, 16 when not stated; the MCU writes 16-bit words, the bits above
#           are dropped. A settings row must not state it: its width comes from the block's settings
#           struct
#   images = the image kinds that have the row (names of IMAGE_KINDS in regmap_v3.py); () = every
#            image. Unit test rows only: every image has every row of the facade
#   apply = when a written settings value reaches the block; not stated = with its own write
#           "high": the rows of a value wider than one word that its block uses all the time: the
#           low words wait in the facade, the write of the highest word changes the whole value in
#           one clock
#           "row": the written value waits in the facade and reaches the block at the next record
#           start, in the clock of cmd.record_start (APPLY row, docs/developer/46-register-map.md, row 0x10);
#           "any" / "rise" / "fall": the write (any / its rising / falling edge) is a record-start
#           event
#   sinks = where the row goes, one constructor per role. `field` is a field of the block's struct
#           (<Block>Settings, <Block>Status in the block's module), which is the one place that
#           states its width, sign and position. A field wider than 16 bit has one row per word, at
#           adjacent addresses, low word first
#           setting(block, field)                  W row: a block settings field
#           status(block, field, lsb=)             R row: a block status field; lsb = its place in a
#                                                  row of several fields
#           event(block, field, lsb=)              E row: a one-clock pulse of the block's status
#                                                  struct sets this event bit; block "facade" = a
#                                                  pulse made there
#           stream(block)                          T / P row, or a W row without a register
#                                                  (gen_jump, the palette): the block takes the
#                                                  write stream
#           command(block)                         S row: the block takes the strobe as the command
#                                                  of the row's name on its `cmd` port (block "top"
#                                                  = clocks.py, through Top.cmd)
#           own_read(block)                        R row the block answers itself
#   doc = docs/46 table text: a note (a table row), Follows(addr) (a table row of the head row at
#         addr) or See(where)
#   packed = the struct (<Name>Row) that names the sub-fields of a packed W row, from bit 0 up
#   base = answered by every image, never moved (docs/developer/46-register-map.md, Base ABI)
#   strobe = (read value, write key or None): the row is answered by the pad layer pads.py on the
#            strobe path (no core clock, no facade term); its sink is own_read("pads")
# Set by regmap_v3.py when the table is assembled, never in a row file:
#   owner = the window owner (WINDOWS in regmap_v3.py)
#   width, signed (two's complement), fields ((name, lsb, width), ...) = of a settings row, from the
#     structs
class Row(NamedTuple):
    addr: int
    name: str
    kind: str
    width: int | None = None
    images: tuple = ()
    apply: str = ""
    sinks: tuple = ()
    doc: object = None
    packed: str = ""
    base: bool = False
    strobe: tuple = ()
    owner: str = ""
    signed: bool = False
    fields: tuple = ()
