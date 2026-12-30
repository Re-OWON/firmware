"""Every check of a bench must have a damage that shows it can fail.

    python3 -I check_names.py DAMAGES.tsv VARIANT BENCH...

Prints one BAD line per check name of the Verilog files BENCH that no damage of VARIANT (one, or
several with commas between) proves and that no_damage.tsv does not list, and per line of
no_damage.tsv that is not needed; exit 1 if there is one, or if the files hold no check at all.
no_damage.tsv: folder of DAMAGES.tsv, VARIANT, name, reason; the listed names are printed."""
import os
import re
import sys

TEXT = r'"[^"]*"'
REST = rf'((?:{TEXT}|[^;"])*)'          # to the end of the statement, over line ends


def table(path):
    with open(path, encoding="utf-8") as file:
        return [line.rstrip("\n").split("\t") for line in file if line.strip() and not line.startswith("#")]


# A check name in a bench is a text in a call of `check`, `chk`, `ck` or `fail`, or the start of a
# line `$display("BAD <name> ...")`: up to its first value or colon; the line "BAD %0s" of a check
# task has none, except for texts among its arguments. A line that `$finish` follows is about the
# input of the bench, no check.
def verilog_names(text):
    text = re.sub(rf"({TEXT})|//.*", lambda found: found[1] or "", text)
    names = set()
    for call in re.finditer(rf"\b(?:check|chk|ck|fail)\s*\({REST};", text):
        names.update(name[1:-1] for name in re.findall(TEXT, call[1]))
    for call in re.finditer(rf'\$display\s*\(\s*"BAD ([^"]*)"{REST};(?!\s*\$finish)', text):
        if call[1].startswith("%"):
            names.update(name[1:-1] for name in re.findall(TEXT, call[2]))
        else:
            names.add(re.split("[%:]", call[1])[0].strip())
    return names


# A damage proves the longest name that its expected row (format: fpga/common/verify/README.md,
# "Damages") starts with, or the only name that starts with the row; a row that fits several
# names proves none.
def proves(row, names):
    within = [name for name in names if row.startswith(name) and not row[len(name):len(name) + 1].isalpha()]
    beyond = [name for name in names if name.startswith(row + " ")]
    return max(within, key=len) if within else beyond[0] if len(beyond) == 1 else None


def main(damages, variant, *benches):
    block = os.path.basename(os.path.dirname(os.path.abspath(damages)))
    names = set()
    for path in benches:
        with open(path, encoding="utf-8") as file:
            names |= verilog_names(file.read())
    proven = {proves(fields[4], names) for fields in table(damages) if fields[3] in variant.split(",")} - {None}
    reasons = table(os.path.join(os.path.dirname(os.path.abspath(__file__)), "no_damage.tsv"))
    listed = {name: reason for b, v, name, reason in reasons if (b, v) == (block, variant)}
    bad = [f"no damage of variant {variant} for the check \"{name}\"" for name in sorted(names - proven - set(listed))]
    bad += [f"no_damage.tsv: \"{name}\" of {block} {variant} " + ("has a damage" if name in proven else "is no check")
            for name in sorted(listed) if name in proven or name not in names]
    for text in bad:
        print("BAD", text)
    for name in sorted(names & set(listed)):
        print(f"INFO no damage for \"{name}\": {listed[name]}")
    print(f"INFO checks of {block} {variant} with a damage: {len(proven)} of {len(names)}")
    return 1 if bad or not names else 0


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
