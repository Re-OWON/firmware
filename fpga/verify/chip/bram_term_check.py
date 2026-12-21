#!/usr/bin/env python3
"""BRAM register-mode / output-enable term gate (NI10-BRAMTERM = review 2026-12-21-ni10-preflash-fable D8; build host, light;
called by chip/pnr.sh per seed).
Why: eg4_bitgen.py silently drops a PROPERTY the bit db does not know (comment at the PLL_DB_NAMES line), so a BRAM
REGMODE_A/B = OUTREG or an OCEAMUX/OCEBMUX the synthesis asked for can vanish between the synth netlist and the decoded
image without any other gate noticing (NI10: an OUTREG block with no register bit reads one clock early).
Check: per BRAM kind and term, the number of decoded terms PROPERTY(EMB[32K]<n>.<NAME>,<VALUE>) of <run>/decoded.json equals the
number of synth cells carrying that parameter value (<run>/synth.json = the netlist nextpnr read; string parameters carry a
trailing space on bit-like values, param_str() of eg4_bitgen.py strips it).
  kind EMB32K = EG_PHY_BRAM32K; kind EMB = EG_PHY_BRAM + EG_PHY_FIFO (both 9K sites, decoded token EMB0..3).
  compared terms: REGMODE_* = OUTREG (NOREG is the db default and may be left out of the decode), OCE*MUX with every value.
A count mismatch in either direction (term lost, or a term the synth never asked for) prints BRAM_TERM_CHECK FAIL, rc 1.
Usage: bram_term_check.py RUN_DIR | --synth SYNTH.json --decoded DECODED.json | --selftest
Last line BRAM_TERM_CHECK PASS|FAIL."""
import argparse
import collections
import copy
import json
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
KIND = {"EG_PHY_BRAM": "EMB", "EG_PHY_FIFO": "EMB", "EG_PHY_BRAM32K": "EMB32K"}
TERM = re.compile(r"PROPERTY\((EMB(?:32K)?)\d\.((?:REGMODE_\w+)|(?:OCE\w*MUX)),(\w+)\)$")


def wanted(name, val):
    """Compared (name, value): REGMODE_* only with OUTREG; OCE*MUX with any value."""
    return val == "OUTREG" if name.startswith("REGMODE_") else name.startswith("OCE") and name.endswith("MUX")


def synth_counts(synth):
    c = collections.Counter()
    for mod in synth["modules"].values():
        for cell in mod.get("cells", {}).values():
            kind = KIND.get(cell.get("type"))
            if kind is None:
                continue
            for k, v in cell.get("parameters", {}).items():
                v = v.strip() if isinstance(v, str) else str(v)
                if (k.startswith("REGMODE_") or (k.startswith("OCE") and k.endswith("MUX"))) and wanted(k, v):
                    c[(kind, k, v)] += 1
    return c


def decoded_counts(decoded):
    c = collections.Counter()
    for tile in decoded.values():
        for t in tile.get("terms", []):
            m = TERM.match(t)
            if m and wanted(m.group(2), m.group(3)):
                c[(m.group(1), m.group(2), m.group(3))] += 1
    return c


def check(synth, decoded, quiet=False):
    s, d = synth_counts(synth), decoded_counts(decoded)
    ok = True
    for key in sorted(set(s) | set(d)):
        same = s[key] == d[key]
        ok &= same
        if not quiet or not same:
            print("%s %-6s %-10s %-7s synth cells %3d  decoded terms %3d" % ("ok  " if same else "DIFF", key[0], key[1], key[2], s[key], d[key]))
    if not s and not d and not quiet:
        print("ok   no BRAM REGMODE=OUTREG / OCE*MUX terms on either side")
    print("BRAM_TERM_CHECK %s" % ("PASS" if ok else "FAIL"))
    return ok


def selftest():
    ref = json.load(open(os.path.join(HERE, "bram_term_ref/ni10_emb_slice.json")))   # ni10 preflash tiles/decoded.json: 8 emb_32k + 3 emb_slice tiles, REGMODE/OCE terms only
    # synth side: one cell per decoded EMB<n> / EMB32K<n> block with the parameters the terms came from, in the yosys
    # json shape of fpga/build/pnr/runs/s7pnr_s1/synth.json (cell type, "parameters", bit-like strings with a trailing space)
    cells = {}
    for tname, tile in sorted(ref.items()):
        by_blk = collections.defaultdict(dict)
        for t in tile["terms"]:
            m = re.match(r"PROPERTY\((EMB(?:32K)?)(\d)\.(\w+),(\w+)\)$", t)
            by_blk[(m.group(1), m.group(2))][m.group(3)] = m.group(4)
        for (kind, n), par in sorted(by_blk.items()):
            ty = "EG_PHY_BRAM32K" if kind == "EMB32K" else "EG_PHY_BRAM"
            cells["%s_%s_%s" % (tname, kind, n)] = {"hide_name": 0, "type": ty, "parameters": {k: (v + " " if v in "01" else v) for k, v in par.items()}, "attributes": {}, "connections": {}}
    synth = {"modules": {"top": {"cells": cells}}}
    n = sum(len(t["terms"]) for t in ref.values())
    res = []

    def case(label, sy, de, want):
        print("--- selftest: %s (expect %s)" % (label, "PASS" if want else "FAIL"))
        got = check(sy, de, quiet=True)
        res.append(got == want)
        if got != want:
            print("SELFTEST case wrong: %s" % label)

    case("real ni10 slice, %d terms, matching synth cells" % n, synth, ref, True)
    for pat, name in (("REGMODE_B,OUTREG", "one REGMODE_B=OUTREG term removed"), ("OCEBMUX,1", "one OCEBMUX=1 term removed")):
        de = copy.deepcopy(ref)
        done = False
        for tile in de.values():
            for t in list(tile["terms"]):
                if not done and t.endswith(pat + ")"):
                    tile["terms"].remove(t)
                    done = True
        assert done
        case("damage: decoded " + name, synth, de, False)
    sy = copy.deepcopy(synth)
    del next(c for c in sy["modules"]["top"]["cells"].values() if c["type"] == "EG_PHY_BRAM32K" and c["parameters"].get("REGMODE_B") == "OUTREG")["parameters"]["OCEBMUX"]
    case("damage: synth cell lost its OCEBMUX (decoded term unexplained)", sy, ref, False)
    sy = copy.deepcopy(synth)
    next(c for c in sy["modules"]["top"]["cells"].values() if c["type"] == "EG_PHY_BRAM32K")["parameters"]["REGMODE_A"] = "OUTREG"
    case("damage: synth asks one more REGMODE_A=OUTREG (decoded lacks the term)", sy, ref, False)
    ok = all(res)
    print("BRAM_TERM_CHECK SELFTEST %s" % ("PASS" if ok else "FAIL"))
    return ok


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("run", nargs="?")
    ap.add_argument("--synth")
    ap.add_argument("--decoded")
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args()
    if a.selftest:
        sys.exit(0 if selftest() else 1)
    sj = a.synth or os.path.join(a.run, "synth.json")
    dj = a.decoded or os.path.join(a.run, "decoded.json")
    sys.exit(0 if check(json.load(open(sj)), json.load(open(dj))) else 1)


if __name__ == "__main__":
    main()
