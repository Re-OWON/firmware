"""A damage table (fpga/*/verify/<block>/damages.tsv): deliberate faults that a testbench must catch.
One damage per line, five TAB-separated fields (file, text to find, replacement, variant, expected
row); the format is described in fpga/common/verify/README.md, section "Damages". Lines starting with
# are comments; the comment line directly above a damage is its label.
    python3 -I damage.py list TSV             number, file, variant, expected row, label
    python3 -I damage.py apply TSV N FILE     apply damage N to FILE; exit 1 = not applicable
    python3 -I damage.py fit TSV FPGA GOOD    does every damage find its text: a .py file in a package below FPGA
                                              (module_path.py), a generated one in GOOD_<variant>/; prints
                                              DAMAGE_TEXT PASS|FAIL <n>/<all>
    python3 -I damage.py until EXPECTED CMD...  run CMD, copy its output; at the line "BAD <expected>" kill CMD
                                              and end the output with "STOPPED at BAD <expected>"
    python3 -I damage.py caught LOG EXPECTED  exit 0 = LOG has the line "BAD <expected>", no TIMEOUT
"""
import os
import re
import signal
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.dont_write_bytecode = True

from module_path import module_path  # noqa: E402  (needs the path above)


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


def applied(row, path):
    """The file at `path` with the damage `row` in it, as damaged() gives it"""
    file, old, new = row[:3]
    if old.startswith("re:") and re.search(r"@\w+@", old):
        with open(os.path.join(os.path.dirname(path), "fields.vh"), encoding="utf-8") as f:
            fields = f.read()
        old = re.sub(r"@(\w+)@", lambda m: re.search(rf"^`define {m[1]} (\d+)$", fields, re.M)[1], old)
    with open(path, encoding="utf-8") as f:
        return damaged(f.read(), file, old, new)


def fit(table, fpga, good):
    """Exit code of `fit`: 0 = every damage of the table finds its text"""
    missed, all_rows = 0, rows(table)
    for number, row in enumerate(all_rows, 1):
        try:
            why = applied(row, module_path(fpga, table, row[0]) if row[0].endswith(".py") else os.path.join(f"{good}_{row[3]}", row[0]))[1]
        except FileNotFoundError as error:
            why = str(error)
        if why:
            missed += 1
            print(f"damage {number} ({row[5]}): {why}")
    ok = all_rows and not missed
    print(f"DAMAGE_TEXT {'PASS' if ok else 'FAIL'} {len(all_rows) - missed}/{len(all_rows)}")
    return 0 if ok else 1


def is_row(line, expected):
    head = "BAD " + expected
    return line.startswith(head) and not re.match(r"\w", line[len(head):])


def until(expected, command):
    """Exit code of `until`: 0 = stopped at the row or CMD ended with 0. A row after a TIMEOUT line of
    the testbench does not count, as in `caught`"""
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))  # from `timeout`: CMD is killed below
    out, void = sys.stdout.buffer, False
    child = subprocess.Popen(command, stdout=subprocess.PIPE)
    try:
        for raw in child.stdout:
            out.write(raw)
            out.flush()
            line = raw.decode("utf-8", "replace")
            void = void or line.startswith("TIMEOUT")
            if not void and line.endswith("\n") and is_row(line[:-1], expected):
                out.write(f"STOPPED at BAD {expected}\n".encode())
                return 0
        return 1 if child.wait() else 0
    finally:
        child.kill()
        child.wait()


def main(argv):
    if argv[:1] == ["list"] and len(argv) == 2:
        for number, (file, _, _, variant, expected, label) in enumerate(rows(argv[1]), 1):
            print(number, file, variant, expected, label, sep="\t")
    elif argv[:1] == ["apply"] and len(argv) == 4:
        changed, why = applied(rows(argv[1])[int(argv[2]) - 1], argv[3])
        if why:
            sys.exit(why)
        with open(argv[3], "w", encoding="utf-8") as f:
            f.write(changed)
    elif argv[:1] == ["fit"] and len(argv) == 4:
        sys.exit(fit(*argv[1:]))
    elif argv[:1] == ["until"] and len(argv) > 2:
        sys.exit(until(argv[1], argv[2:]))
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
