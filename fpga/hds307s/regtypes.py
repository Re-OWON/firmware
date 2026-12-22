# Row type of the host register table (docs/46) and the constants of the image the row files need. The table itself is
# assembled by regmap_v3.py from one row file per owner window (rows_<owner>.py); this leaf module imports nothing, so the
# row files and regmap_v3.py can both import it. Standard library only: the MCU build reads the table.
#
# Row(addr, name, kind, width, ...): the first four values are positional, every other column is a keyword.
#   kind "W" settings word, "S" strobe, "R" read (no side effect), "T" write stream data (at its pointer, then +1),
#        "Q" read stream (FIFO pop), "P" stream pointer, "E" events (read; writing 1 clears the bit)
#   width = the bits the FPGA stores (W) or uses (T, P); the MCU writes 16-bit words, the bits above are dropped
#   signed = two's complement (a native / status field is signed when its row is)
#   images = the image kinds that have the row (names of IMAGE_KINDS in regmap_v3.py); () = every image. Unit test rows
#            only: every image has every row of the facade
#   group = COMMIT group name: a low word waits in the facade, the write of the highest word changes the whole group in one
#           clock (a group of APPLY rows waits for the record start instead)
#   apply = "row": the written value waits in the facade and reaches the block at the next record start, in the clock of
#           cmd.record_start (APPLY row, docs/46 §4 row 0x10); "any" / "rise" / "fall": the write (any / its rising
#           / falling edge) is a record-start event
#   sinks = where the row goes, one constructor per role:
#           setting(block, field, pos=, word=)     W row: a word of a block settings field (`word` = which row of a
#                                                  multi-row field, low word first; `pos` = place of the field in the
#                                                  block's settings record)
#           stream(block)                          T / P row, or a W row without a register (gen_jump, the palette): the
#                                                  block takes the write stream
#           command(block)                         S row: the block takes the strobe as the command of the row's name on
#                                                  its `cmd` port (block "top" = clocks.py, through Top.cmd)
#           status(block, field, pos=, word=, lsb=, width=)  R row: a block status field read through the row (`pos` =
#                                                  place in the block's status record, `word` as for setting)
#           own_read(block)                        R row the block answers itself
#   doc = docs/46 table text: a note (a table row), Follows(addr) (a table row of the head row at addr) or See(where)
#   fields = sub-fields of a packed W row: ((name, lsb, width), ...), tiling the stored width from bit 0
#   base = answered by every image, never moved (docs/46 §1)
#   owner = the window owner (WINDOWS in regmap_v3.py), set from the row file when the table is assembled
#   strobe = (read value, write key or None): the row is answered by the pad layer pads.py on the strobe path (no
#            core clock, no facade term); its sink is own_read("pads")
from typing import NamedTuple

IMAGE_ID_V3 = 0x53C4            # image ID of interface v3; later revisions of it change MAP_REV (0x04) only
MAP_REV = 2 << 8 | 0            # current revision of the table: [15:8] major (an address or a meaning changed), [7:0] minor
                                # (rows added); the history of all revisions is in docs/46
RELOAD_KEY = 0xD007             # 0xBE key, written twice, that reboots the FPGA into slot A (MCU bit order; = 0xB007 at the pads,
                                # bit 13/14 swap; docs/18, docs/43); the MCU reads it as regs::RELOAD_KEY
RELOAD_KEY_B = 0xD00B           # 0xBE key, written twice, that reboots the FPGA into slot B (MCU bit order; = 0xB00B at the pads);
                                # the MCU reads it as regs::RELOAD_KEY_B


class Sink(NamedTuple):
    """one place a row goes to / comes from; built by setting / stream / command / status / own_read below"""
    block: str
    field: str
    pos: int = 0
    word: int = 0
    lsb: int = 0
    width: int = 0


def setting(block, field, *, pos, word=0):
    return Sink(block, field, pos=pos, word=word)


def status(block, field, *, pos, word=0, lsb=0, width=0):
    return Sink(block, field, pos=pos, word=word, lsb=lsb, width=width)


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


class Row(NamedTuple):
    addr: int
    name: str
    kind: str
    width: int
    signed: bool = False
    images: tuple = ()
    group: str = ""
    apply: str = ""
    sinks: tuple = ()
    doc: object = None
    fields: tuple = ()
    base: bool = False
    strobe: tuple = ()
    owner: str = ""
