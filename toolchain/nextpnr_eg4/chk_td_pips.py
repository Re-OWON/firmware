#!/usr/bin/env python3
"""TF-D13-CHIPDB: refuse a td_timing.txt whose pip classes do not match the chip database of the run.

The uarch looks pip timing classes up BY INDEX (td_timing.txt `P <idx> <name> ...`, eg4.cc td_load; the chipdb numbers them in
the order arch_gen.py / eg4_chipdb.py created them). timing/mk_uarch_timing.py writes the file from the chipdb's sidecar
META json (pip_class_idx), so a td_timing.txt made from another META, a stale copy, or an edited file would silently time
every pip with the wrong class. Checks (exit 1 + `TD_PIPS FAIL (...)`):
  1. the `P` lines are exactly indices 0..n-1, in index order (the pip order of the chipdb), each once;
  2. {name: idx} of the file == META pip_class_idx (same names, same indices, nothing missing or extra);
  3. with --log mk_uarch_timing.log: no `no timing for pip class` line (a class the timing library does not know would be
     timed 0 ps); 
  4. with --ref META2 (info only): whether the pip class table of META2 (e.g. the snapshot chipdb) is the same.
Binding of META to the chipdb .bin: chk_chipdb.py (fork chipdbs: bin-sha1 / meta-sha1 of chipdb.src).
Usage: chk_td_pips.py TD_TIMING.txt META.json [--log FILE] [--ref META2]       Last line: TD_PIPS OK (<n> pip classes) | FAIL (..)"""
import json
import sys


def fail(msg):
    print("TD_PIPS FAIL (%s)" % msg)
    sys.exit(1)


def main(argv):
    a = list(argv)
    opts = {}
    for k in ("--log", "--ref"):
        if k in a:
            i = a.index(k)
            opts[k] = a[i + 1]
            del a[i:i + 2]
    if len(a) != 2:
        print(__doc__.split("Usage:")[1].strip())
        fail("usage")
    td, meta_path = a
    idx_of = {}
    order = []
    for n, line in enumerate(open(td), 1):
        if not line.startswith("P "):
            continue
        t = line.split()
        try:
            idx, name = int(t[1]), t[2]
        except (IndexError, ValueError):
            fail("%s:%d unreadable P line" % (td, n))
        if name in idx_of:
            fail("%s:%d pip class %s twice" % (td, n, name))
        idx_of[name] = idx
        order.append(idx)
    if order != list(range(len(order))):
        fail("P lines of %s are not the indices 0..%d in order" % (td, len(order) - 1))
    meta = json.load(open(meta_path)).get("pip_class_idx")
    if not meta:
        fail("%s has no pip_class_idx" % meta_path)
    if idx_of != meta:
        diff = sorted(k for k in set(idx_of) | set(meta) if idx_of.get(k) != meta.get(k))
        fail("%d pip classes differ between %s and %s: %s" % (len(diff), td, meta_path,
             ", ".join("%s td=%s meta=%s" % (k, idx_of.get(k), meta.get(k)) for k in diff[:6])))
    if "--log" in opts:
        miss = [l.strip() for l in open(opts["--log"]) if l.startswith("no timing for pip class")]
        if miss:
            fail("%d classes without timing (0 ps): %s" % (len(miss), "; ".join(miss[:4])))
    if "--ref" in opts:
        ref = json.load(open(opts["--ref"])).get("pip_class_idx")
        print("pip class table == %s: %s" % (opts["--ref"], "yes" if ref == meta else "NO (%d vs %d classes)" % (len(ref or {}), len(meta))))
    print("TD_PIPS OK (%d pip classes, order = %s)" % (len(meta), meta_path))


if __name__ == "__main__":
    main(sys.argv[1:])
