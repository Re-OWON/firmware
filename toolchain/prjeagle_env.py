"""[worker] TF-D17: Python twin of toolchain/prjeagle_env.sh: the pinned prjeagle for python callers.

    import prjeagle_env; prjeagle_env.setup()      # checks the pin, puts the clone on sys.path / PYTHONPATH, returns the db dir
    python3 toolchain/prjeagle_env.py --check      # rc 0 = clone at the pin; prints clone, pin, db dir

Old owonre script -> prjeagle module (argument differences in brackets; the old copies anlogic_bitstream / eg4_unpack* / eg4_bitwrite /
eg4_pack / eg4_db are removed (TF-D17 step 3); eg4_netlist / eg4_verilog / eg4_pins / eg4_arch stay for nextpnr_eg4/eg4_chipdb.py until TF-D13-CHIPDB):
  nextpnr_eg4/eg4_bitgen.py          prjeagle.bitgen        same args (ROUTED META DB PARAMS PRELOAD OUT [--pads]); DB = prjeagle db, PRELOAD "-"
  bitstream/eg4_bitwrite.py          prjeagle.bitwrite      same (write PARAMS PRELOAD frames bram out)
  bitstream/anlogic_bitstream.py     prjeagle.bitfile       BIN --dump DIR
  bitstream/eg4_unpack.py            prjeagle.unpack_fast   DB frames.bin [--bram --out -j]   [DB = prjeagle db]
  bitstream/eg4_netlist.py           prjeagle.netlist       DB decoded.json --out DIR          [was DECRYPTED DB decoded]
  bitstream/eg4_verilog.py           prjeagle.verilog       DB NL_DIR --pins CSV -o OUT ...    [was NL MACROS DECRYPTED PINS]
  bitstream/eg4_pack.py              prjeagle.pack          DB decoded.json --frames ..
  bitstream/eg4_chipfacts.py         prjeagle.chipfacts     facts only; --td-db / --td-decrypted stay in eg4_chipfacts.py (TD locator)
  nextpnr_eg4/eg4_bels.py            prjeagle.bels         same args (SYNTH META OUT [--pads-only])        (TF-D18-REPOINT)
  nextpnr_eg4/eg4_drc.py             prjeagle.drc          same args minus --meta / --clk-cons / --tilegrid; R6 (chipfacts OPEN1 vs fork table) = `bitstream/eg4_chipfacts.py --check`, R7 clock constraints dropped (no caller)
  timing/mk_uarch_timing.py          prjeagle.uarch_timing DB_DIR META IOPATH [CHECKS] -o OUT [was META [IOPATH] -o OUT; IOPATH/CHECKS = nextpnr_eg4/timing/eg4_iopath.json, eg4_checks.json]
  timing/mk_nextpnr_model.py         prjeagle.delaymodel   DB_DIR -o OUT [--fit PNL SDF]
  timing/validate.py                 prjeagle.validate     DB_DIR PNL SDF ...
  bitstream/eg4_decode.py            stays (owonre decode driver), steps now run the prjeagle modules
"""
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import local_env  # noqa: E402


def pin():
    return open(os.path.join(HERE, "prjeagle_pin.txt")).read().split()[0]


def clone():
    return local_env.fork_clone("PRJEAGLE", "prjeagle")


def check():
    """Raise SystemExit unless the clone is at the pin."""
    c = clone()
    r = subprocess.run(["git", "-C", c, "rev-parse", "HEAD"], capture_output=True, text=True)
    got = r.stdout.strip() if r.returncode == 0 else ""
    if got != pin():
        raise SystemExit("prjeagle_env: REFUSED: %s is at '%s', pinned %s (toolchain/prjeagle_pin.txt)" % (c, got or "no git clone", pin()))
    return c


def db_dir():
    """The prjeagle chip db dir: PRJEAGLE_DB, else toolchain/ext/prjeagle_db/<commit12>/eagle_20 (cwd hds307s/), built through the shell helper if absent."""
    if os.environ.get("PRJEAGLE_DB"):
        return os.environ["PRJEAGLE_DB"]
    d = "toolchain/ext/prjeagle_db/%s/eagle_20" % pin()[:12]
    if not os.path.isfile(os.path.join(d, "arch.txt")):
        r = subprocess.run(["bash", "-c", '. "%s/prjeagle_env.sh" && echo "$PRJEAGLE_DB"' % HERE], capture_output=True, text=True)
        if r.returncode:
            raise SystemExit(r.stderr.strip())
        d = r.stdout.strip().splitlines()[-1]
    return d


def setup():
    c = check()
    os.environ["PYTHONPATH"] = c + (os.pathsep + os.environ["PYTHONPATH"] if os.environ.get("PYTHONPATH") else "")
    if c not in sys.path:
        sys.path.insert(0, c)
    return db_dir()


if __name__ == "__main__":
    check()
    print("prjeagle %s at %s, db %s" % (pin(), clone(), db_dir() if "--no-db" not in sys.argv else "-"))
