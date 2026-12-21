# Damage anchor check (local, light; cwd = hds307s/): run before a build-host launch of a block verify.sh (or of
# fpga/verify/emit_check.sh): every source damage must find its OLD text exactly once, so a stale anchor shows here and
# not on the build host as "anchor missing = not caught". Call forms (damage.sh srcdmg; emit_check.sh ledger damage):
#   [VAR=val ...] srcdmg CLASS LABEL OLD NEW [RUNARGS]   OLD in fpga/hds307s/<SRC> (SRC=<file>.py among the VARs, else
#                                                        <B>.py, B = the script's `B=` value)
#   python3 ... fpga/verify/srcdmg.py "<dir>/hds307s/<file>.py" OLD NEW   OLD in fpga/hds307s/<file>.py
# A quoted OLD / NEW may span lines (a trailing '\' or an open quote). The sed damages (dmg) act on the emitted Verilog
# and are not checked here (gf_preflight.sh: 'sed did not apply').
# Last line of a clean run: "dmg_check <B>: <n> anchors, 0 bad"; exit 1 lists the misses (or no source damage at all).
# Usage: python3 -I fpga/verify/dmg_check.py fpga/verify/<blk>/verify.sh [more scripts]
import re
import shlex
import sys


def calls(text):
    """(argv, line number) of every srcdmg / srcdmg.py call in a shell script, continuation lines joined"""
    lines = text.splitlines()
    i = 0
    while i < len(lines):
        line, at = lines[i], i + 1
        i += 1
        if "srcdmg" not in line or line.lstrip().startswith("#") or re.match(r"\s*srcdmg\(\)", line):
            continue
        while line.rstrip().endswith("\\") and i < len(lines):   # shell line continuation
            line = line.rstrip()[:-1] + " " + lines[i]
            i += 1
        while True:               # a quoted OLD / NEW spanning lines: join until shlex closes every quote
            try:
                a = shlex.split(line, comments=True)
                break
            except ValueError:
                if i >= len(lines):
                    raise
                line += "\n" + lines[i]
                i += 1
        yield a, at


def anchors(path):
    """[(source file, OLD, label, line)] of the script's source damages"""
    text = open(path).read()
    m = re.search(r"^B=(\w+)", text, re.M)
    blk = m.group(1) if m else None
    out = []
    for a, at in calls(text):
        k = 0
        env = {}
        while k < len(a) and re.match(r"^[A-Za-z_]\w*=", a[k]):
            n, v = a[k].split("=", 1)
            env[n] = v
            k += 1
        if a[k:k + 1] == ["srcdmg"]:
            out.append((env.get("SRC", f"{blk}.py"), a[k + 3], a[k + 2], at))
        elif any(w.endswith("fpga/verify/srcdmg.py") for w in a):
            j = next(j for j, w in enumerate(a) if w.endswith("fpga/verify/srcdmg.py"))
            out.append((a[j + 1].split("/hds307s/", 1)[1], a[j + 2], "srcdmg.py call", at))
    return blk, out


rc = 0
for path in sys.argv[1:]:
    blk, out = anchors(path)
    miss = []
    for src, old, label, at in out:
        c = open(f"fpga/hds307s/{src}").read().count(old)
        if c != 1:
            miss.append(f"line {at} {label!r}: {c} matches in {src} of {old!r}")
    print(f"dmg_check {blk or path}: {len(out)} anchors, {len(miss)} bad")
    for m in miss:
        print("  " + m)
    if miss or not out:
        rc = 1
sys.exit(rc)
