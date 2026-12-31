"""Which scopes an image of ours may be written to: the board this tree builds for, and the model tags and versions of the scopes with a board.
The FPGA loads its image by itself at power-on, so an image for another board drives pins of that board from the next power-on.
Reads: HDS_BOARD (default hds307s) and boards.json beside it, the one table of the boards, once at the import. Writes nothing. A library: no exit
code; BoardError where the table has another shape than this:
  unnamed_board    the only board that an image without a board name is taken for
  boards           board name, as each release file and bundle has it -> its row:
    fpga             the package of fpga/boards/
    release_file     the name of its update file in a release
    update_version   the version text of its Scope.upp: the last version the vendor gave out for the board. Its first number is that of every scope
                     with the board; a scope with the same tag and another first number has another board (docs/reverse-engineering/devices/boards.md)
    models           model: the name on the case and in *IDN?; tag: the model tag in its flash and in the vendor's update file (that of the HDS307S names
                     another model); tried: our RAM loader was started on a real scope of this model"""
import json
import os
import re

HERE = os.path.dirname(os.path.abspath(__file__))
TABLE = os.path.join(HERE, "boards.json")
FPGA_BOARD = os.environ.get("HDS_BOARD") or "hds307s"      # the package of fpga/boards/ this tree is built for, as fpga/boards/__init__.py reads it
# the model tag and the version of the original firmware in a dump of the internal flash: ASCII, ended by a zero; the installer reads the same two fields
TAG_AT, TAG_BYTES = 0x7D83C, 20
VERSION_AT, VERSION_BYTES = 0x7D814, 20
ROW = {"fpga": str, "release_file": str, "update_version": str, "models": list}
MODEL = {"model": str, "tag": str, "tried": bool}


class BoardError(Exception):
    pass


def first_number(version):
    """The first number of a version text like V8.8.2, or None."""
    found = re.match(r"V(\d+)\.", version)
    return int(found.group(1)) if found else None


def shaped(value, shape):
    """Whether `value` is an object with the keys of `shape` and no other, each of its type and not an empty text or list."""
    return isinstance(value, dict) and value.keys() == shape.keys() and all(
        type(value[key]) is kind and value[key] not in ("", []) for key, kind in shape.items())


def load(path=TABLE):
    """The table; BoardError: it cannot be read, it has another shape, or a name that has to tell two rows apart stands there twice."""
    try:
        with open(path, encoding="utf-8") as f:
            table = json.load(f)
    except (OSError, ValueError) as e:
        raise BoardError(f"{path}: {e}") from None
    if not shaped(table, {"unnamed_board": str, "boards": dict}) or table["unnamed_board"] not in table["boards"]:
        raise BoardError(f"{path}: no table of boards with the board of an image that names none")
    rows = table["boards"].values()
    for name, row in table["boards"].items():
        if not shaped(row, ROW) or first_number(row["update_version"]) is None or not all(shaped(model, MODEL) for model in row["models"]):
            raise BoardError(f"{path}: the row of the board {name!r} has another shape")
    models = [model for row in rows for model in row["models"]]
    for key, names in [(key, [row[key] for row in rows]) for key in ("fpga", "release_file")] + [(key, [m[key] for m in models]) for key in ("model", "tag")]:
        if len(set(names)) != len(names):
            raise BoardError(f"{path}: two rows have the same {key}")
    return table


_TABLE = load()
UNNAMED_BOARD, BOARDS = _TABLE["unnamed_board"], _TABLE["boards"]


def board_name(fpga_board):
    """The board of a package of fpga/boards/ as each release file and bundle names it; a package without a row keeps its name."""
    return next((name for name, row in BOARDS.items() if row["fpga"] == fpga_board), fpga_board)


def fpga_board(board):
    """The package of fpga/boards/ of a board name: the other way round."""
    return BOARDS[board]["fpga"] if board in BOARDS else board


BOARD = board_name(FPGA_BOARD)


def boards():
    """Board name -> model tag -> the first number of the version text of such a scope."""
    return {name: {model["tag"]: first_number(row["update_version"]) for model in row["models"]} for name, row in BOARDS.items()}


def release_files():
    """Board name -> the name of its update file in a release."""
    return {name: row["release_file"] for name, row in BOARDS.items()}


def update_versions():
    """Board name -> the version text of its Scope.upp."""
    return {name: row["update_version"] for name, row in BOARDS.items()}


def models():
    """Model tag -> the name on the case of the scope."""
    return {model["tag"]: model["model"] for row in BOARDS.values() for model in row["models"]}


def tried_tags():
    """The model tags of the scopes on which our RAM loader was started for real."""
    return {model["tag"] for row in BOARDS.values() for model in row["models"] if model["tried"]}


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
    first = first_number(version or "")
    if first is None:
        return "This scope does not name the version of its original firmware, so its board is not known: nothing was written."
    if first != table[board][tag]:
        return f"This scope came with the original firmware {version}, and the image is for a scope with V{table[board][tag]}: nothing was written."
    return None
