"""Every check of a bench must have a damage that shows it can fail.

    python3 -I check_names.py DAMAGES.tsv VARIANT BENCH...

The check names are the texts in the calls of `check` and `fail` in the Verilog files BENCH. A name is proven when the expected
row of a damage of VARIANT starts with it (format: ../damage.py). Prints one BAD line per name without a damage; exit 1 if
there is one, or if the files hold no check at all."""
import re
import sys

table, variant, *benches = sys.argv[1:]
names = set()
for path in benches:
    for line in open(path, encoding="utf-8"):
        call = re.search(r"\b(?:check|fail)\s*\((.*)", line.split("//")[0])
        if call:
            names.update(re.findall(r'"([^"]*)"', call[1]))
damages = [line.rstrip("\n").split("\t") for line in open(table, encoding="utf-8") if line.strip() and not line.startswith("#")]
rows = [fields[4] for fields in damages if fields[3] == variant]
missing = sorted(name for name in names if not any(row == name or row.startswith(name + " ") for row in rows))
for name in missing:
    print(f"BAD no damage of variant {variant} for the check \"{name}\"")
print(f"INFO checks with a damage: {len(names) - len(missing)} of {len(names)}")
sys.exit(1 if missing or not names else 0)
