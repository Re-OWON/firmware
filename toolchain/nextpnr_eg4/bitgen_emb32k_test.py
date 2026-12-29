#!/usr/bin/env python3
"""Host test of eg4_bitgen.py EMB32K clock handling (EG4-EMB32K-CLKINV-ENC, source V3469 = TD ground truth gf emb32k_probe2;
supersedes the EG4-EMB32K-ESCLKINV refusal of CLKAMUX / CLKBMUX INV; light, no routed design, cwd any).
CLKAMUX / CLKBMUX = INV of EMB32K0 / EMB32K1 is encoded: the db's emb_32k entries MC1_CLK_1 / MC1_CLK_0 set the PIB bit
at emb y+2 (z0) / y+6 (z1). The db's emb_32k F_ESCLKINV_EMB0 / EMB1 are malformed (prjeagle.unpack --selftest lone '(' block),
so any ESCLK term stays refused (TD never sets it, probe2).
Fake cell: an EG_PHY_BRAM32K as eg4_brams_map.v of the yosys fork writes it (CSAMUX / WEAMUX / DATA_WIDTH / SRMODE / READBACK / RSTxMUX /
OCExMUX parameters, no CLKxMUX), site format of meta["sites"] (eg4_bitgen.py site_terms: token, prim, td_tile, td_type).
1. a normal EG_PHY_BRAM32K cell: site_terms passes; its terms hold no clock inversion.
2. cell CLKAMUX / CLKBMUX INV on z0 / z1: site_terms gives PROPERTY(EMB32Kn.CLK?MUX,INV) and no refusal; ESCLK on the cell is refused.
3. term lists: ESCLK terms (EMB0 / EMB1 / EMB32K0 / EMB32K1) refused; CLKxMUX INV and the db's own normal terms pass.
4. encode (prjeagle.pack.encode of the probe2 base tile list, needs the TD db and fpga/build/emb32k_probe2 of the main checkout, else
   skipped): default = no PIB clock bit; INV on A / B of z0 / z1 and A+B = exactly the bits of the probe2 diff.txt
   (f272 b3282 / b3280 z0 @ PIB x8y11, b3066 / b3064 z1 @ x8y15) = encode of the TD-built variant's decoded.json.
5. own-flow output (decoded.json of the gate's own build: argv[1] or env EG4_EMB32K_DECODED; none = skipped): every emb_32k
   tile passes the ESCLK check.
Last line BITGEN_EMB32K_TEST PASS|FAIL."""
import collections
import json
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, ".."))
import prjeagle_env  # noqa: E402   TF-D17: the tests run against the PINNED prjeagle.bitgen
sys.path.insert(0, prjeagle_env.check())
from prjeagle import bitgen as B  # noqa: E402

bad = []
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))  # hds307s/
# own-flow bitgen output of case 4: argv[1] or env EG4_EMB32K_DECODED (the gate passes its own build's decoded.json);
# none given = case 4 skipped, a given path that is absent = FAIL
DECODED = (sys.argv[1] if len(sys.argv) > 1 else os.environ.get("EG4_EMB32K_DECODED")) or None


def main_checkout():
    """hds307s/ of the main checkout: a worktree has no untracked toolchain/ext (host layout only). No git (gf job tree,
    s7pkg gate: toolchain/ext is in place there) = this tree."""
    try:
        common = subprocess.check_output(["git", "rev-parse", "--path-format=absolute", "--git-common-dir"],
                                         text=True, cwd=ROOT, stderr=subprocess.DEVNULL).strip()
    except (subprocess.CalledProcessError, OSError):
        return ROOT
    return os.path.join(os.path.dirname(common), "hds307s")


def refused(f, what):
    try:
        f()
    except SystemExit as e:
        if not all(w in str(e) for w in ("ESCLK", "EG4-EMB32K-ESCLKINV")):
            bad.append("%s: SystemExit %r lacks the db-gap naming" % (what, str(e)))
        else:
            print("refused as expected (%s): %s" % (what, str(e)[:110]))
        return
    bad.append("%s: not refused" % what)


def bram_cell(**extra):
    par = {"CSAMUX": "1", "CSBMUX": "1", "WEAMUX": "SIG", "WEBMUX": "SIG", "DATA_WIDTH_A": "16", "DATA_WIDTH_B": "16",
           "OCEAMUX": "0", "OCEBMUX": "0", "RSTAMUX": "0", "RSTBMUX": "0", "SRMODE": "SYNC", "READBACK": "OFF"}
    par.update(extra)
    return {"name": "ram32k_test", "type": "EG_PHY_BRAM32K", "parameters": par, "connections": {}}


def load_db_dir():
    cwd = os.getcwd()
    os.chdir(ROOT)                                       # the prjeagle db is built / found relative to hds307s/
    try:
        B.DB_DIR = prjeagle_env.db_dir()                 # TF-D17: the prjeagle chip db (importer from the TD install)
    except SystemExit:
        B.DB_DIR = os.path.join(main_checkout(), "toolchain/ext/prjeagle_db", prjeagle_env.pin()[:12], "eagle_20")
    finally:
        os.chdir(cwd)
    if not os.path.isabs(B.DB_DIR):
        B.DB_DIR = os.path.join(ROOT, B.DB_DIR)
    if not os.path.isdir(B.DB_DIR):                      # toolchain/ext is untracked: a worktree uses the main checkout's
        B.DB_DIR = os.path.join(main_checkout(), os.path.relpath(B.DB_DIR, ROOT))


def run_cell(c, tok="EMB32K0"):
    load_db_dir()
    site = {"token": tok, "prim": "EG_PHY_BRAM32K", "td_tile": "emb32k_x0y0", "td_type": "emb_32k"}
    B.INIT_RAMS[:] = []
    B.USED_RIDS.clear() if hasattr(B.USED_RIDS, "clear") else None
    return B.site_terms(c, site, collections.Counter())


PROBE = "fpga/build/emb32k_probe2"   # untracked (gf output): the main checkout's
# TD ground truth, probe2 diff.txt "IN + f<frame> b<file bit> ... emb_x8y9(emb_32k) MC1_CLK_n {PROPERTY(EMB32Kz.CLKxMUX,INV)} phys=x8y<Y>"
PROBE_BITS = {  # (z, port) -> (frame, file bit, PIB y)
    (0, "A"): (272, 3282, 11), (0, "B"): (272, 3280, 11), (1, "A"): (272, 3066, 15), (1, "B"): (272, 3064, 15)}


def encode_case(d, extra):
    """prjeagle.pack.encode bits of decoded dict d with extra terms added to emb_x8y9."""
    import copy
    from prjeagle import pack as eg4_pack
    d = copy.deepcopy(d)
    d["emb_x8y9"]["terms"] = sorted(set(d["emb_x8y9"]["terms"]) | set(extra))
    db = eg4_db_cache()
    return eg4_pack.encode(db, d)[0]


_DB = []


def eg4_db_cache():
    if not _DB:
        load_db_dir()
        _DB.append(B.chipdb.Database(B.DB_DIR))
    return _DB[0]


def case_encode():
    """Case 4: probe2 ground truth (diff.txt bits) against our encode of the base tile list + the INV term."""
    pdir = os.path.join(ROOT, PROBE)
    if not os.path.isdir(pdir):                          # untracked probe dir: a worktree uses the main checkout's
        pdir = os.path.join(main_checkout(), PROBE)
    if not os.path.isdir(pdir):
        print("no %s: case 4 skipped" % pdir)
        return
    diff = open(os.path.join(pdir, "diff.txt")).read()
    for (z, port), (fr, fb, y) in PROBE_BITS.items():     # the diff.txt really holds the bit we compare against
        pat = r"IN\s+\+ f%d b%d \(db \d+\) emb_x8y9\(emb_32k\) MC1_CLK_%d \{PROPERTY\(EMB32K%d\.CLK%sMUX,INV\)\} phys=x8y%d;" % (
            fr, fb, 1 if port == "A" else 0, z, port, y)
        if not re.search(pat, diff):
            bad.append("probe2 diff.txt lacks the ground-truth line z%d %s f%d b%d" % (z, port, fr, fb))
    for z in (0, 1):
        base = json.load(open(os.path.join(pdir, "base_z%d" % z, "tiles", "decoded.json")))
        b0 = encode_case(base, [])
        if any(("PIBTEST.CLKS" in t and t.endswith(",INV)")) for t in base["emb_x8y9"]["terms"]):
            bad.append("base_z%d holds a clock INV term" % z)
        for ports in ("A", "B", "AB"):
            terms = ["PROPERTY(EMB32K%d.CLK%sMUX,INV)" % (z, p) for p in ports]
            got = encode_case(base, terms) - b0
            want = {(PROBE_BITS[(z, p)][0], PROBE_BITS[(z, p)][1]) for p in ports}
            var = json.load(open(os.path.join(pdir, "%sinv_z%d" % (ports.lower(), z), "tiles", "decoded.json")))
            tdv = encode_case(var, []) - b0                # the TD-built variant's own tile list through the same encoder
            print("z%d %-2s INV: bits %s, diff.txt %s, TD variant %s" % (z, ports, sorted(got), sorted(want), sorted(tdv)))
            if got != want:
                bad.append("z%d CLK%sMUX INV: encoded %s != probe2 diff.txt %s" % (z, ports, sorted(got), sorted(want)))
            if got != tdv:
                bad.append("z%d CLK%sMUX INV: encoded %s != TD variant decoded.json encode %s" % (z, ports, sorted(got), sorted(tdv)))
        # SP mode: the same single bit (probe2 sp_ainv_z0 vs sp_base_z0 = same term)
    sp0 = json.load(open(os.path.join(pdir, "sp_base_z0", "tiles", "decoded.json")))
    spa = json.load(open(os.path.join(pdir, "sp_ainv_z0", "tiles", "decoded.json")))
    got = encode_case(sp0, ["PROPERTY(EMB32K0.CLKAMUX,INV)"]) - encode_case(sp0, [])
    if got != {PROBE_BITS[(0, "A")][:2]} or got != encode_case(spa, []) - encode_case(sp0, []):
        bad.append("SP mode z0 CLKAMUX INV: %s" % sorted(got))
    print("SP z0 A INV: bits %s" % sorted(got))


def main():
    try:
        t = run_cell(bram_cell())
    except SystemExit as e:
        bad.append("normal EG_PHY_BRAM32K refused: %s" % e)
        t = []
    inv = [x for x in t if re.search(r"CLK[AB]MUX,INV|ESCLK", x)]
    print("normal cell terms: %d, clock-inversion terms %s" % (len(t), inv))
    if not t or inv:
        bad.append("normal cell: %s" % sorted(t))
    for z in (0, 1):
        for k in ("CLKAMUX", "CLKBMUX"):
            try:
                t = run_cell(bram_cell(**{k: "INV"}), "EMB32K%d" % z)
            except SystemExit as e:
                bad.append("cell %s INV on EMB32K%d refused: %s" % (k, z, e))
                continue
            want = "PROPERTY(EMB32K%d.%s,INV)" % (z, k)
            if want not in t:
                bad.append("cell %s INV z%d: %s not in terms" % (k, z, want))
            print("cell %s INV z%d: %s %s" % (k, z, want, "in terms" if want in t else "MISSING"))
    refused(lambda: run_cell(bram_cell(ESCLK="INV")), "cell ESCLK INV")
    for term in ("PROPERTY(EMB0.ESCLK,INV)", "PROPERTY(EMB1.ESCLK,INV)", "PROPERTY(EMB32K0.ESCLK,INV)"):
        refused(lambda: B.refuse_emb32k_esclk(["PROPERTY(EMB32K0.MODE,DP16K)", term], "tile t"), "term " + term)
    ok = ["PROPERTY(EMB32K0.CLKAMUX,SIG)", "PROPERTY(EMB32K0.MODE,DP16K)", "PROPERTY(EMB32K1.CSAMUX,1)",
          "PROPERTY(EMB32K0.WEAMUX,INV)", "PROPERTY(EMB32K0.CLKAMUX,INV)", "PROPERTY(EMB32K1.CLKBMUX,INV)"]
    B.refuse_emb32k_esclk(ok, "tile t")
    case_encode()
    if DECODED and not os.path.exists(DECODED):
        bad.append("decoded.json %s given but absent" % DECODED)
    elif DECODED:
        d = json.load(open(DECODED))
        n = 0
        for tile, v in d.items():
            if v["type"] == "emb_32k":
                n += 1
                B.refuse_emb32k_esclk(v["terms"], "tile " + tile)
        print("own-flow output %s: %d emb_32k tiles pass" % (DECODED, n))
        if not n:
            bad.append("%s holds no emb_32k tile (not an own-flow run with BRAM32K)" % DECODED)
    else:
        print("no decoded.json given (argv[1] / EG4_EMB32K_DECODED): case 5 skipped")
    for b in bad:
        print("FAIL:", b)
    print("BITGEN_EMB32K_TEST %s" % ("FAIL" if bad else "PASS"))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
