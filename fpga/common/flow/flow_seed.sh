#!/bin/bash
# One place-and-route seed of flow/pnr.sh (cwd = the tree root; called by pnr.sh, not by hand):
#   flow_seed.sh NAME SEED [extra nextpnr args...]   -> fpga/build/pnr/runs/NAME (+ .out / .args)
# flow_build.sh under timeout 3000, then the decoded STA with the clock names of the clock table
# (sta.txt / sta.tsv); pll_post.py (pnr.sh) reruns it with the decoded PLL output names and rebuilds
# sta.tsv / newfail.txt. env (pnr.sh): NPNR DB META TDF YOSYS ABC PNR_LUT, opt. SYNTH_CACHE,
# PNR_TD_KEYS=1
# (writes keys.tsv, the timing key of each cell; the fork must support -o td_keys)
P=fpga/build/pnr; NAME=$1; SEED=$2; shift 2
export TIMEBIN=$(type -P time || echo toolchain/nextpnr_eg4/notime.sh)
export NPNR_ARGS="--sdc $P/clocks.sdc --seed $SEED -o pad_clk=fpga/common/flow/pad_clk.txt -o td_timing=$TDF --tmg-ripup ${PNR_TD_KEYS:+-o td_keys=$P/runs/$NAME/keys.tsv }$*"
O=$P/runs/$NAME; mkdir -p $O
echo "flow_seed $NAME: board $(cd fpga && python3 -c 'from boards import NAME; print(NAME)')"
echo "commit $(git rev-parse --short HEAD 2>/dev/null) bin $NPNR nl $P/chip.v seed $SEED args $*" | tee $O.args
timeout 3000 bash fpga/common/flow/flow_build.sh $P/chip.v $O $NAME > $O.out 2>&1; rc=$?
echo "$NAME flow rc=$rc $(grep -E 'Router2 time' $O/pnr.log | tail -1) $(grep -E 'overused=0' $O/pnr.log | tail -1 | grep -oE 'iter=[0-9]+')"
grep -E "FAIL|PASS" $O/drc.txt 2>/dev/null | head -2
[ -f $P/hdssim/hds_$NAME.v ] || exit 1
# sets PRJEAGLE, PYTHONPATH, PRJEAGLE_DB, IOPATH_JSON, CHECKS_JSON; refuses a clone that is not at the
# tag in prjeagle_pin.txt
. fpga/common/flow/tables.sh || exit 1
PINS_CSV=$(cd fpga && python3 -c 'from boards import BOARD; print(BOARD.pins_csv)') || exit 1
bank_voltages "$PINS_CSV" $O/pins.adc || exit 1
python3 -m prjeagle.sta.sdf --db $PRJEAGLE_DB write $O/tiles/decoded.json $P/hdssim/hds_$NAME.v --iop $IOPATH_JSON --checks $CHECKS_JSON \
  --adc $O/pins.adc -o $O/dec.sdf > $O/dec_sdf.log 2>&1 || { tail -3 $O/dec_sdf.log; exit 1; }
# every clock of the image in fpga/common/clock_table.py
RESTORE=; [ "${HDS_IMAGE:-product}" != restore ] || RESTORE=restore
STA_CLOCKS=$(cd fpga && python3 -m common.clock_table sta $RESTORE) || exit 1
# the analyzer does not follow EG_PHY_GCLK: data loads behind a global buffer move to its input net;
# the loads of a PLL lock, which it skips, are judged here (GCLK VOID or ASYNC FAIL = exit 1)
python3 toolchain/nextpnr_eg4/timing/gclk_through.py $P/hdssim/hds_$NAME.v $O/hds_thru.v > $O/gclk_through.txt 2>&1 \
  || { cat $O/gclk_through.txt; exit 1; }
python3 -m prjeagle.sta.analyze --db $PRJEAGLE_DB $O/hds_thru.v $O/dec.sdf --adc $O/pins.adc $STA_CLOCKS --tsv $O/sta.tsv > $O/sta.txt 2>&1; rc=$?
# 3 = a finding of the analysis (hold, untimed register): pll_post.py judges it on its own run;
# anything else is a broken run
case $rc in 0|3) ;; *) echo "STA FAIL (prjeagle.sta.analyze rc=$rc: $O/sta.txt)"; tail -3 $O/sta.txt; exit 1 ;; esac
grep -E "^clk_" $O/sta.txt | head -10
# MCU bus pads: the clock analysis above has no pad path. Worst path from a pad to a register and
# from a register or pad to a data pad, judged against the bus budget (docs/developer/41-facade.md)
python3 -m prjeagle.sta.analyze --db $PRJEAGLE_DB $P/hdssim/hds_$NAME.v $O/dec.sdf --io '^exmc_' > $O/bus_io.txt 2>&1 \
  || echo "BUS_IO FAIL (prjeagle.sta.analyze --io rc != 0: $O/bus_io.txt)"
awk -v image="$RESTORE" -f fpga/common/flow/bus_io.awk $O/bus_io.txt
# exit 1 on a violation
python3 toolchain/nextpnr_eg4/chk_dpram_tiles.py $O/routed.json > $O/dpram_tiles.txt 2>&1; rc=$?
tail -1 $O/dpram_tiles.txt; exit $rc
