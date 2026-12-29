#!/usr/bin/env python3
"""Version stamps for nextpnr binaries and chip databases.

  eg4_stamp.py [--out FILE]                  print one line "stamp binary <id> chipdb <id>" for the binary / chipdb a
                                             flow uses (env NPNR, EG4_CHIPDB, EG4_META as old-tree nextpnr_eg4/eg4_flow.sh (removed 12-15, git history); HDS flow: DB,
                                             META); --out also writes it to FILE
  eg4_stamp.py record binary|chipdb FILE     after a build: register FILE's md5 with its source hash and build time in
                                             toolchain/ext/nextpnr-eg4/stamps.tsv (+ FILE.stamp next to it)

An id is the first 12 hex digits of the file's md5 (stays valid when the file is copied to a run dir); if the
md5 is registered, the source hash and build time are appended (src=<fork version of the binary (fork:<git describe of the fork ref>) / sha1 of eg4_chipdb.py>,
built=<time>), else the file's mtime (mtime=...). The chipdb id also carries the generator stamp of its META json
(chk_chipdb.py). The line never contains the words the regression scripts grep for (RESULT, error, nextpnr:)."""
import hashlib
import json
import os
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
REG = os.path.join(REPO, "toolchain", "ext", "nextpnr-eg4", "stamps.tsv")
N = "toolchain/ext/nextpnr-eg4"


def md5(path):
    h = hashlib.md5()
    with open(path, "rb") as f:
        for b in iter(lambda: f.read(1 << 22), b""):
            h.update(b)
    return h.hexdigest()


def fork_version(binary):
    """the nextpnr fork version of a fork build (fork_build.sh: -DCURRENT_GIT_VERSION = git describe of the fork ref, kept in
    the CMakeCache of the build dir beside the binary), None for a binary built another way."""
    try:
        for line in open(os.path.join(os.path.dirname(os.path.abspath(binary)), "CMakeCache.txt")):
            if line.startswith("CURRENT_GIT_VERSION:"):
                return line.split("=", 1)[1].strip() or None
    except OSError:
        pass
    return None


def src_hash(kind, path=None):
    """binary: "fork:<version>" of a fork_build.sh build (uarch + core are commits of the nextpnr fork, TF-D17), "unknown"
    for a binary built another way; chipdb: sha1 over eg4_chipdb.py (uncommitted edits count)."""
    if kind == "binary":
        v = fork_version(path)
        return "fork:" + v if v else "unknown"
    return hashlib.sha1(b"eg4_chipdb.py\0" + open(os.path.join(HERE, "eg4_chipdb.py"), "rb").read()).hexdigest()[:12]


def registry():
    r = {}
    try:
        for line in open(REG):
            p = line.rstrip("\n").split("\t")
            if len(p) >= 4:
                r[p[0]] = p      # md5, kind, src, built, path
    except OSError:
        pass
    return r


def ident(path, reg):
    if not path or not os.path.exists(path):
        return "%s(missing)" % (path or "?")
    m = md5(path)
    e = reg.get(m)
    if e:
        return "%s src=%s built=%s" % (m[:12], e[2], e[3])
    return "%s mtime=%s" % (m[:12], time.strftime("%Y-%m-%dT%H:%M", time.localtime(os.path.getmtime(path))))


def main():
    a = sys.argv[1:]
    if a[:1] == ["record"]:
        kind, path = a[1], a[2]
        m = md5(path)
        built = time.strftime("%Y-%m-%dT%H:%M:%S", time.localtime(os.path.getmtime(path)))
        row = [m, kind, src_hash(kind, path), built, os.path.relpath(os.path.abspath(path), REPO)]
        os.makedirs(os.path.dirname(REG), exist_ok=True)
        with open(REG, "a") as f:
            f.write("\t".join(row) + "\n")
        with open(path + ".stamp", "w") as f:
            f.write("\t".join(row) + "\n")
        print("stamp recorded: %s %s src=%s built=%s" % (kind, m[:12], row[2], built))
        return
    out = None
    if a[:1] == ["--out"]:
        out = a[1]
    env = os.environ
    npnr = env.get("NPNR") or os.path.join(N, "build/nextpnr-himbaechel")
    db = env.get("EG4_CHIPDB") or env.get("DB") or os.path.join(N, "db/chipdb-eg4x20.bin")
    meta = env.get("EG4_META") or env.get("META") or os.path.join(N, "db/eg4x20_meta.json")
    reg = registry()
    gen = "?"
    try:
        gen = (json.load(open(meta)).get("generator") or "none")[:12]
    except (OSError, ValueError):
        pass
    line = "stamp binary %s chipdb %s gen=%s" % (ident(npnr, reg), ident(db, reg), gen)
    print(line)
    if out:
        with open(out, "w") as f:
            f.write(line + "\n")


if __name__ == "__main__":
    main()
