# The timing numbers of the front end for its benches (build host and preflight, cwd = hds307s/fpga; run by
# fpga/verify/frontend/verify.sh with the emitted design): frontend_n.vh in OUTDIR, read by tb_frontend.v and tb_lowpass.v,
# so a bench holds no second typed copy. The package hds307s is taken from the current directory:
#   cd fpga && "$AMARANTH_PY" verify/frontend/emit_n.py OUTDIR
import os, sys
sys.path.insert(0, os.getcwd())
from hds307s import frontend, lowpass

out = sys.argv[1]
os.makedirs(out, exist_ok=True)
with open(os.path.join(out, "frontend_n.vh"), "w") as f:
    f.write("`define FE_REC_D %d\n`define FE_SETTLE_CLOCKS %d\n`define LP_LATENCY %d\n`define LP_SETTLE_CLOCKS %d\n" % (
        frontend.REC_D, frontend.SETTLE_CLOCKS, lowpass.LATENCY, lowpass.SETTLE_CLOCKS))
print("wrote frontend_n.vh")
