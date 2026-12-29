#!/usr/bin/env python3
"""Cell instances the STA timed by a fallback, per cell type, against a list of allowed types.
  python3 -I toolchain/nextpnr_eg4/timing/sta_fallback.py DEC_SDF.LOG [ALLOWED.tsv]       (default fallback_allowed.tsv)
  python3 -I toolchain/nextpnr_eg4/timing/sta_fallback.py --selftest
DEC_SDF.LOG = stdout of `prjeagle.sta.sdf write` (fpga/verify/chip/flow_seed.sh dec_sdf.log, preflash_sta.sh, s7pkg.sh), made by
a prjeagle with process/briefs/2026-12-23-timing-holdout.fork.patch (the "FALLBACK instances" lines: one per level and cell type =
number of INSTANCES that took the level, an instance with several arcs counts once). Levels: generic, subset, refused,
check (see the table header). A level and type with more instances than the list allows (not listed = 0) fails.
Exit: 0 = nothing above the list; 1 = a listed cap exceeded or an unlisted type on a fallback; 2 = VOID: the log has no
"FALLBACK instances counted" line (a STA without the count, or the write failed): nothing is judged.
Prints one line, for pnr.sh / the package step: STA fallback: N cells, level type n ..."""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))


def parse_log(text):
    """-> (cells timed, {(level, type): instances}) or None without the marker line"""
    m = re.search(r"^FALLBACK instances counted\t(\d+) cells", text, re.M)
    if not m:
        return None
    return int(m.group(1)), {(lv, t): int(n) for lv, t, n in re.findall(r"^FALLBACK instances\t(\w+)\t(\w+)\t(\d+)$", text, re.M)}


def parse_allowed(text):
    out = {}
    for line in text.splitlines():
        if line.startswith("#") or not line.strip():
            continue
        f = line.split("\t")
        out[(f[0], f[1])] = None if f[2] == "*" else int(f[2])
    return out


def judge(counts, allowed):
    """-> list of (level, type, n, cap) above the list (cap None = unlisted -> 0)"""
    bad = []
    for (lv, t), n in sorted(counts.items()):
        cap = allowed.get((lv, t), 0)
        if (lv, t) in allowed and allowed[(lv, t)] is None:
            continue
        if n > cap:
            bad.append((lv, t, n, cap))
    return bad


def run(text, allowed_text, label):
    p = parse_log(text)
    if p is None:
        print("STA fallback: VOID, %s has no 'FALLBACK instances counted' line (STA without the count, or the write failed)" % label)
        return 2
    cells, counts = p
    bad = judge(counts, parse_allowed(allowed_text))
    print("STA fallback: %d cells timed; %s" % (cells, ", ".join("%s %s %d" % (lv, t, n) for (lv, t), n in sorted(counts.items())) or "no fallback"))
    for lv, t, n, cap in bad:
        print("STA fallback FAIL: %s %s: %d instances, %s" % (lv, t, n, "type not on the list" if (lv, t) not in parse_allowed(allowed_text) else "list allows %d" % cap))
    return 1 if bad else 0


# Logs: output of the patched `prjeagle.sta.sdf write` (the patch is the model: its print of "FALLBACK instances counted" and
# "FALLBACK instances level type n"), recorded 2026-12-23 on the installed 5.0.3 tables.
IMG = """routing: {}
FALLBACK instances counted\t9784 cells
FALLBACK instances\tcheck\tBRAM\t2
FALLBACK instances\tcheck\tLSLICE\t907
FALLBACK instances\tcheck\tMSLICE\t41
FALLBACK instances\tgeneric\tBRAM\t2
FALLBACK instances\tsubset\tBRAM\t2
FALLBACK instances\tsubset\tPAD\t52
"""   # work/main/s7pkg/lane2a/preflash/img_0x100000, installed tables; written by the sdf write BEFORE the hard block rule (prjeagle
# 6d1fe33, sdf.py HARD_BLOCKS in cmd_write): its BRAM check / generic lines are what that rule now refuses
IMG_HARD = IMG.replace("FALLBACK instances\tcheck\tBRAM\t2\n", "").replace("FALLBACK instances\tgeneric\tBRAM\t2\n", "")   # the image without them
# the same image once its BRAM and PAD configurations are learned (TMG-LEARN, caps 0): no subset line left. HYPOTHESIS until the learn
# run is installed and the ni14 log is counted again (gf command in the TMG-LEARN hand-back)
IMG_LEARNED = IMG_HARD.replace("FALLBACK instances\tsubset\tBRAM\t2\n", "").replace("FALLBACK instances\tsubset\tPAD\t52\n", "")
# ni14 (img_0x000000 of the package ni14): its dec_sdf.log (an STA without the instance count) says 'subset configuration': 48 = the
# 16 BI pads of nl/cells.json x 3 arcs, no other hard block or pad fallback (probe against the tables 12-23). The instance count 16 is
# DERIVED from that, not a recorded FALLBACK line; the cell count is a placeholder (the judge does not use it)
NI14_OLD = "FALLBACK instances counted\t4600 cells\nFALLBACK instances\tsubset\tPAD\t16\n"   # cell count: placeholder, not judged
# simtest/t_lut6 (one 6-input LUT design) with the tables of chipdata/5.0.3-before-lut6 (no FUNC6 key), the table state of PNR-STA-GAP
LUT6_OLD = """FALLBACK instances counted\t80 cells
FALLBACK instances\tgeneric\tLSLICE\t16
FALLBACK instances\trefused\tPAD\t12
FALLBACK instances\tsubset\tPAD\t12
"""
LUT6_NEW = """FALLBACK instances counted\t80 cells
FALLBACK instances\trefused\tPAD\t12
FALLBACK instances\tsubset\tPAD\t12
"""   # the same design, installed tables (46 FUNC6 keys)


def selftest():
    allowed = open(os.path.join(HERE, "fallback_allowed.tsv")).read()
    nokey = "\n".join(l for l in allowed.splitlines() if not l.startswith("subset\tPAD"))   # one removed key
    ok = True
    for name, txt, al, want in (
            ("image of the 12-23 log (BRAM generic / check)", IMG, allowed, 1),     # caps 0 since the hard block rule
            ("image with its subset BRAM / PAD (not learned)", IMG_HARD, allowed, 1),   # subset caps 0 since TMG-LEARN
            ("image with its BRAM / PAD configurations learned", IMG_LEARNED, allowed, 0),
            ("BRAM refused (hard block, unlearned configuration)", IMG_LEARNED + "FALLBACK instances\trefused\tBRAM\t2\n", allowed, 1),
            ("BRAM subset (a learned configuration with fewer settings)", IMG_LEARNED + "FALLBACK instances\tsubset\tBRAM\t1\n", allowed, 1),
            ("one more LSLICE generic instance", IMG_LEARNED + "FALLBACK instances\tgeneric\tLSLICE\t1\n", allowed, 1),
            ("ni14 before the pad learning (16 BI pads)", NI14_OLD, allowed, 1),
            ("table without the LUT6 arcs", LUT6_OLD, allowed, 1),
            ("table with the LUT6 arcs, pads learned", LUT6_NEW.replace("refused\tPAD\t12\n", "").replace("subset\tPAD\t12\n", ""), allowed, 0),
            ("PAD refused (clock arc untimed)", LUT6_NEW, allowed, 1),
            ("PAD subset 1, key removed from the list", IMG_LEARNED + "FALLBACK instances\tsubset\tPAD\t1\n", nokey, 1),
            ("PAD subset 1 over its cap 0", IMG_LEARNED + "FALLBACK instances\tsubset\tPAD\t1\n", allowed, 1),
            ("log without the count line", "IOPATH: {}\n", allowed, 2)):
        got = run(txt, al, name)
        print("selftest %-44s rc %d (want %d) %s" % (name, got, want, "ok" if got == want else "WRONG"))
        ok &= got == want
    print("sta_fallback selftest: %s" % ("PASS" if ok else "FAIL"))
    sys.exit(0 if ok else 1)


def main():
    a = sys.argv[1:]
    if a == ["--selftest"]:
        selftest()
    if not 1 <= len(a) <= 2 or a[0].startswith("-"):
        raise SystemExit(__doc__)
    if not os.path.exists(a[0]):
        print("STA fallback: VOID, %s does not exist" % a[0])
        sys.exit(2)
    sys.exit(run(open(a[0]).read(), open(a[1] if len(a) > 1 else os.path.join(HERE, "fallback_allowed.tsv")).read(), a[0]))


main()
