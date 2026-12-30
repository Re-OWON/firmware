# Verilog emit of the restore chip (restore/chip.py; docs/43, "Restore image"):
#   cd fpga && [HDS_BUILD=<hex>] $AMARANTH_PY -m restore.emit OUTDIR
# HDS_BUILD = the build word 0x06, 0 when unset; HDS_BOARD = the board (fpga/boards/__init__.py). Writes chip.v (module hds307s_fpga) and clocks.sdc
# to OUTDIR, the names the flow expects of every image. Exit code 0, or 1 with a line
# `emit ... FAILED: ...` and nothing written.
import os, sys

from common.clock_table import RESTORE_PLL_CLOCKS
from common.netlist import build_word, chip_text, refuse, require_pinned_amaranth, write_netlist
from .chip import LEVELS, RestoreChip

if __name__ == "__main__":
    require_pinned_amaranth()
    if len(sys.argv) != 2:
        sys.exit("emit FAILED: the argument is OUTDIR")
    text, constant = chip_text(RestoreChip(build_word(os.environ)), "restore/chip.py")
    # exactly the pins of LEVELS have no logic
    refuse("chip", "constant output pins against LEVELS (restore/chip.py)", sorted(set(constant) ^ set(LEVELS)))
    write_netlist(sys.argv[1], "chip", "restore/emit.py", "restore/chip.py", text, RESTORE_PLL_CLOCKS)
