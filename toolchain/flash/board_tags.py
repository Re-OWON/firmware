"""Which scopes an image of ours may be written to: the board this tree builds for, and the model tags and versions of the scopes with a board.
The FPGA loads its image by itself at power-on, so an image for another board drives pins of that board from the next power-on.
Reads: HDS_BOARD (default hds307s) and BOARDS of installer/common/rl_session.js, the one list of them. Writes nothing. A library: no exit code; BoardError
where that list cannot be read."""
import json
import os
import re

HERE = os.path.dirname(os.path.abspath(__file__))
TABLE = os.path.join(HERE, "..", "..", "installer", "common", "rl_session.js")
UNNAMED_BOARD = "parallel"            # the only board that an image without a board name is taken for (rl_session.js)
FPGA_BOARD = os.environ.get("HDS_BOARD") or "hds307s"      # the package of fpga/boards/ this tree is built for, as fpga/boards/__init__.py reads it
# the same board as each release file and bundle names it: a name of BOARDS
BOARD = UNNAMED_BOARD if FPGA_BOARD == "hds307s" else FPGA_BOARD
# the model tag and the version of the original firmware in a dump of the internal flash: ASCII, ended by a zero (rl_session.js)
TAG_AT, TAG_BYTES = 0x7D83C, 20
VERSION_AT, VERSION_BYTES = 0x7D814, 20


class BoardError(Exception):
    pass


def boards(path=TABLE):
    """Board name -> model tag -> the first number of the version text of such a scope, as rl_session.js holds it."""
    with open(path) as f:
        found = re.search(r"^const BOARDS = (\{.*?\});$", f.read(), re.M | re.S)
    try:
        table = json.loads(found.group(1)) if found else None
    except ValueError:
        table = None
    good = isinstance(table, dict) and table and all(
        isinstance(tags, dict) and tags and all(tag and type(first) is int for tag, first in tags.items()) for tags in table.values())
    if not good:
        raise BoardError(f"{path}: no table BOARDS of board names with their model tags and first version numbers")
    return table


def text_at(internal, at, length):
    """The text of a field in a dump of the internal flash, or None: a short dump, an empty field, no ending zero, a byte that is
    no printed letter."""
    field = bytes(internal[at:at + length])
    end = field.find(0)
    if len(field) < length or end <= 0 or not all(0x20 < byte < 0x7F for byte in field[:end]):
        return None
    return field[:end].decode("ascii")


def tag_of(internal):
    """The model tag that a dump of the internal flash names, or None."""
    return text_at(internal, TAG_AT, TAG_BYTES)


def refusal(internal, board, table=None):
    """Why an image for `board` (None: the image names no board) is not written to the scope with the internal flash `internal`, as one sentence, or None."""
    table = boards() if table is None else table
    tag = tag_of(internal)
    if tag is None:
        return "This scope does not name its model tag, so its board is not known: nothing was written."
    if board is not None and board not in table:
        return f"The image is for the board {board!r}, which {os.path.basename(TABLE)} does not list: nothing was written."
    board = UNNAMED_BOARD if board is None else board
    if tag not in table[board]:
        return f"This scope has the model tag {tag}, and the image is for a scope with the tag {', '.join(table[board])}: nothing was written."
    version = text_at(internal, VERSION_AT, VERSION_BYTES)
    first = re.match(r"V(\d+)\.", version or "")
    if first is None:
        return "This scope does not name the version of its original firmware, so its board is not known: nothing was written."
    if int(first.group(1)) != table[board][tag]:
        return f"This scope came with the original firmware {version}, and the image is for a scope with V{table[board][tag]}: nothing was written."
    return None
