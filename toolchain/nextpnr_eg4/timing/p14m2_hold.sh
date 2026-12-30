#!/bin/bash
# The hold analysis (prjeagle.sta.analyze --clktree) of a finished place and route run:
#   p14m2_hold.sh TREE [SEED]     (cwd: the directory that holds fpga/; TREE = the one whose fpga/build/pnr holds the run)
# Writes s<seed>/{dec.sdf,clk.json,sta.txt} below P14M2_OUT (default fpga/build/p14m2). Exit 0 = analysed, not = passed:
# toolchain/package/image_gates.sh judges the HOLD lines of sta.txt.
set -e -o pipefail
J=$1; S=${2:-1}; R=$J/fpga/build/pnr/runs/s7pnr_s$S; NV=$J/fpga/build/pnr/hdssim/hds_s7pnr_s$S.v
O=${P14M2_OUT:-fpga/build/p14m2}/s$S; mkdir -p $O; T=toolchain/nextpnr_eg4/timing
. toolchain/timing_tables.sh || exit 2      # IOPATH_JSON, CHECKS_JSON (tables of the pinned prjeagle)
. toolchain/prjeagle_env.sh || exit 2      # PRJEAGLE, PYTHONPATH, PRJEAGLE_DB (refuses unless the clone = prjeagle_pin.txt)
# the analyzer does not follow EG_PHY_GCLK: data loads behind a global buffer move to its input net (gclk_through.py, as pll_post.py /
# flow_seed.sh), so they get a hold value too; the clock tree and the analysis read the netlist after that step
# (exit 1 on GCLK VOID = a buffer input without a driver, or ASYNC FAIL = a load of a PLL lock that is no synchroniser and no status pad)
python3 $T/gclk_through.py $NV $O/hds_thru.v > $O/gclk_through.txt 2>&1 \
  || { cat $O/gclk_through.txt; echo "P14M2 VOID: gclk_through.py (GCLK VOID or ASYNC FAIL, $O/gclk_through.txt)"; exit 1; }
python3 -m prjeagle.sta.sdf --db $PRJEAGLE_DB write $R/tiles/decoded.json $O/hds_thru.v \
  --iop $IOPATH_JSON --checks $CHECKS_JSON -o $O/dec.sdf --clktree $O/clk.json > $O/dec_sdf.log 2>&1 || { tail -3 $O/dec_sdf.log; exit 1; }
# the one line that differs for a good run is (DESIGN "<netlist file>"): the seed's SDF is written from hds_<run>.v, this one from hds_thru.v
# (the gclk_through.py output); the arcs and every other line are compared
nodesign() { grep -v '^ *(DESIGN ' $1 | sha256sum; }
[ "$(nodesign $O/dec.sdf)" = "$(nodesign $R/dec.sdf)" ] && echo "dec.sdf SAME as the seed's (DESIGN line ignored)" || echo "dec.sdf DIFFERS from the seed's"
# the decoded clock names depend on the site of the PLL, and a clock missing from the list leaves its endpoints unjudged:
# the list is the one pll_post.py wrote for this run ("<net> @ <MHz> MHz" in its sta.txt)
C=$(sed -n 's/^\([^ ]*\) @ \([0-9.]*\) MHz (T .*/--clock \1=\2/p' $R/sta.txt | tr '\n' ' ')
[ -n "$C" ] || { echo "P14M2 VOID: no clock list in $R/sta.txt"; exit 1; }
# a clock of pad registers only (pad_clocks.json of pll_post.py) has no line there: pad_clock_hold.py judges the inputs of its output pads
# and names the clock for the list. Any other clock outside the list stays a HOLD VOID of the analysis (sta rc=3)
if [ -f $R/pad_clocks.json ]; then
  python3 fpga/common/flow/pad_clock_hold.py $O/hds_thru.v $R/pad_clocks.json $R/cross_specs.txt > $O/pad_clocks.txt 2>&1 \
    || { cat $O/pad_clocks.txt; echo "P14M2 VOID: pad_clock_hold.py ($O/pad_clocks.txt)"; exit 1; }
  grep '^PAD CLOCK ' $O/pad_clocks.txt || true
  C="$C$(sed -n 's/^clock /--clock /p' $O/pad_clocks.txt | tr '\n' ' ')"
fi
echo "clocks: $C"
python3 -m prjeagle.sta.analyze --db $PRJEAGLE_DB $O/hds_thru.v $O/dec.sdf $C --clktree $O/clk.json --top 5 > $O/sta.txt 2>&1 && echo "sta rc=0" || echo "sta rc=$?"
grep -E "HOLD|hold IOL" $O/sta.txt | cut -c1-200
# a pair on one clock net without a traced clock route shows a gap in the clock tree, not a fault of the design
N=$(sed -n 's/^HOLD pairs without a clock route (no CRPR credit): \([0-9]*\).*/\1/p' $O/sta.txt)
[ "${N:-0}" = 0 ] || echo "P14M2 CLKTREE GAP: $N pairs on the no-route fallback -> trace their clock routes before judging FAIL"
echo "P14M2 END"
