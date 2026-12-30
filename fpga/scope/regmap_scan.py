# Reads the block sources for the register table without importing them: the table is also read by
# the MCU build, which has no Amaranth, so this file uses the standard library only.
#   read_structs: the fields of every record struct. A block declares a setting once, in its
#     <Block>Settings struct; the table takes width, sign and order from there.
#   unread_settings: a settings field must be read by its block
#     (`regmap_v3.py --block-sources`, fpga/common/verify/emit_check.sh).
import ast
import operator
import os
import re

from boards import BOARD


# the modules whose structs the table names: the blocks, the pad layer (packed rows), iface.py
# (Commands). A struct in a module that is not listed is refused by the table ("no module has a
# struct")
STRUCT_MODULES = ("compose", "fectl", "frontend", "gen", "iface", "link", "pads", "readout", "record_capture", "stats", "trigger",
                  "trigser", "xy")


def read_structs(here):
    """{struct name: {field: (width, signed)}} of every `class Name(data.Struct)` in STRUCT_MODULES
    of directory `here`, the fields in the order of the struct. A field is annotated with a width:
    a number, signed(number), or a constant of the same module; any other shape is refused, not
    guessed. Fields under `if BOARD.<name>:` belong to the struct when that constant of the board
    is true"""
    structs = {}
    for file in (module + ".py" for module in STRUCT_MODULES):
        with open(os.path.join(here, file)) as f:
            tree = ast.parse(f.read(), file)
        constants = {}
        for node in tree.body:
            if isinstance(node, ast.Assign):
                try:
                    value = ast.literal_eval(node.value)
                except ValueError:                      # not a literal: no width
                    continue
                target = node.targets[0]
                names, values = (target.elts, value) if isinstance(target, ast.Tuple) else ([target], [value])
                constants.update({n.id: v for n, v in zip(names, values) if isinstance(n, ast.Name)})
            elif isinstance(node, ast.ClassDef) and [ast.unparse(b) for b in node.bases] == ["data.Struct"]:
                assert node.name not in structs, "%s: a second struct %s" % (file, node.name)
                structs[node.name] = {n.target.id: _shape(n.annotation, constants, "%s: %s.%s" % (file, node.name, n.target.id))
                                      for n in _fields(node.body, "%s: %s" % (file, node.name))}
    return structs


def _fields(body, where):
    """the field annotations of a struct body, those of a false board condition left out"""
    for node in body:
        if isinstance(node, ast.If):
            of_board, _, constant = ast.unparse(node.test).partition(".")
            assert of_board == "BOARD" and constant and not node.orelse, "%s: only `if BOARD.<name>:` is read here" % where
            if operator.attrgetter(constant)(BOARD):
                yield from _fields(node.body, where)
        elif isinstance(node, ast.AnnAssign):
            yield node


def _shape(node, constants, where):
    """(width, signed) of a field annotation"""
    signed = isinstance(node, ast.Call) and ast.unparse(node.func) == "signed" and len(node.args) == 1
    width = node.args[0] if signed else node
    width = constants.get(width.id) if isinstance(width, ast.Name) else getattr(width, "value", None)
    assert type(width) is int, "%s: width %s is no number the register table can read" % (where, ast.unparse(node))
    return width, signed


# Every settings field must be read as `.field` or as the quoted name "field" in the block's source
# (comments and docstrings left out).
# Block name -> module files, where they differ (top = the pad layer; the recorder ports are
# connected in top.py)
BLOCK_SOURCES = {"recorder": ("top",), "top": ("clocks", "pads")}


def _source_path(here, file):
    """the path of a block source: in the directory of the register table, else in the package
    `common` beside it (blocks that another chip uses too). In neither, open() names the first"""
    paths = [os.path.join(here, file), os.path.join(os.path.dirname(here), "common", file)]
    return next(filter(os.path.isfile, paths), paths[0])


def unread_settings(native, here):
    """[(block, field)]: settings fields of `native` (regmap_v3.NATIVE) whose block source
    (_source_path) never reads them. A setting(block, field) on a W row makes the facade build
    the field and wire it into the block; a block that never reads it only costs the register
    bits."""
    bad = []
    for block, fields in sorted(native.items()):
        text = ""
        for source in BLOCK_SOURCES.get(block, (block,)):
            with open(_source_path(here, source + ".py")) as f:
                # docstrings out
                text += re.sub(r'(\"\"\"|\'\'\').*?\1', "", f.read(), flags=re.DOTALL)
        code = "\n".join(line.split("#")[0] for line in text.splitlines())
        for field, rows in fields:
            if re.search(r"\.%s\b|[\"']%s[\"']" % (re.escape(field), re.escape(field)), code):
                continue
            bad.append((block, field))
    return bad
