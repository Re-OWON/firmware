#!/usr/bin/env python3
"""Content-addressed cache of the seed-independent synthesis step (fpga/verify/chip/flow_build.sh SYNTH_CACHE=DIR).

The yosys + eg4_legalize result of a netlist is the same for every seed (checked on one design: 24 seeds, synth0.json /
synth.json identical once the run directory name is masked). The cache stores it once per KEY with the run directory
replaced by a token and restores it byte-identical to what a fresh run in the new directory would write.

  synth_cache.py key W YOSYS YCMD FILE...      print the key (sha256, 32 hex)
  synth_cache.py restore ENTRY W               copy ENTRY/* into W, token -> W   (exit 1: incomplete entry)
  synth_cache.py store ENTRY W                 W/{synth0.json,synth.json,stat.txt,yosys.log,legalize.log,ff_init.log} -> ENTRY
  synth_cache.py prune CACHE KEEP              drop the oldest entries (mtime) beyond KEEP, skipping locked ones

KEY = sha256 of: this script; the yosys -p command (W masked); every FILE (netlist.v after tristate_flat /
open_unused, synth.ys, eg4_legalize.py, the mapping files of the yosys fork, ...) by content; every path token in YCMD and in the
FILEs that is an existing file (techmap / memory_libmap / abc -exe ... inputs) by content; the yosys binary (resolved
path = nix store hash + content) and `yosys -V`; the python interpreter (legalize writes the json). Any change of
netlist, synth script, mapping files, yosys / abc version or flow options (they all end up in synth.ys or the
netlist) misses.
"""
import fcntl, glob, hashlib, os, re, shutil, subprocess, sys, time

TOK = b"@SYNTHCACHE_W@"
FILES = ["synth0.json", "synth.json", "stat.txt", "yosys.log", "legalize.log", "ff_init.log"]
NEEDED = ["synth0.json", "synth.json", "stat.txt", "yosys.log"]


def fsha(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()


def key(w, yosys, ycmd, files):
    h = hashlib.sha256()
    add = lambda *a: [h.update(str(x).encode() + b"\0") for x in a]
    add("v1", fsha(__file__))
    wm = ycmd.replace(w.rstrip("/") + "/", TOK.decode() + "/")
    add("ycmd", wm)
    yb = shutil.which(yosys) or yosys
    yr = os.path.realpath(yb)
    add("yosys", yr, fsha(yr), subprocess.run([yb, "-V"], capture_output=True, text=True).stdout.strip())
    add("python", os.path.realpath(sys.executable), sys.version)
    seen = set()
    texts = [wm]
    for f in files:
        add("file", os.path.basename(f), fsha(f))
        if os.path.getsize(f) < 1 << 20:   # scan small files (scripts) for referenced files; not the netlist
            texts.append(open(f, errors="replace").read())
    for t in texts:
        for m in re.findall(r"[A-Za-z0-9_./+@-]+", t):
            if m in seen or TOK.decode() in m or "/" not in m:
                continue
            seen.add(m)
            if os.path.isfile(m):
                add("ref", m, fsha(m))
    return h.hexdigest()[:32]


def restore(e, w):
    if not os.path.isfile(os.path.join(e, "done")) or not all(os.path.isfile(os.path.join(e, f)) for f in NEEDED):
        return 1
    wb = w.rstrip("/").encode() + b"/"
    for f in FILES:
        s = os.path.join(e, f)
        if not os.path.isfile(s):
            continue
        d = os.path.join(w, f)
        with open(s, "rb") as fi, open(d + ".sctmp", "wb") as fo:
            fo.write(fi.read().replace(TOK + b"/", wb))
        os.replace(d + ".sctmp", d)
    os.utime(e)
    return 0


def store(e, w):
    if not all(os.path.isfile(os.path.join(w, f)) for f in NEEDED):
        return 1
    t = "%s.tmp%d" % (e, os.getpid())
    shutil.rmtree(t, ignore_errors=True)
    os.makedirs(t)
    wb = w.rstrip("/").encode() + b"/"
    for f in FILES:
        s = os.path.join(w, f)
        if os.path.isfile(s):
            with open(s, "rb") as fi, open(os.path.join(t, f), "wb") as fo:
                fo.write(fi.read().replace(wb, TOK + b"/"))
    open(os.path.join(t, "done"), "w").write("%s %s\n" % (time.strftime("%F %T"), w))
    shutil.rmtree(e, ignore_errors=True)
    os.rename(t, e)
    return 0


def prune(c, keep):
    ents = sorted((os.path.getmtime(p), p) for p in glob.glob(os.path.join(c, "*")) if os.path.isdir(p) and ".tmp" not in p)
    for _, p in ents[:max(0, len(ents) - keep)]:
        lk = os.path.join(c, ".lock_" + os.path.basename(p))
        try:
            fd = open(lk, "w")
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            continue
        shutil.rmtree(p, ignore_errors=True)
        fd.close()
    return 0


if __name__ == "__main__":
    a = sys.argv[1:]
    if a and a[0] == "key" and len(a) >= 4:
        print(key(a[1], a[2], a[3], a[4:])); sys.exit(0)
    if a and a[0] == "restore" and len(a) == 3:
        sys.exit(restore(a[1], a[2]))
    if a and a[0] == "store" and len(a) == 3:
        sys.exit(store(a[1], a[2]))
    if a and a[0] == "prune" and len(a) == 3:
        sys.exit(prune(a[1], int(a[2])))
    print(__doc__); sys.exit(2)
