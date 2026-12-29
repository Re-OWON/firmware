#!/usr/bin/env python3
"""Fail loudly if a chip database is not the one its generator made. A database without this check can lack e.g. the
IO-clock feed pips and silently gives IO-register clocks without enable bits.
Fork chipdbs (fork_build.sh REF TAG on a ref that generates its own chipdb: snap/db-fkTAG/): the sidecar
`chipdb.src` next to META holds one `fork-chipdb ...` line (bin-sha1=, meta-sha1=, bba-sha1=, pin-sha1=); there the check is
that line: chipdb-eg4x20.bin and META must hash to the
recorded values and bba-sha1 must equal the pin the fork was configured with (HIMBAECHEL_EG4_CHIPDB_SHA1).
A database without chipdb.src comes from the frozen generator before the fork had one: its META must carry FROZEN_GENERATOR.
Usage: chk_chipdb.py META.json      (env EG4_CHIPDB_STALE_OK=1: warn only)"""
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
FROZEN_GENERATOR = "9d586f6826c5371482b1da17b2834dcc2db5013c"      # its sha1, the "generator" of META


def fork_line(meta_path):
    """The `fork-chipdb` line of chipdb.src beside META as a dict, or None (a database of the frozen generator)."""
    src = os.path.join(os.path.dirname(os.path.abspath(meta_path)), "chipdb.src")
    try:
        for line in open(src):
            if line.startswith("fork-chipdb "):
                return dict(t.split("=", 1) for t in line.split()[1:] if "=" in t)
    except OSError:
        pass
    return None


def check_fork(meta_path, f):
    import hashlib
    d = os.path.dirname(os.path.abspath(meta_path))

    def sha1(p):
        return hashlib.sha1(open(p, "rb").read()).hexdigest()
    bad = []
    for key, path in (("bin-sha1", os.path.join(d, "chipdb-eg4x20.bin")), ("meta-sha1", meta_path)):
        try:
            if sha1(path) != f.get(key):
                bad.append("%s of %s differs from chipdb.src" % (key, os.path.basename(path)))
        except OSError as e:
            bad.append(str(e))
    if not f.get("bba-sha1") or f.get("bba-sha1") != f.get("pin-sha1"):
        bad.append("bba-sha1 %s != pin-sha1 %s" % (f.get("bba-sha1"), f.get("pin-sha1")))
    if bad:
        raise SystemExit("ERROR: fork chip database %s: %s" % (d, "; ".join(bad)))
    return True


def check(meta_path, meta=None):
    f = fork_line(meta_path)
    if f is not None:
        return check_fork(meta_path, f)
    meta = meta if meta is not None else json.load(open(meta_path))
    got = meta.get("generator")
    if got == FROZEN_GENERATOR:
        return True
    msg = ("chip database %s is stale: made by generator %s, wanted %s -> rebuild it" % (meta_path, got or "(no stamp)", FROZEN_GENERATOR[:12]))
    if os.environ.get("EG4_CHIPDB_STALE_OK") == "1":
        print("WARNING: " + msg, file=sys.stderr)
        return True
    raise SystemExit("ERROR: " + msg)


if __name__ == "__main__":
    check(sys.argv[1])
    print("chipdb %s: %s" % (sys.argv[1], "fork chipdb.src hashes match" if fork_line(sys.argv[1]) else "generator stamp current"))
