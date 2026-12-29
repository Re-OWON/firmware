#!/bin/bash
# [main] P14m2: full hold pass (prjeagle.sta.analyze --clktree) on a finished pnr seed run. Arg 1 = the pnr job tree, 2 = seed.
# Writes fpga/build/p14m2/s<seed>/{dec.sdf,clk.json,sta.txt} (cwd = hds307s/); judge: grep 'HOLD' sta.txt.
set -e -o pipefail
J=$1; S=${2:-1}; R=$J/fpga/build/pnr/runs/s7pnr_s$S; NV=$J/fpga/build/pnr/hdssim/hds_s7pnr_s$S.v
O=${P14M2_OUT:-fpga/build/p14m2}/s$S; mkdir -p $O; T=toolchain/nextpnr_eg4/timing   # P14m2r: P14M2_OUT keeps earlier runs
. toolchain/timing_tables.sh || exit 2      # IOPATH_JSON, CHECKS_JSON (made by toolchain/timingdata.sh)
. toolchain/prjeagle_env.sh || exit 2      # TF-D17 pin helper: PRJEAGLE, PYTHONPATH, PRJEAGLE_DB (refuses unless the clone = prjeagle_pin.txt)
# the analyzer does not follow EG_PHY_GCLK: data loads behind a global buffer move to its input net (gclk_through.py, as pll_post.py /
# flow_seed.sh), so they get a hold value too; the clock tree and the analysis read the netlist after that step
# (exit 1 on GCLK VOID = a buffer input without a driver, or ASYNC FAIL = a load of a PLL lock that is no synchroniser and no status pad)
python3 $T/gclk_through.py $NV $O/hds_thru.v > $O/gclk_through.txt 2>&1 \
  || { cat $O/gclk_through.txt; echo "P14M2 VOID: gclk_through.py (GCLK VOID or ASYNC FAIL, $O/gclk_through.txt)"; exit 1; }
python3 -m prjeagle.sta.sdf --db $PRJEAGLE_DB write $R/tiles/decoded.json $O/hds_thru.v \
  --iop $IOPATH_JSON --checks $CHECKS_JSON -o $O/dec.sdf --clktree $O/clk.json > $O/dec_sdf.log 2>&1 || { tail -3 $O/dec_sdf.log; exit 1; }
# the one line that differs for a good run is (DESIGN "<netlist file>"): the seed's SDF is written from hds_<run>.v, this one from hds_thru.v
# (the gclk_through.py output); the arcs and every other line are compared
nodesign() { grep -v '^ *(DESIGN ' $1; }
cmp -s <(nodesign $O/dec.sdf) <(nodesign $R/dec.sdf) && echo "dec.sdf SAME as the seed's (DESIGN line ignored)" || echo "dec.sdf DIFFERS from the seed's"
# NOTE 9 (s7_note910b): the decoded clock names depend on the placed PLL (s7_pnr119 s1: clk_10m.. not pll1_clkc_*); the
# fixed list left 2642 s1 endpoints unjudged -> the seed's own pll_post clock list ("<net> @ <MHz> MHz" in its sta.txt)
C=$(sed -n 's/^\([^ ]*\) @ \([0-9.]*\) MHz (T .*/--clock \1=\2/p' $R/sta.txt | tr '\n' ' ')
[ -n "$C" ] || { echo "P14M2 VOID: no clock list in $R/sta.txt"; exit 1; }
echo "clocks: $C"
python3 -m prjeagle.sta.analyze --db $PRJEAGLE_DB $O/hds_thru.v $O/dec.sdf $C --clktree $O/clk.json --top 5 > $O/sta.txt 2>&1 && echo "sta rc=0" || echo "sta rc=$?"
grep -E "HOLD|hold IOL" $O/sta.txt | cut -c1-200
# V340 guard: a same-net pair without a traced clock route is a clktree gap first (s7_p14m2b/s7_p14m2r), not a design FAIL
N=$(sed -n 's/^HOLD pairs without a clock route (no CRPR credit): \([0-9]*\).*/\1/p' $O/sta.txt)
[ "${N:-0}" = 0 ] || echo "P14M2 CLKTREE GAP: $N pairs on the no-route fallback -> trace their clock routes before judging FAIL"
echo "P14M2 END"
