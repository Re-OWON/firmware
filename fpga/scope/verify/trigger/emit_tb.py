# Trigger tb build (cwd = fpga/; run by fpga/scope/verify/trigger/verify.sh): the trigger with small
# counters (tick 2^6, timeout 2^9, mean block 2^8), module `trigger`, status packed as the facade reads it
# (emit.Packed: the words of the rows 0x0E, 0x3D, 0x3E). Writes trigger.v into OUTDIR. The package
# hds307s is taken from the current directory:
#   cd fpga && "$AMARANTH_PY" scope/verify/trigger/emit_tb.py OUTDIR
import os, sys
sys.path.insert(0, os.getcwd())
from amaranth.back import verilog
from scope.emit import Packed
from scope.trigger import Trigger

if len(sys.argv) != 2:
    sys.exit("usage: %s OUTDIR" % sys.argv[0])
out = sys.argv[1]
os.makedirs(out, exist_ok=True)
with open(os.path.join(out, "trigger.v"), "w") as f:
    f.write(verilog.convert(Packed("trigger", Trigger(tick_bits=6, timeout_bits=9, mean_bits=8)), name="trigger", emit_src=False))
print("wrote trigger.v (tb build)")
