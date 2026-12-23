"""Every check of a bench must have a damage that shows it can fail.

    python3 -I check_names.py DAMAGES.tsv VARIANT BENCH...

The check names are the texts in the calls of `check` and `fail` in the Verilog files BENCH (for the replay benches tb_replay.v and
the ports.vh of the block). A name is proven when the expected row of a damage of VARIANT starts with it (format: ../damage.py).
A name that no damage can prove stands in no_damage.tsv with the reason: folder of DAMAGES.tsv, VARIANT, name, reason; it is
printed. Prints one BAD line per name without either, and per line of no_damage.tsv that is not needed; exit 1 if there is one, or
if the files hold no check at all. A message that the bench prints without `check` and `fail` is about its own input, no check."""
import os
import re
import sys


def table(path):
    with open(path, encoding="utf-8") as file:
        return [line.rstrip("\n").split("\t") for line in file if line.strip() and not line.startswith("#")]


damages, variant, *benches = sys.argv[1:]
block = os.path.basename(os.path.dirname(os.path.abspath(damages)))
names = set()
for path in benches:
    for line in open(path, encoding="utf-8"):
        call = re.search(r"\b(?:check|fail)\s*\((.*)", line.split("//")[0])
        if call:
            names.update(re.findall(r'"([^"]*)"', call[1]))
rows = [fields[4] for fields in table(damages) if fields[3] == variant]
proven = {name for name in names if any(row == name or row.startswith(name + " ") for row in rows)}
listed = {name: reason for b, v, name, reason in table(os.path.join(os.path.dirname(os.path.abspath(__file__)), "no_damage.tsv"))
          if (b, v) == (block, variant)}
bad = [f"no damage of variant {variant} for the check \"{name}\"" for name in sorted(names - proven - set(listed))]
bad += [f"no_damage.tsv: \"{name}\" of {block} {variant} " + ("has a damage" if name in proven else "is no check")
        for name in sorted(listed) if name in proven or name not in names]
for text in bad:
    print("BAD", text)
for name in sorted(names & set(listed)):
    print(f"INFO no damage for \"{name}\": {listed[name]}")
print(f"INFO checks of {block} {variant} with a damage: {len(proven)} of {len(names)}")
sys.exit(1 if bad or not names else 0)
