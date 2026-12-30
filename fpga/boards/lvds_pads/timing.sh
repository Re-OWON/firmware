#!/bin/bash
# Timing report of a build of build.sh (cwd = the tree root): delays, pad paths, setup and hold of the clocks.
#   [PRJ_NEW=DIR] bash fpga/boards/lvds_pads/timing.sh BUILD_DIR OUTDIR
# HDS_BOARD as for the build of BUILD_DIR.
# PRJ_NEW: see fpga/common/flow/tables.sh; without it the pin v0.4 has no voltage for LVDS pads, exit code 2. BUILD_DIR needs the
# pll_post.txt and gclk_drivers.json of build.sh (names of the clocks). OUTDIR must be new:
# dec.sdf, sdf.log (what the tables lack: lines REFUSED), io.txt (pads), sta.txt, sta.tsv (registers).
# Exit code 0 = nothing refused or void and no failing path, 1 = not, 2 = usage or a step failed.
set -u
[ $# = 2 ] && [ -f "$1/tiles/decoded.json" ] && [ -f "$1/pll_post.txt" ] && [ ! -e "$2" ] || { sed -n '3p' "$0"; exit 2; }
W=$1; O=$2; mkdir -p "$O" || exit 2
. fpga/common/flow/tables.sh || exit 2
python3 -m prjeagle.verilog "$PRJEAGLE_DB" "$W/nl" --pins fpga/boards/lvds_pads/pins.csv --sim --top lvds_pads --pll-fin none=0 \
  -o "$O/design.v" > "$O/verilog.log" 2>&1 || { tail -3 "$O/verilog.log"; exit 2; }
bank_voltages fpga/boards/lvds_pads/pins.csv "$O/pins.adc" || exit 2
python3 -m prjeagle.sta.sdf --db "$PRJEAGLE_DB" write "$W/tiles/decoded.json" "$O/design.v" --iop "$IOPATH_JSON" \
  --checks "$CHECKS_JSON" -o "$O/dec.sdf" --clktree "$O/clk.json" --adc "$O/pins.adc" \
  > "$O/sdf.log" 2>&1 || { tail -3 "$O/sdf.log"; exit 2; }
# clocks: the PLL outputs of clock_params.py by the names of the decoded netlist, which pll_post.txt gives
# (a feedback alone clocks no register and is left out), and the oscillator pad, the one pad with a global
# buffer, from gclk_drivers.json.
G=$(realpath "$W/gclk_drivers.json") || exit 2
CK=$(sed -n 's/^PLL u_clocks\.\(pll[0-9]\) on .* = \(pll[0-9]\)$/\1 \2/p' "$W/pll_post.txt" | (cd fpga && HDS_BOARD=${HDS_BOARD:-lvds_pads} python3 -c '
import json, sys
from common.clock_table import PLL_CLOCKS, analysis_mhz, clock_params
name = dict(line.split() for line in sys.stdin)
domains = {**clock_params.DOMAIN_CLOCK, **clock_params.LINK_CLOCK}.values()
clocking = {pre for _, pre, net in clock_params.GCLKS if net in domains}
pad, = (pin.replace(".", "_") for pin in json.load(open(sys.argv[1])) if pin.startswith("pad_"))
print(*("--clock %s_clkc_%d=%.6g" % (name[pll], k, analysis_mhz(net, mhz)) for pll, k, net, mhz in PLL_CLOCKS if net in clocking),
      "--clock %s=%g" % (pad, clock_params.CLK_IN_MHZ))' "$G")) || exit 2
echo "timing: clocks $CK"
A="python3 -m prjeagle.sta.analyze --db $PRJEAGLE_DB $O/design.v $O/dec.sdf --adc $O/pins.adc"
$A --io . > "$O/io.txt" 2>&1; io=$?
$A $CK --clktree "$O/clk.json" --top 80 --paths 3 --tsv "$O/sta.tsv" > "$O/sta.txt" 2>&1; sta=$?
grep -h "^IOPATH\|^FALLBACK\|^PAD" "$O/sdf.log"
grep -h "VOID\|Error\|UNJUDGED\|endpoints\|no register-to-register" "$O/io.txt" "$O/sta.txt"
refused=$(grep -c REFUSED "$O/sdf.log")
echo "timing: pads rc $io, registers rc $sta, refused $refused"
[ $io = 0 ] && [ $sta = 0 ] && [ "$refused" = 0 ] && ! grep -q ', [1-9][0-9]* failing' "$O/sta.txt"
