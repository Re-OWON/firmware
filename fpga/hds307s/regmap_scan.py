# Check of the register table against the block sources (text scan, standard library only): a settings field the table
# gives a block must be read by that block's source. Called by `regmap_v3.py --block-sources` (fpga/verify/emit_check.sh):
# mcu/regs/gen_regs.py and the bundle tools have no block sources, so check() does not run it.
import os
import re

# settings fields a block reads under a computed name (a loop builds "ref_first_%d" ...): block -> the name prefixes its
# source must contain (ref_first_ / ref_last_, not ref_: the plain ref_show is read by its own quoted name and must not
# satisfy a prefix); every other field must be read as `.field` or as the quoted name "field" in the block's source
# (comments and docstrings left out)
COMPUTED_READS = {"compose": ("ref_first_", "ref_last_")}
BLOCK_SOURCES = {"top": ("clocks", "pads")}  # block name -> module files, where they differ (the pad layer)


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
