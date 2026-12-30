"""Which scopes an image of ours may be written to: the board this tree builds for and the model tags of the scopes with a board.
The FPGA loads its image by itself at power-on, so an image for another board drives pins of that board from the next power-on.
Reads: BOARDS of installer/common/rl_session.js, the one list of the tags. Writes nothing. A library: no exit code; BoardError
where that list cannot be read."""
import json
import os
import re

HERE = os.path.dirname(os.path.abspath(__file__))
TABLE = os.path.join(HERE, "..", "..", "installer", "common", "rl_session.js")
BOARD = "parallel"                    # the board the images of this tree are for: each release file and bundle names it
TAG_AT, TAG_BYTES = 0x7D83C, 20       # the model tag in a dump of the internal flash: ASCII, ended by a zero (rl_session.js TAG_AT)


class BoardError(Exception):
    pass


def boards(path=TABLE):
    """Board name -> list of model tags, as rl_session.js holds it."""
    with open(path) as f:
        found = re.search(r"^const BOARDS = (\{.*?\});$", f.read(), re.M | re.S)
    try:
        table = json.loads(found.group(1)) if found else None
    except ValueError:
        table = None
    good = isinstance(table, dict) and table and all(
        isinstance(tags, list) and tags and all(isinstance(tag, str) and tag for tag in tags) for tags in table.values())
    if not good:
        raise BoardError(f"{path}: no table BOARDS of board names with their model tags")
    return table


def tag_of(internal):
    """The model tag that a dump of the internal flash names, or None: a short dump, an empty field, no ending zero, a byte that is
    no printed letter."""
    field = bytes(internal[TAG_AT:TAG_AT + TAG_BYTES])
    end = field.find(0)
    if len(field) < TAG_BYTES or end <= 0 or not all(0x20 < byte < 0x7F for byte in field[:end]):
        return None
    return field[:end].decode("ascii")


def refusal(internal, board, table=None):
    """Why an image for `board` is not written to the scope with the internal flash `internal`, as one sentence, or None."""
    table = boards() if table is None else table
    tag = tag_of(internal)
    if tag is None:
        return "This scope does not name its model tag, so its board is not known: nothing was written."
    if board not in table:
        return f"The image is for the board {board!r}, which {os.path.basename(TABLE)} does not list: nothing was written."
    if tag not in table[board]:
        return f"This scope has the model tag {tag}, and the image is for a scope with the tag {', '.join(table[board])}: nothing was written."
    return None
