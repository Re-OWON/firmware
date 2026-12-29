#!/usr/bin/env python3
"""The one decode entry point: an EG4 bitstream -> raw dump -> per-tile settings -> flat netlist, with the PINNED prjeagle
(toolchain/prjeagle_env.py; REFUSES when the clone is not at toolchain/prjeagle_pin.txt):
  1. python -m prjeagle.bitfile BIN --dump W/dump      (frames.bin, bram/)
  2. python -m prjeagle.unpack_fast <db> W/dump/frames.bin --bram W/dump/bram --out W/tiles     (tiles.txt, settings.csv, decoded.json)
  3. python -m prjeagle.netlist <db> W/tiles/decoded.json --out W/nl   (cells.json, nets.json, ...)
<db> = the prjeagle chip db (prjeagle_env.db_dir(), built by prjeagle.importer from the TD install). Used by chip/flow_build.sh,
chip/pll_post.py (oracle decodes), nextpnr_eg4/{nl_verify.sh, regress_td.sh, timing/preflash_sta.sh}.
Usage: eg4_decode.py FPGA.bin W [--sha]     each step's stdout + stderr -> W/bs.log, W/unpack.log, W/netlist.log
  --sha: write W/dump/fpga.sha256 (sha256 of FPGA.bin) after step 1 (pll_post.py ties the decode to the packaged fpga.bin by it)
Exit code = that of the first failing step. As a module: decode(bin_path, w, log=None, sha=False)."""
import hashlib
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, ".."))
sys.path.insert(0, HERE)
from heavy_guard import heavy_guard  # noqa: E402   (the decode ran under eg4_unpack's guard: ~2 GB / 1 core-minute, gf only)
import prjeagle_env  # noqa: E402


def decode(bin_path, w, log=None, sha=False):
    """Run the three steps for bin_path into the work dir w. log = one open file for every step's output, else one log file
    per step in w. Returns 0, or the exit code of the first step that failed."""
    heavy_guard("eg4_decode")
    db = prjeagle_env.setup()
    steps = [("bs", ["prjeagle.bitfile", bin_path, "--dump", w + "/dump"]),
             ("unpack", ["prjeagle.unpack_fast", db, w + "/dump/frames.bin", "--bram", w + "/dump/bram", "--out", w + "/tiles"]),
             ("netlist", ["prjeagle.netlist", db, w + "/tiles/decoded.json", "--out", w + "/nl"])]
    for name, argv in steps:
        out = log or open("%s/%s.log" % (w, name), "w")
        rc = subprocess.call([sys.executable, "-m"] + argv, stdout=out, stderr=subprocess.STDOUT)
        if out is not log:
            out.close()
        if rc:
            return rc
        if name == "bs" and sha:
            open(w + "/dump/fpga.sha256", "w").write(hashlib.sha256(open(bin_path, "rb").read()).hexdigest() + "\n")
    return 0


def main():
    args = [a for a in sys.argv[1:] if a != "--sha"]
    if len(args) != 2:
        raise SystemExit(__doc__)
    os.makedirs(args[1], exist_ok=True)
    sys.exit(decode(args[0], args[1], sha="--sha" in sys.argv))


if __name__ == "__main__":
    main()
