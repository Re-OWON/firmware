# Reads the block sources for the register table without importing them: the table is also read by the MCU build, which has
# no Amaranth, so this file uses the standard library only.
#   read_structs: the fields of every record struct. A block declares a setting once, in its <Block>Settings struct; the
#     table takes width, sign and order from there.
#   unread_settings: a settings field must be read by its block (`regmap_v3.py --block-sources`, fpga/verify/emit_check.sh).
import ast
import os
import re


# the modules whose structs the table names: the blocks, the pad layer (packed rows), iface.py (Commands). A struct in a
# module that is not listed is refused by the table ("no module has a struct")
STRUCT_MODULES = ("clocks", "compose", "fectl", "frontend", "gen", "iface", "pads", "readout", "record_capture", "stats", "trigger",
                  "trigser", "xy")


def read_structs(here):
    """{struct name: {field: (width, signed)}} of every `class Name(data.Struct)` in STRUCT_MODULES of directory `here`, the
    fields in the order of the struct. A field is annotated with a width: a number, signed(number), or a constant of the
    same module; any other shape is refused, not guessed"""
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
                                      for n in node.body if isinstance(n, ast.AnnAssign)}
    return structs


def _shape(node, constants, where):
    """(width, signed) of a field annotation"""
    signed = isinstance(node, ast.Call) and ast.unparse(node.func) == "signed" and len(node.args) == 1
    width = node.args[0] if signed else node
    width = constants.get(width.id) if isinstance(width, ast.Name) else getattr(width, "value", None)
    assert type(width) is int, "%s: width %s is no number the register table can read" % (where, ast.unparse(node))
    return width, signed


# settings fields a block reads under a computed name (a loop builds "name_%d"): block -> the name prefixes its source
# must contain; empty at present (no block builds a settings name in a loop). Every other field must be read as `.field`
# or as the quoted name "field" in the block's source (comments and docstrings left out)
COMPUTED_READS = {}
BLOCK_SOURCES = {"recorder": ("top",), "top": ("clocks", "pads")}  # block name -> module files, where they differ (top = the pad layer; the recorder ports are connected in top.py)


def unread_settings(native, here):
    """[(block, field)]: settings fields of `native` (regmap_v3.NATIVE) whose block source in directory `here` never reads
    them. A setting(block, field) on a W row makes the facade build the field and wire it into the block; a block that
    never reads it only costs the register bits."""
    bad = []
    for block, fields in sorted(native.items()):
        text = ""
        for source in BLOCK_SOURCES.get(block, (block,)):
            with open(os.path.join(here, source + ".py")) as f:
                text += re.sub(r'(\"\"\"|\'\'\').*?\1', "", f.read(), flags=re.DOTALL)   # docstrings out
        code = "\n".join(line.split("#")[0] for line in text.splitlines())
        for field, rows in fields:
            if re.search(r"\.%s\b|[\"']%s[\"']" % (re.escape(field), re.escape(field)), code):
                continue
            if any(field.startswith(p) and p in code for p in COMPUTED_READS.get(block, ())):
                continue
            bad.append((block, field))
    return bad
