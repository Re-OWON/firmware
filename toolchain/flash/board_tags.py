"""Which scopes an image of ours may be written to: the board this tree builds for, and the model tags and versions of the scopes with a board.
The FPGA loads its image by itself at power-on, so an image for another board drives pins of that board from the next power-on.
Reads: HDS_BOARD (default hds307s), BOARDS and RELEASE_FILES of installer/common/rl_session.js, the one list of them, and for tried_tags MODELS of rl_stock.js
beside it. Writes nothing. A library: no exit
code; BoardError where they cannot be read."""
import json
import os
import re

HERE = os.path.dirname(os.path.abspath(__file__))
TABLE = os.path.join(HERE, "..", "..", "installer", "common", "rl_session.js")
STOCK_TABLE = os.path.join(os.path.dirname(TABLE), "rl_stock.js")
UNNAMED_BOARD = "parallel"            # the only board that an image without a board name is taken for (rl_session.js)
FPGA_BOARD = os.environ.get("HDS_BOARD") or "hds307s"      # the package of fpga/boards/ this tree is built for, as fpga/boards/__init__.py reads it
# the model tag and the version of the original firmware in a dump of the internal flash: ASCII, ended by a zero (rl_session.js)
TAG_AT, TAG_BYTES = 0x7D83C, 20
VERSION_AT, VERSION_BYTES = 0x7D814, 20


class BoardError(Exception):
    pass


def board_name(fpga_board):
    """The board of a package of fpga/boards/ as each release file and bundle names it: a name of BOARDS."""
    return UNNAMED_BOARD if fpga_board == "hds307s" else fpga_board


def fpga_board(board):
    """The package of fpga/boards/ of a name of BOARDS: the other way round."""
    return "hds307s" if board == UNNAMED_BOARD else board


BOARD = board_name(FPGA_BOARD)


def json_table(name, path):
    """The object `const <name> = {..};` of rl_session.js, or None."""
    with open(path) as f:
        found = re.search(r"^const %s = (\{.*?\});$" % name, f.read(), re.M | re.S)
    try:
        return json.loads(found.group(1)) if found else None
    except ValueError:
        return None


def boards(path=TABLE):
    """Board name -> model tag -> the first number of the version text of such a scope, as rl_session.js holds it."""
    table = json_table("BOARDS", path)
    good = isinstance(table, dict) and table and all(
        isinstance(tags, dict) and tags and all(tag and type(first) is int for tag, first in tags.items()) for tags in table.values())
    if not good:
        raise BoardError(f"{path}: no table BOARDS of board names with their model tags and first version numbers")
    return table


def release_files(path=TABLE):
    """Board name -> the name of its update file in a release: one for each board of BOARDS, no name twice."""
    table, wanted = json_table("RELEASE_FILES", path), boards(path)
    if not isinstance(table, dict) or set(table) != set(wanted) or len(set(table.values())) != len(table):
        raise BoardError(f"{path}: RELEASE_FILES does not name one file of its own for each board of BOARDS")
    return table


def models(path=STOCK_TABLE):
    """Model tag -> the name on the case of the scope, of every row of MODELS of rl_stock.js: the tag of the HDS307S names another model."""
    with open(path) as f:
        found = {tag: model for model, tag in re.findall(r'^ *\{model: "([^"]+)", tag: "([^"]+)",', f.read(), re.M)}
    if set(found) != {tag for tags in boards().values() for tag in tags}:
        raise BoardError(f"MODELS of {path} and BOARDS do not have the same model tags")
    return found


def tried_tags(path=STOCK_TABLE):
    """The model tags of the scopes on which our RAM loader was started for real: `tried: true` in MODELS of rl_stock.js."""
    with open(path) as f:
        return set(re.findall(r'^ *\{model: "[^"]+", tag: "([^"]+)",.*\btried: true\b', f.read(), re.M))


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
