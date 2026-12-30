#!/bin/bash
. toolchain/heavy_guard.sh   # heavy-job guard (one implementation)
# Build of one place-and-route seed (cwd = the tree root; called by flow/flow_seed.sh, not by hand):
#   chip.v -> yosys (eg4_synthopt, abc LUT sizes PNR_LUT) -> eg4_legalize -> nextpnr (free
#   placement: pads by the pin list pins.csv only, no BEL file) -> prjeagle.bitgen -> decode ->
#   hdssim netlist fpga/build/pnr/hdssim/hds_NAME.v
#   usage: flow_build.sh NETLIST.v OUTDIR NAME
# Own sources: pad keys = pad_table() of the board's pins.py via flow/pins_elec.py (pins.txt +
# pads.json for prjeagle.bitgen --pads); header = hds307s_header ($W/params_own.json); no
# configuration of another device is read. env (set by pnr.sh): NPNR DB META YOSYS ABC TIMEBIN
# PNR_LUT NPNR_ARGS, optional SYNTH_CACHE, HDS_BOARD, HDS_IMAGE, PNR_STOPITER, EG4_* knobs
GTIME=/usr/bin/time; [ -x $GTIME ] || GTIME=$(command -v time)   # NixOS: GNU time from PATH
set -e
NL=$1; W=$2; NAME=$3; EMIT=$1
echo "flow_build $NAME: board $(cd fpga && python3 -c 'from boards import NAME; print(NAME)')"
R=$PWD; T=toolchain/nextpnr_eg4
# the pinned prjeagle: sets PYTHONPATH and PRJEAGLE_DB (its chip database), refuses a clone beside the tag
. toolchain/prjeagle_env.sh || exit 1
DB_DIR=$PRJEAGLE_DB
# pin list, top module and PLL input frequencies of the board
PINS_CSV=$(cd fpga && python3 -c 'from boards import BOARD; print(BOARD.pins_csv)') || exit 1
TOP=$(cd fpga && python3 -c 'from boards import BOARD; print(BOARD.top)') || exit 1
PLL_FIN=$(cd fpga && python3 -m common.clock_table pll_fin) || exit 1
TIMEBIN=${TIMEBIN:-$GTIME}
python3 toolchain/nextpnr_eg4/chk_chipdb.py $META > /dev/null || exit 1     # stale chipdb -> fail
# a stale binary fails the build (EG4_NPNR_STALE_OK=1: only a warning)
sh toolchain/nextpnr_eg4/chk_npnr.sh $NPNR || exit 1
# watchdog of the nextpnr stages (NPWATCH=0 = off, limits in NP_STAGE_LIMITS)
NPW=$([ "${NPWATCH:-1}" = 0 ] || echo "sh toolchain/nextpnr_eg4/npwatch.sh --")
grep -aq open1_vcc_lut $NPNR 2>/dev/null || echo "flow: WARNING: $NPNR predates the open-1 rule (VCC on block pins -> LUTs); rebuild it"
mkdir -p $W
# writes "stamp binary <id> chipdb <id>"
NPNR=$NPNR EG4_CHIPDB=$DB EG4_META=$META python3 toolchain/nextpnr_eg4/eg4_stamp.py --out $W/stamp.txt || true
# synthesis (eg4_synthopt): every adder and compare on AL_MAP_ADDER carry chains (-nocmp2lut);
# flip-flops are mapped before abc, so abc maps the whole logic in ONE run (otherwise it cuts it per
# flip-flop domain and duplicates shared logic)
. $T/eg4_synthopt.sh
eg4_synth_settings "${PNR_LUT-}" || exit 1
echo "flow: lut=$EG4_LUT abc9=$EG4_ABC9"
eg4_synth_check $YOSYS || exit 1
cp $NL $W/netlist.v || exit 1
NL=$W/netlist.v
eg4_synth_command $TOP $EG4_LUT $ABC > $W/synth.ys || exit 1
echo "flow: $(cat $W/synth.ys)"
# the libraries are read before the netlist
YCMD="read_verilog -lib $EG4_SHARE/eg4_cells_bb.v; read_verilog -lib $EG4_SHARE/eg4_cells_sim.v; \
  read_verilog $NL; setattr -set keep 1 t:EG_LOGIC_MBOOT; script $W/synth.ys; tee -q -o $W/stat.txt stat; write_json $W/synth0.json"
# SYNTH_CACHE=DIR: the yosys + legalize result is seed-independent -> computed once per content key
# (synth_cache: netlist.v + synth.ys + the mapping files of the yosys fork + yosys/abc binaries +
# python); the other seeds restore it byte-identical (run dir masked); concurrent seeds wait on the
# key's lock. After the legalizer, once per synthesis: every flip-flop powers up at the start value
# of its register. A failure stops the build before the store, so a cache entry is
# always a checked netlist; the check is part of the key.
SC=toolchain/nextpnr_eg4/synth_cache.py; SCK=; FFI=toolchain/check/const_reg_check.py
ff_init() {
  python3 $FFI --init $EMIT $W/synth.json > $W/ff_init.log || { cat $W/ff_init.log; exit 1; }
  grep '^note:' $W/ff_init.log || true   # no note line = rc 1: not a failure of the check (set -e)
  tail -1 $W/ff_init.log
}
if [ -n "${SYNTH_CACHE:-}" ] && SCK=$(python3 $SC key $W $YOSYS "$YCMD" $NL $W/synth.ys $T/eg4_legalize.py $FFI $EG4_SHARE/eg4_*.v $EG4_SHARE/eg4_*.txt $EG4_SHARE/arith_map.v); then
  mkdir -p $SYNTH_CACHE; exec 7> $SYNTH_CACHE/.lock_$SCK; flock 7
  if python3 $SC restore $SYNTH_CACHE/$SCK $W; then echo "yosys: synth cache hit $SCK ($SYNTH_CACHE)"; cat $W/legalize.log 2>/dev/null || true
  else
    $TIMEBIN -f "yosys: %e s, %M KB" $YOSYS -q -l $W/yosys.log -p "$YCMD"
    python3 $T/eg4_legalize.py $W/synth0.json $W/synth.json > $W/legalize.log; cat $W/legalize.log
    ff_init
    python3 $SC store $SYNTH_CACHE/$SCK $W && echo "synth cache: stored $SCK" || echo "synth cache: store failed (build continues)"
    python3 $SC prune $SYNTH_CACHE ${SYNTH_CACHE_KEEP:-40} || true
  fi
  flock -u 7; exec 7>&-
else
  [ -n "${SYNTH_CACHE:-}" ] && echo "synth cache: no key (cache not used)"
  $TIMEBIN -f "yosys: %e s, %M KB" $YOSYS -q -l $W/yosys.log -p "$YCMD"
  python3 $T/eg4_legalize.py $W/synth0.json $W/synth.json > $W/legalize.log; cat $W/legalize.log
  ff_init
fi
# pins.txt + our pad table (pad_table() of the board's pins.py): IOTYPE / DRIVE / SLEWRATE / PULLMODE
# per net into the pin file (PAD cell parameters, the fork's PAD timing signature); the whole row
# incl. SRMODE into pads.json for prjeagle.bitgen --pads
python3 fpga/common/flow/pins_elec.py $W/pins.txt $W/pads.json --from-csv $PINS_CSV || exit 1
# unit-test images (docs/developer/44-unittest.md) check the TDC cells before placement
[ "${HDS_IMAGE:-}" != unit ] || python3 fpga/common/flow/tdc_cells.py $W/synth.json || exit 1
# router2/stopIter: the owonre core patch stopped at the first overused wire after 300 iterations by
# default; the fork (nextpnr router2.cc Router2Cfg) defaults to 0 = never. The flow keeps 300 for
# every binary by passing it explicitly through the uarch option router2_set (route_settings in the
# fork's eg4 route_clock.cc; one -o router2_set only: an own router2_set in NPNR_ARGS gets stopIter
# appended unless it names stopIter). PNR_STOPITER=N overrides (0 = never). A binary without the
# option (the string router2_set is absent: older w17 forks) would stop on an unknown -o: it gets
# nothing.
STOPITER=${PNR_STOPITER:-300}
if grep -aq router2_set "$NPNR"; then
  case "${NPNR_ARGS:-}" in
    *router2_set=*stopIter=*) ;;
    *router2_set=*) NPNR_ARGS=$(printf '%s' "$NPNR_ARGS" | sed "s/router2_set=\([^ ]*\)/router2_set=\1,stopIter=$STOPITER/");;
    *) NPNR_ARGS="${NPNR_ARGS:-} -o router2_set=stopIter=$STOPITER";;
  esac
fi
# PNR_NL (pnr.sh, forks.tsv column nl) = the netlist nextpnr reads. synth (default) = synth.json of
# eg4_legalize; synth0 = the yosys output synth0.json, legalized by the fork's own pack() (nextpnr
# fork pack.cc legalize(), the C++ port of eg4_legalize) with the knobs of eg4_legalize as -o
# options: EG4_RIPPLE_SLICE -> ripple_slice (both default m), EG4_NO_RIPPLE_FF -> ripple_ff=0,
# EG4_LUTG=1 -> lutg_pairs=1, and RIPLS_FF_SEEN (eg4_legalize) -> ripple_ff_classes (the fork has no
# built-in class list: no option = no filter). eg4_legalize still runs above: synth.json stays the
# input of the checkers (tdc_cells.py, net_terms_check.py, ..) and its legalize.log is the reference
# the fork's 'legalize:' lines are checked against after nextpnr.
case "${PNR_NL:-synth}" in
  synth) NJSON=$W/synth.json;;
  synth0) NJSON=$W/synth0.json
    LGC=$(python3 -I -c "import sys; sys.path.insert(0, sys.argv[1]); from eg4_legalize import RIPLS_FF_SEEN as S; print(';'.join(','.join(map(str, c)) for c in sorted(S)))" $T) || exit 1
    NPNR_ARGS="${NPNR_ARGS:-} -o ripple_slice=${EG4_RIPPLE_SLICE:-m} -o ripple_ff_classes=$LGC"
    [ -z "${EG4_NO_RIPPLE_FF:-}" ] || NPNR_ARGS="$NPNR_ARGS -o ripple_ff=0"
    [ "${EG4_LUTG:-}" != 1 ] || NPNR_ARGS="$NPNR_ARGS -o lutg_pairs=1";;
  *) echo "flow: PNR_NL=$PNR_NL: only synth, synth0"; exit 1;;
esac
echo "flow: nextpnr netlist ${PNR_NL:-synth}: $NJSON"
echo "flow: nextpnr args: ${NPNR_ARGS# }"
$NPW $TIMEBIN -f "nextpnr: %e s, %M KB" $NPNR --device EG4X20 --chipdb $DB --json $NJSON -o pins=$W/pins.txt \
  --timing-allow-fail --write $W/routed.json --report $W/report.json ${NPNR_ARGS:-} > $W/pnr.log 2>&1 || { tail -30 $W/pnr.log; exit 1; }
# upstream parse_vopt: an unknown -o prints 'Error: unrecognized --vopt option' and exits 0 -> judge
# the output, not rc
grep -m1 "^Error: unrecognized --vopt option" $W/pnr.log && { echo "flow: nextpnr refused an -o option (stale knob?)"; exit 1; }
# legalize gate: synth0 = the fork's legalize lines must equal those of eg4_legalize on the same
# synth0.json (same counts of LUT6 / ripple FFs / chains / halves / taps / LSLICE ripples / LUT5 /
# LUTG pairs / dropped inverters); synth = the fork must not legalize again (pack.cc legalize() logs
# 'netlist taken as legalized' and returns: no AL_MAP_ADDER / $lut)
LGF=$(sed -n 's/^Info: legalize: \([0-9]\)/legalize: \1/p' $W/pnr.log)
if [ "${PNR_NL:-synth}" = synth0 ]; then
  [ "$LGF" = "$(grep '^legalize: ' $W/legalize.log)" ] || { echo "flow: fork legalize lines != eg4_legalize.py legalize.log:"; echo "$LGF"; cat $W/legalize.log; exit 1; }
  echo "flow: fork legalize == eg4_legalize.py ($(echo "$LGF" | wc -l) lines)"
else
  [ -z "$LGF" ] || { echo "flow: nextpnr legalized synth.json again (double legalize):"; echo "$LGF"; exit 1; }
fi
[ -s $W/routed.json ] && [ $W/routed.json -nt $W/synth.json ] || { echo "flow: nextpnr wrote no fresh routed.json"; tail -30 $W/pnr.log; exit 1; }
echo "nextpnr: routed"
grep -E "Max frequency|Device utilisation" -A0 $W/pnr.log | tail -12; tail -1 $W/pnr.log
# PAD cell parameters final (pin file = pad table), SRMODE from pads.json; header = own source
# own header script hds307s_header (env TDPARAMS = another params file, diagnosis only)
python3 toolchain/bitstream/hds307s_header.py $W/params_own.json || exit 1
python3 -m prjeagle.bitgen $W/routed.json $META $DB_DIR \
  ${TDPARAMS:-$W/params_own.json} - $W --pads $W/pads.json > $W/bitgen.log
cat $W/bitgen.log
# decode (dump, tiles, nl); the decode that pll_post.py judges is tied by content to the fpga.bin
# that gets packaged (--sha: sha beside the dump)
python3 toolchain/bitstream/eg4_decode.py $W/fpga.bin $W --sha
# the global-clock list of our own decoded image (nets through a gclk_ctmux), no other image's list
python3 fpga/common/flow/gclk_from_nl.py $W/nl $W/gclk_drivers.json > $W/gclk.log || exit 1
python3 -m prjeagle.verilog $DB_DIR $W/nl --pins $PINS_CSV --sim --top $TOP --pll-fin $PLL_FIN --names $(python3 toolchain/nextpnr_eg4/names.py $W/net_names.json $W/nl) \
  --gclk $W/gclk_drivers.json -o fpga/build/pnr/hdssim/hds_$NAME.v > $W/verilog.log 2>&1
