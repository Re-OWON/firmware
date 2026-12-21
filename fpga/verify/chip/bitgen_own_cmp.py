#!/usr/bin/env python3
"""STOCK-CFG-OWN D7: bit equality of the own pad table / own header against a stored run (build host; main runs it).
  0. live run: toolchain/ext/live_stamp/lane2a_stamp.txt vs RUN_DIR stamp.txt (stamp line, DEVIATIONS tokens, bitgen
     options line of bitgen.log); MATCHED / UNMATCHED (+ every sibling run that matches equally: the live stamp does not
     name a seed).
  (a) control: the OLD bitgen (git archive OLD_REV hds307s/toolchain into a fresh mktemp dir) with the run's flow
     arguments (env = the "bitgen options" line of RUN_DIR/bitgen.log, params toolchain/data/hds307s_bitstream_params.json
     of OLD_REV, as fpga/verify/chip/flow_build.sh of OLD_REV called it) on RUN_DIR/routed.json must give the stored
     RUN_DIR/fpga.bin sha256.
  (b) own: RUN_DIR/pins.txt reduced to "net ball" -> fpga/verify/chip/pins_elec.py (own pad table, D4) -> pins.txt +
     pads.json; routed.json IOB / EG_PHY_PAD cell parameters IOTYPE / DRIVE / SLEWRATE / PULLMODE rewritten by BALL
     from that pin file (model: nextpnr copies the pin-file keys onto the cells; checked on the stored run first: the
     stored cells' keys == the stored pins.txt keys for every pad); toolchain/bitstream/hds307s_header.py (D6) params;
     today's bitgen with --pads (flow_build.sh lines "pins_elec" / "hds307s_header" / "eg4_bitgen") -> sha256 equal.
     On a mismatch: header fields (bitstream_params.json) + per-tile terms (bitgen decoded.json) + per-tile encoded bits
     (eg4_pack.encode, td503 db); a differing term on a tile whose bits differ is a FAIL unless it is a D3 term with a
     reason (fpga/hds307s/pins.py HYPOTHESIS H-slew18-clear / H-pad-pullup / H-srmode-noreg, D3_REASONS below).
  --reduced RUN_DIR2: the same for a reduced run (HDS_REDUCED=1 for pins_elec); without it: one UNPROVEN line.
Heavy steps (both bitgens, the routed.json rewrite) run under systemd-run --user --scope -p MemoryMax=4G.
Usage: bitgen_own_cmp.py RUN_DIR [--old-rev REV] [--reduced RUN_DIR] [--meta META.json] [--work DIR] [--dry]
       bitgen_own_cmp.py --selftest        (synthetic inputs, seconds, no bitgen run)
Last line: VERDICT bitgen_own_cmp PASS|FAIL <reason>"""
import ast
import hashlib
import json
import os
import re
import shlex
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "../../.."))          # hds307s/
REPO = os.path.dirname(ROOT)
sys.path.insert(0, os.path.join(ROOT, "fpga"))
sys.path.insert(0, os.path.join(ROOT, "toolchain/bitstream"))
from hds307s.pins import PIN_FILE_KEYS, pad_table  # noqa: E402
from eg4_chipfacts import TD_DB as DB_REL  # noqa: E402

LIVE_STAMP = os.path.join(ROOT, "toolchain/ext/live_stamp/lane2a_stamp.txt")


def fork_row(fork=None):
    """The row (header name -> value) of fpga/verify/chip/forks.tsv for the fork, default = the PNR_FORK default fork."""
    rows = [r.rstrip("\n").split("\t") for r in open(os.path.join(ROOT, "fpga/verify/chip/forks.tsv"))
            if r.strip() and not r.startswith("#")]
    rows = [dict(zip(rows[0], r)) for r in rows[1:]]
    return next(r for r in rows if (r["fork"] == fork if fork else r["default"] == "1"))


DEF_META = os.path.join(ROOT, "toolchain/ext/nextpnr-eg4/snap", fork_row()["dbn"], "eg4x20_meta.json")   # chip database of the default fork
SCOPE = ([] if os.environ.get("BITGEN_CMP_NO_SCOPE") == "1"   # gf.sh run already caps the job (MemoryMax)
         else ["systemd-run", "--user", "--scope", "-q", "-p", "MemoryMax=4G"])
PAD_CELLS = ("IOB", "EG_PHY_PAD")
# today's eg4_bitgen.py and the modules it imports (its "import" lines): the env knobs (b) passes on
BITGEN_SRC = ["toolchain/nextpnr_eg4/eg4_bitgen.py", "toolchain/nextpnr_eg4/chk_chipdb.py"] + [
    "toolchain/bitstream/%s.py" % m for m in ("eg4_bitwrite", "eg4_db", "eg4_pack", "eg4_chipfacts", "eg4_netlist")] + [
    "toolchain/nextpnr_eg4/eg4_drc.py"]
# D3 (fpga/hds307s/pins.py pad table comments): term key -> (pad condition on the IOL's own terms, reason)
D3_REASONS = {
    "SLEWRATE": (lambda io: io["MODE"] == "OUT" and io["IOTYPE"] == "LVCMOS18",
                 "pins.py OUT18 SLEWRATE UNSET, HYPOTHESIS H-slew18-clear (slew bits 00 on LVCMOS18)"),
    "PULLMODE": (lambda io: io["MODE"] in ("IN", "BI"),
                 "pins.py IN18/BI18 PULLUP, HYPOTHESIS H-pad-pullup (EXMC strobe idle level)"),
    "SRMODE": (lambda io: io["MODE"] == "OUT" and not io["REG"],
               "pins.py SRMODE_ASYNC, HYPOTHESIS H-srmode-noreg (no function without an IO register)"),
}
IO_REG_KEYS = ("DO_DFFMODE", "ODDRMODE", "IN_DFFMODE", "IDDRMODE", "TO_DFFMODE")
TERM_RE = re.compile(r"PROPERTY\(IOL(\d+)\.([A-Z_]+),([^)]*)\)$")


def sha(path):
    return hashlib.sha256(open(path, "rb").read()).hexdigest()


# ---------------------------------------------------------------- 0. live run
def stamp_fields(lines):
    """(stamp line, DEVIATIONS dict, bitgen options dict or None) from stamp lines."""
    st, dev, opts = None, {}, None
    for line in lines:
        if line.startswith("stamp "):
            st = line.strip()
        elif line.startswith("DEVIATIONS:"):
            dev = dict(t.split("=", 1) if "=" in t else (t, "") for t in line.split()[1:])
        elif line.startswith("bitgen options "):
            opts = ast.literal_eval(line[len("bitgen options "):].strip())
    return st, dev, opts


def run_fields(run):
    st, dev, _ = stamp_fields(open(os.path.join(run, "stamp.txt")).read().split("\n"))
    _, _, opts = stamp_fields(open(os.path.join(run, "bitgen.log")).read().split("\n")[:3])
    return st, dev, opts


def live_match(live, run):
    """-> (ok, reason) of one run against the live stamp fields."""
    lst, ldev, lopts = live
    rst, rdev, ropts = run
    if lst is None or lst != rst:
        return False, "stamp line differs"
    bad = ["%s=%s (live %s)" % (k, rdev.get(k, "<none>"), v) for k, v in ldev.items() if rdev.get(k) != v]
    if bad:
        return False, "DEVIATIONS differ: " + " ".join(bad)
    if lopts is not None and lopts != ropts:
        return False, "bitgen options differ"
    extra = " ".join("%s=%s" % (k, v) for k, v in sorted(rdev.items()) if k not in ldev)
    return True, "stamp line equal, all %d live DEVIATIONS tokens equal%s, bitgen options %s" % (
        len(ldev), ("; run-only tokens: " + extra) if extra else "", "equal" if lopts is not None else "not in live stamp")


def live_report(run):
    live = stamp_fields(open(LIVE_STAMP).read().split("\n"))
    ok, why = live_match(live, run_fields(run))
    sib = []
    par = os.path.dirname(os.path.abspath(run))
    for d in sorted(os.listdir(par)):
        p = os.path.join(par, d)
        if os.path.abspath(p) != os.path.abspath(run) and os.path.isfile(os.path.join(p, "stamp.txt")) \
                and os.path.isfile(os.path.join(p, "bitgen.log")):
            try:
                if live_match(live, run_fields(p))[0]:
                    sib.append(d)
            except (OSError, ValueError, SyntaxError):
                pass
    print("live run: %s %s: %s" % ("MATCHED" if ok else "UNMATCHED", run, why))
    print("live run: siblings matching equally (live stamp names no seed): %s" % (" ".join(sib) or "none"))
    return ok


# ---------------------------------------------------------------- (b) pin file + routed.json rewrite
def pin_lines(path):
    """ball -> (net, {key: value}) of a pin file."""
    out = {}
    for line in open(path).read().split("\n"):
        f = line.split()
        if len(f) >= 2:
            out[f[1].upper()] = (f[0], dict(x.split("=", 1) for x in f[2:]))
    return out


def strip_pins(src, dst):
    """RUN_DIR/pins.txt -> 'net ball' lines of the pad-table nets (pins_elec.py input; probe lines dropped, pins_elec
    re-adds them under HDS_REDUCED=1)."""
    table = pad_table()
    lines = [" ".join(line.split()[:2]) for line in open(src).read().split("\n")
             if len(line.split()) >= 2 and line.split()[0] in table]
    open(dst, "w").write("\n".join(lines) + "\n")
    return len(lines)


def pad_cells(routed):
    for m in routed["modules"].values():
        for name, c in m.get("cells", {}).items():
            if c["type"] in PAD_CELLS:
                yield name, c


def model_check(routed, pins):
    """the stored run: every pad cell's pin-file keys == its ball's pin-file line keys (the rewrite model). -> bad list"""
    bad, n = [], 0
    for name, c in pad_cells(routed):
        n += 1
        p = c["parameters"]
        have = {k: p[k] for k in PIN_FILE_KEYS if k in p}
        want = pins.get(p.get("BALL", "").upper(), (None, None))[1]
        if have != want:
            bad.append("%s ball %s: cell %s, pin file %s" % (name, p.get("BALL"), have, want))
    return n, bad


def rewrite(routed, pins):
    """pad cell PIN_FILE_KEYS := the new pin file line of its BALL (keys the line lacks are removed). -> changed count"""
    changed = 0
    for name, c in pad_cells(routed):
        p = c["parameters"]
        ball = p.get("BALL", "").upper()
        if ball not in pins:
            raise SystemExit("bitgen_own_cmp: pad cell %s ball %r not in the new pin file" % (name, ball))
        new = dict((k, v) for k, v in p.items() if k not in PIN_FILE_KEYS)
        new.update(pins[ball][1])
        changed += new != p
        c["parameters"] = new
    return changed


def rewrite_main(argv):
    routed_f, old_pins_f, new_pins_f, out_f = argv
    routed = json.load(open(routed_f))
    n, bad = model_check(routed, pin_lines(old_pins_f))
    print("rewrite model check on the stored run: %d pad cells, %d with keys != stored pins.txt" % (n, len(bad)))
    for b in bad[:10]:
        print("  MODEL " + b)
    if bad or not n:
        raise SystemExit("bitgen_own_cmp: rewrite model not shown on the stored run")
    ch = rewrite(routed, pin_lines(new_pins_f))
    json.dump(routed, open(out_f, "w"))
    print("rewrite: %d of %d pad cells changed -> %s" % (ch, n, out_f))


# ---------------------------------------------------------------- compare
def iol_state(terms, n):
    io = {"MODE": None, "IOTYPE": None, "REG": False}
    for t in terms:
        m = TERM_RE.match(t)
        if m and int(m.group(1)) == n:
            if m.group(2) in ("MODE", "IOTYPE"):
                io[m.group(2)] = m.group(3)
            io["REG"] |= m.group(2) in IO_REG_KEYS
    return io


def d3_reason(term, new_terms):
    m = TERM_RE.match(term)
    if not m or m.group(2) not in D3_REASONS:
        return None
    cond, why = D3_REASONS[m.group(2)]
    return why if cond(iol_state(new_terms, int(m.group(1)))) else None


def compare(dec_a, dec_b, par_a, par_b, db, ballmap=None):
    """-> (fail list, allowed list, info list); decoded = bitgen decoded.json dicts, par = bitstream_params.json dicts."""
    import eg4_pack
    fail, allowed, info = [], [], []
    ha, hb = dict(par_a.get("header", [])), dict(par_b.get("header", []))
    for k in sorted(set(ha) | set(hb)):
        if ha.get(k) != hb.get(k):
            fail.append("header field %s: %s -> %s" % (k, ha.get(k), hb.get(k)))
    for k in ("lead_ff", "tail", "mem_blocks"):
        if par_a.get(k) != par_b.get(k):
            fail.append("params %s differs" % k)
    for tile in sorted(set(dec_a) | set(dec_b)):
        ta = set(dec_a.get(tile, {}).get("terms", ()))
        tb = set(dec_b.get(tile, {}).get("terms", ()))
        if ta == tb:
            continue
        ent = dec_a.get(tile) or dec_b.get(tile)
        bits = [eg4_pack.encode(db, {tile: dict(ent, terms=sorted(t))})[0] for t in (ta, tb)]
        diff = sorted(("-" + t) for t in ta - tb) + sorted(("+" + t) for t in tb - ta)
        if bits[0] == bits[1]:
            info.append("tile %s: terms differ, encoded bits equal (no byte effect): %s" % (tile, " ".join(diff)))
            continue
        nb = len(bits[0] ^ bits[1])
        for d in diff:
            m = TERM_RE.match(d[1:])
            lab = ""
            if ballmap and m:
                lab = " ball %s" % ballmap.get((tile, int(m.group(1))), "?")
            why = d3_reason(d[1:], tb)
            (allowed if why else fail).append("tile %s (%s, %d bits)%s term %s%s" % (
                tile, ent.get("type"), nb, lab, d, (": D3 " + why) if why else ": not a D3 term"))
    return fail, allowed, info


def ballmap_of(meta_f, routed):
    """(td_tile, site) -> ball via meta["iob"][bel] (eg4_bitgen.py IOB branch) and the routed cells' BALL (label only)."""
    try:
        iob = json.load(open(meta_f))["iob"]
    except (OSError, KeyError, ValueError):
        return {}
    out = {}
    for _, c in pad_cells(routed):
        io = iob.get(c.get("attributes", {}).get("NEXTPNR_BEL", ""))
        if io:
            out[(io["td_tile"], io["site"])] = c["parameters"].get("BALL")
    return out


# ---------------------------------------------------------------- driver
def shell(cmd, cwd=None, env=None):
    s = " ".join(shlex.quote(x) for x in cmd)
    if env:
        s = "env " + " ".join("%s=%s" % (k, shlex.quote(v)) for k, v in sorted(env.items())) + " " + s
    return ("cd %s && " % shlex.quote(cwd) if cwd else "") + s


def run_cmd(cmd, dry, cwd=None, env=None, log=None):
    print("$ " + shell(cmd, cwd, env) + (" > %s" % log if log else ""))
    if dry:
        return
    e = {k: v for k, v in os.environ.items() if not k.startswith("EG4_")}
    e.update(env or {})
    r = subprocess.run(cmd, cwd=cwd, env=e, stdout=open(log, "w") if log else None)
    if r.returncode:
        if log:
            print(open(log).read()[-2000:])
        raise SystemExit("bitgen_own_cmp: step failed (rc %d)" % r.returncode)


def one_run(run, a, reduced):
    """(a) + (b) + compare for one run dir. -> (ok, reason)"""
    run = os.path.abspath(run)
    tag = "reduced" if reduced else "full"
    w = os.path.join(a.work, tag)
    wa, wb = os.path.join(w, "a"), os.path.join(w, "b")
    stored = sha(os.path.join(run, "fpga.bin"))
    print("[%s] run %s stored fpga.bin sha256 %s" % (tag, run, stored))
    opts = run_fields(run)[2]
    if opts is None:
        return False, "%s: no 'bitgen options' line in %s/bitgen.log" % (tag, run)
    if not a.dry:
        os.makedirs(wa)
        os.makedirs(wb)
    old = os.path.join(a.old_tree, "hds307s")
    # (a) control: OLD_REV flow_build.sh line "EG4_REF_IO=... eg4_bitgen.py routed META DB params preload W"
    run_cmd(SCOPE + ["python3", "toolchain/nextpnr_eg4/eg4_bitgen.py", os.path.join(run, "routed.json"), a.meta, DB_REL,
                     "toolchain/data/hds307s_bitstream_params.json", "toolchain/data/eg4_preload.json", wa],
            a.dry, cwd=old, env=dict(opts), log=os.path.join(wa, "bitgen.log"))
    # (b) own: today's flow_build.sh (pins_elec, hds307s_header, eg4_bitgen --pads); knobs today's bitgen no longer reads
    # are dropped from the env (reported)
    src = "".join(open(os.path.join(ROOT, f)).read() for f in BITGEN_SRC)
    env_b = {k: v for k, v in opts.items() if k in src}
    print("[%s] (b) env: run's bitgen options minus knobs today's bitgen (+ its imports) never reads: dropped %s" % (
        tag, " ".join(sorted(set(opts) - set(env_b))) or "none"))
    pins_b = os.path.join(wb, "pins.txt")
    print("$ strip %s/pins.txt to 'net ball' -> %s" % (run, pins_b))
    if not a.dry:
        print("  %d pad-table lines" % strip_pins(os.path.join(run, "pins.txt"), pins_b))
    run_cmd(["python3", "fpga/verify/chip/pins_elec.py", pins_b, os.path.join(wb, "pads.json")], a.dry, cwd=ROOT,
            env={"HDS_REDUCED": "1"} if reduced else None)
    run_cmd(["python3", "toolchain/bitstream/hds307s_header.py", os.path.join(wb, "params_own.json")], a.dry, cwd=ROOT)
    run_cmd(SCOPE + ["python3", os.path.abspath(__file__), "--rewrite", os.path.join(run, "routed.json"),
                     os.path.join(run, "pins.txt"), pins_b, os.path.join(wb, "routed.json")], a.dry, cwd=ROOT)
    run_cmd(SCOPE + ["python3", "toolchain/nextpnr_eg4/eg4_bitgen.py", os.path.join(wb, "routed.json"), a.meta, DB_REL,
                     os.path.join(wb, "params_own.json"), "toolchain/data/eg4_preload.json", wb,
                     "--pads", os.path.join(wb, "pads.json")], a.dry, cwd=ROOT, env=env_b, log=os.path.join(wb, "bitgen.log"))
    if a.dry:
        print("[%s] then: sha256 a/fpga.bin == stored (control), b/fpga.bin == stored; on a mismatch header fields + "
              "per-tile terms/bits of a/ vs b/ decoded.json" % tag)
        return True, "dry"
    sa, sb = sha(os.path.join(wa, "fpga.bin")), sha(os.path.join(wb, "fpga.bin"))
    print("[%s] (a) control sha256 %s %s" % (tag, sa, "== stored" if sa == stored else "!= stored"))
    print("[%s] (b) own     sha256 %s %s" % (tag, sb, "== stored" if sb == stored else "!= stored"))
    if sa != stored:
        return False, "%s: control (a) does not reproduce the stored fpga.bin" % tag
    if sb == stored:
        return True, "%s: (a) and (b) == stored sha256 %s" % (tag, stored[:16])
    import anlogic_bitstream
    import eg4_db
    ld = lambda d, f: json.load(open(os.path.join(d, f)))  # noqa: E731
    routed = json.load(open(os.path.join(wb, "routed.json")))
    fail, allowed, info = compare(ld(wa, "decoded.json"), ld(wb, "decoded.json"), ld(wa, "bitstream_params.json"),
                                  ld(wb, "bitstream_params.json"), eg4_db.Database(os.path.join(ROOT, DB_REL)),
                                  ballmap_of(a.meta, routed))
    fa, fb = open(os.path.join(wa, "fpga.bin"), "rb").read(), open(os.path.join(wb, "fpga.bin"), "rb").read()
    nbyte, _first = anlogic_bitstream.byte_diff(fa, fb)
    frames_eq = open(os.path.join(wa, "frames.bin"), "rb").read() == open(os.path.join(wb, "frames.bin"), "rb").read()
    print("[%s] fpga.bin: %d differing bytes; frames.bin %s" % (tag, nbyte, "equal" if frames_eq else "differs"))
    for x in info:
        print("  INFO " + x)
    for x in allowed:
        print("  ALLOWED " + x)
    for x in fail:
        print("  DIFF " + x)
    if not frames_eq and not fail and not allowed:
        fail.append("frames.bin differs, no tile's encoded bits differ (unattributed)")
    if frames_eq and nbyte and not fail:
        fail.append("fpga.bin differs outside frames / header fields (bram or layout, unattributed)")
    if fail:
        return False, "%s: %d differences not D3 terms (first: %s)" % (tag, len(fail), fail[0])
    return True, "%s: sha differs only by %d D3-listed terms (reasons above)" % (tag, len(allowed))


def main():
    argv = sys.argv[1:]
    if argv[:1] == ["--rewrite"]:
        return rewrite_main(argv[1:])
    if argv[:1] == ["--selftest"]:
        return selftest()
    import argparse
    p = argparse.ArgumentParser(usage=__doc__)
    p.add_argument("run")
    p.add_argument("--old-rev", default="bed4779bb")
    p.add_argument("--old-tar", help="tar of `git archive OLD_REV hds307s/toolchain` made where git exists (gf mirror has no .git)")
    p.add_argument("--reduced")
    p.add_argument("--meta", default=DEF_META)
    p.add_argument("--work")
    p.add_argument("--dry", action="store_true")
    a = p.parse_args(argv)
    ok_live = live_report(a.run)
    a.work = os.path.abspath(a.work) if a.work else None   # relative --work broke step (a) on gf 12-12 (its cwd = old tree)
    a.work = a.work or ("<mktemp -d>" if a.dry else tempfile.mkdtemp(prefix="bitgen_own_cmp_"))
    a.old_tree = os.path.join(a.work, "old")
    print("work dir %s; old tree %s (= git archive %s hds307s/toolchain)" % (a.work, a.old_tree, a.old_rev))
    if not a.dry and not os.path.isfile(a.meta):
        raise SystemExit("bitgen_own_cmp: chipdb meta %s missing (--meta)" % a.meta)
    print("$ mkdir -p %s && git -C %s archive %s hds307s/toolchain | tar -x -C %s" % (a.old_tree, REPO, a.old_rev, a.old_tree))
    ext = os.path.join(a.old_tree, "hds307s/toolchain/ext")
    links = [(os.path.realpath(os.path.join(ROOT, "toolchain/ext", x)), os.path.join(ext, x)) for x in ("td503", "stock307")]
    for s, d in links:
        print("$ ln -sfn %s %s" % (s, d))
    if not a.dry:
        os.makedirs(a.old_tree)
        if a.old_tar:
            subprocess.run(["tar", "-x", "-f", a.old_tar, "-C", a.old_tree], check=True)
        else:
            arc = subprocess.run(["git", "-C", REPO, "archive", a.old_rev, "hds307s/toolchain"], stdout=subprocess.PIPE, check=True)
            subprocess.run(["tar", "-x", "-C", a.old_tree], input=arc.stdout, check=True)
        os.makedirs(ext, exist_ok=True)
        for s, d in links:
            if os.path.lexists(d):
                os.remove(d)
            os.symlink(s, d)
    res = [one_run(a.run, a, False)]
    if a.reduced:
        res.append(one_run(a.reduced, a, True))
    else:
        print("reduced image: UNPROVEN (no reduced run's routed.json given / local; --reduced RUN_DIR)")
    for ok, why in res:
        print("result: %s %s" % ("PASS" if ok else "FAIL", why))
    if a.dry:
        print("VERDICT bitgen_own_cmp %s dry: commands printed, live run %s" % ("PASS" if ok_live else "FAIL",
                                                                              "MATCHED" if ok_live else "UNMATCHED"))
        return
    good = ok_live and all(ok for ok, _ in res)
    print("VERDICT bitgen_own_cmp %s live %s; %s%s" % ("PASS" if good else "FAIL", "MATCHED" if ok_live else "UNMATCHED",
                                                     "; ".join(w for _, w in res), "" if a.reduced else "; reduced UNPROVEN"))


# ---------------------------------------------------------------- selftest
def selftest():
    """Synthetic inputs, real td503 db encode. Pad terms modelled on the recorded fpga/build/pnr/runs/s7pnr_s1/
    decoded.json (tile iol4_l_x0y29: IOL2 MODE IN LVCMOS18, IOL3 MODE OUT LVCMOS18 DRIVE 4 PULLMODE NONE) and its
    routed.json IOB cell form (params BALL / MODE / pin-file keys, attribute NEXTPNR_BEL)."""
    import eg4_db
    res = []

    def chk(name, cond):
        res.append(bool(cond))
        print("selftest %-58s %s" % (name, "ok" if cond else "WRONG"))

    # live-stamp match (forms of toolchain/ext/live_stamp/lane2a_stamp.txt and s7pnr_s1 stamp.txt / bitgen.log)
    st = "stamp binary 1983cac38493 mtime=2026-11-25T18:42 chipdb 62406a99838c src=d99515a18eab"
    live = stamp_fields([st, "DEVIATIONS: fork=fd34o abc9=1", "bitgen options {'EG4_ABC9': '1'}"])
    chk("live: equal stamp, run-only tokens -> MATCHED",
        live_match(live, (st, {"fork": "fd34o", "abc9": "1", "build": "042d"}, {"EG4_ABC9": "1"}))[0])
    chk("live: differing DEVIATIONS token -> UNMATCHED",
        not live_match(live, (st, {"fork": "fd34n", "abc9": "1"}, {"EG4_ABC9": "1"}))[0])
    chk("live: differing stamp line -> UNMATCHED",
        not live_match(live, (st + "x", {"fork": "fd34o", "abc9": "1"}, {"EG4_ABC9": "1"}))[0])
    # rewrite model + rewrite
    routed = {"modules": {"top": {"cells": {
        "i0": {"type": "IOB", "parameters": {"IOTYPE": "LVCMOS18", "BALL": "D16", "MODE": "IN"}, "attributes": {}},
        "p0": {"type": "EG_PHY_PAD", "parameters": {"PULLMODE": "NONE", "SLEWRATE": "FAST", "DRIVE": "8",
                                                   "IOTYPE": "LVCMOS33", "BALL": "B6", "SRMODE": "ASYNC", "MODE": "OUT"},
               "attributes": {}}}}}}
    old_pins = {"D16": ("exmc_nwe", {"IOTYPE": "LVCMOS18"}),
                "B6": ("dac_d9", {"IOTYPE": "LVCMOS33", "DRIVE": "8", "SLEWRATE": "FAST", "PULLMODE": "NONE"})}
    chk("model check: stored cells == stored pin file -> 0 bad", model_check(routed, old_pins) == (2, []))
    chk("model check: one key off -> 1 bad",
        len(model_check(routed, dict(old_pins, D16=("exmc_nwe", {"IOTYPE": "LVCMOS33"})))[1]) == 1)
    tab = pad_table()
    new_pins = {"D16": ("exmc_nwe", {k: tab["exmc_nwe"][k] for k in PIN_FILE_KEYS if tab["exmc_nwe"][k] != "-"}),
                "B6": ("dac_d9", {k: tab["dac_d9"][k] for k in PIN_FILE_KEYS if tab["dac_d9"][k] != "-"})}
    rewrite(routed, new_pins)
    c = routed["modules"]["top"]["cells"]
    chk("rewrite: IN pad gets PULLUP, keeps BALL/MODE",
        c["i0"]["parameters"] == {"IOTYPE": "LVCMOS18", "PULLMODE": "PULLUP", "BALL": "D16", "MODE": "IN"})
    chk("rewrite: PAD cell keeps SRMODE / non-pin keys", c["p0"]["parameters"]["SRMODE"] == "ASYNC")
    # compare on a real db tile
    db = eg4_db.Database(os.path.join(ROOT, DB_REL))
    tile = "iol4_l_x0y29"
    if tile not in db.tiles:
        chk("db has tile %s" % tile, False)
        return verdict(res)
    base = ["PROPERTY(IOL2.IOTYPE,LVCMOS18)", "PROPERTY(IOL2.MODE,IN)", "PROPERTY(IOL3.DRIVE,4)",
            "PROPERTY(IOL3.IOTYPE,LVCMOS18)", "PROPERTY(IOL3.MODE,OUT)", "PROPERTY(IOL3.PULLMODE,NONE)"]
    ent = {"type": db.tiles[tile]["type"], "x": db.tiles[tile]["x"], "y": db.tiles[tile]["y"]}
    par = {"header": [["idcode", "00014c35"], ["cfg2", "d4b04bb1"]], "lead_ff": 1, "tail": [], "mem_blocks": []}
    dec = lambda t: {tile: dict(ent, terms=sorted(t))}  # noqa: E731
    f, al, inf = compare(dec(base), dec(base), par, par, db)
    chk("equal inputs -> no diff", not f and not al and not inf)
    # listed D3 term: IN pad PULLMODE NONE -> PULLUP (pins.py IN18, H-pad-pullup)
    f, al, inf = compare(dec(base + ["PROPERTY(IOL2.PULLMODE,NONE)"]), dec(base + ["PROPERTY(IOL2.PULLMODE,PULLUP)"]),
                         par, par, db)
    chk("D3 term (IN PULLMODE) -> allowed / no-bit info, no FAIL", not f and (al or inf))
    print("   allowed %s info %s" % (al, inf))
    # listed D3 term with bits: SRMODE ASYNC on the OUT pad without IO register (H-srmode-noreg)
    f, al, inf = compare(dec(base), dec(base + ["PROPERTY(IOL3.SRMODE,ASYNC)"]), par, par, db)
    chk("D3 term (OUT SRMODE, no IO reg) -> allowed, no FAIL", not f and len(al) == 1)
    # injected non-D3 term: DRIVE 4 -> 8 on IOL3
    f, al, inf = compare(dec(base), dec([t for t in base if "IOL3.DRIVE" not in t] + ["PROPERTY(IOL3.DRIVE,8)"]),
                         par, par, db)
    chk("injected non-D3 term (DRIVE 4->8) -> FAIL", bool(f) and all("not a D3 term" in x for x in f))
    print("   fail %s" % f)
    # D3 key on a pad outside its group: SLEWRATE on the LVCMOS18 IN pad is not H-slew18-clear (OUT only)
    f, al, inf = compare(dec(base), dec(base + ["PROPERTY(IOL3.SLEWRATE,FAST)", "PROPERTY(IOL2.SRMODE,ASYNC)"]),
                         par, par, db)
    chk("SLEWRATE on OUT18 allowed, SRMODE on IN pad -> FAIL", any("IOL3.SLEWRATE" in x for x in al)
        and any("IOL2.SRMODE" in x for x in f))
    # header field
    f, al, inf = compare(dec(base), dec(base), par, dict(par, header=[["idcode", "00014c35"], ["cfg2", "d4b04bb0"]]), db)
    chk("header field cfg2 differs -> FAIL", f == ["header field cfg2: d4b04bb1 -> d4b04bb0"])
    return verdict(res)


def verdict(res):
    print("VERDICT bitgen_own_cmp %s selftest %d/%d" % ("PASS" if all(res) else "FAIL", sum(res), len(res)))


if __name__ == "__main__":
    main()
