"""The damage table of a block, fpga/verify/<block>/damages.tsv: deliberate faults that the block's testbench must catch.

One damage per line, five TAB-separated fields:

    file  old  new  variant  expected row

file      a name ending in .py: a source file in fpga/hds307s/ (the design is emitted again from the changed copy);
          any other name: a generated file of the variant (Verilog or an include file), changed after the emit
old, new  exact text; \\n, \\t and \\\\ stand for newline, TAB and backslash. In a .py file `old` must occur exactly once.
          In a generated file every occurrence is replaced (at least one); there `old` may also be a regular expression,
          written re:<pattern> (Python syntax, ^ and $ match at line ends, `new` may use \\g<1>); @NAME@ in the pattern
          is the value of `define NAME in the variant's fields.vh
variant   the build and testbench configuration to run (named in the block's verify.sh)
expected  the text after "BAD " in the testbench line that must appear: the start of the line, ending at a word end

Lines starting with # are comments; the comment line directly above a damage is its label. Empty lines are ignored.

    python3 -I damage.py list TSV                 number, file, variant, expected row, label (TAB-separated)
    python3 -I damage.py apply TSV N FILE         apply damage N to FILE in place; exit 1 = not applicable
    python3 -I damage.py caught LOG EXPECTED      exit 0 = LOG holds the line "BAD <expected>" and no TIMEOUT line
"""
import os
import re
import sys


def unescape(text):
    return re.sub(r"\\([nt\\])", lambda m: {"n": "\n", "t": "\t", "\\": "\\"}[m.group(1)], text)


def rows(path):
    """[(file, old, new, variant, expected, label)] of a damage table"""
    out, label = [], ""
    for number, line in enumerate(open(path, encoding="utf-8").read().split("\n"), 1):
        if line.startswith("#"):
            label = line[1:].strip()
            continue
        if line.strip():
            field = line.split("\t")
            if len(field) != 5 or not (field[0] and field[1] and field[3] and field[4].strip()):
                sys.exit(f"{path}:{number}: need file, old, new, variant, expected row")
            regex = field[1].startswith("re:")
            old, new = field[1:3] if regex else map(unescape, field[1:3])
            out.append((field[0], old, new, field[3], field[4].strip(), label or f"{field[0]}: {field[1]}"))
        label = ""
    return out


def damaged(text, file, old, new):
    """(changed text, None) or (None, why the damage does not apply)"""
    if old.startswith("re:"):
        if file.endswith(".py"):
            return None, "anchor missing: a .py damage needs exact text"
        changed = re.sub(old[3:], new, text, flags=re.M)
    else:
        count = text.count(old)
        if file.endswith(".py") and count != 1:
            return None, f"anchor missing: {count} matches in {file} of {old!r}"
        changed = text.replace(old, new)
    if changed == text:
        return None, f"anchor missing: nothing changed in {file} by {old!r}"
    if file.endswith(".v"):
        # an emitted `assign w = ...` whose w is read nowhere changes nothing: the emitter keeps
        # such name wires
        before, live, dead = set(text.split("\n")), False, []
        for line in changed.split("\n"):
            if line not in before:
                wire = re.match(r" *assign ([A-Za-z_][\w$]*) =", line)
                if wire and len(re.findall(rf"(?<![\w$]){re.escape(wire[1])}(?![\w$])", changed)) <= 2:
                    dead.append(wire[1])
                else:
                    live = True
        if dead and not live:
            return None, "anchor missing: only unread wires changed: " + " ".join(dead)
    return changed, None


def is_row(line, expected):
    head = "BAD " + expected
    return line.startswith(head) and not re.match(r"\w", line[len(head):])


def main(argv):
    if argv[:1] == ["list"] and len(argv) == 2:
        for number, (file, _, _, variant, expected, label) in enumerate(rows(argv[1]), 1):
            print(number, file, variant, expected, label, sep="\t")
    elif argv[:1] == ["apply"] and len(argv) == 4:
        file, old, new = rows(argv[1])[int(argv[2]) - 1][:3]
        if old.startswith("re:") and re.search(r"@\w+@", old):
            fields = open(os.path.join(os.path.dirname(argv[3]), "fields.vh"), encoding="utf-8").read()
            old = re.sub(r"@(\w+)@", lambda m: re.search(rf"^`define {m[1]} (\d+)$", fields, re.M)[1], old)
        changed, why = damaged(open(argv[3], encoding="utf-8").read(), file, old, new)
        if why:
            sys.exit(why)
        with open(argv[3], "w", encoding="utf-8") as f:
            f.write(changed)
    elif argv[:1] == ["caught"] and len(argv) == 3:
        log = open(argv[1], encoding="utf-8", errors="replace").read().split("\n")
        if any(line.startswith("TIMEOUT") for line in log):
            sys.exit("TIMEOUT")
        if not any(is_row(line, argv[2]) for line in log):
            seen = {}
            for line in log:
                if line.startswith("BAD "):
                    seen.setdefault(re.sub(r"\d+", "#", line)[:70], line[:110])
            sys.exit(f"no line 'BAD {argv[2]}'; seen: " + (" | ".join(list(seen.values())[:6]) or "no BAD line"))
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main(sys.argv[1:])
