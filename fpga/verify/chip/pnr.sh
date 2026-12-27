#!/bin/bash
# Whole-chip place and route + bitstream + timing (cwd = the tree root, a fresh copy of the tree): emit chip.v, per
# seed chip/flow_seed.sh + chip/flow_build.sh (yosys, the legalizer eg4_legalize, nextpnr EG4 fork with free placement and the
# clock constraints clocks.sdc of the emit; chip.v keeps the pad nets of the pin list pins.csv, bitgen,
# decode), then per seed the gates below, the per-clock Fmax lines of nextpnr, pll_post.py (decoded PLL checks + STA)
# and the decoded STA with RTL endpoint names (sta_names.py). One emit, the seeds in parallel (run names
# s7pnr_s<SEED> under fpga/build/pnr/runs/; netlists fpga/build/pnr/hdssim/hds_<NAME>.v).
#   bash fpga/verify/chip/pnr.sh [SEED...]   (in a fresh copy of the tree, by the job script of the build tools; default seeds 1-6)
# Per seed: fpga/build/pnr/runs/s7pnr_s<SEED>/pnr_verdict.txt = PASS or FAILED; exit code 0 = every seed passed.
# Own sources (no stock config copied): pad table fpga/hds307s/pins.py pad_table() (chip/pins_elec.py ->
# pins.txt + pads.json -> prjeagle.bitgen --pads), own bitstream header script hds307s_header, per-seed gate
# chip/pad_table_check.py. the decoded stock config (not published) is checker-only (drive_check.py, pll_post.py, the comparison with a stored run), never a flow input.
# Knobs (env): PNR_NO_STOCK_REF=1 (references not available, below), PNR_FORK (nextpnr fork, list below), PNR_STOPITER (router2/stopIter, default 300 = the old core patch; the fork's own default is 0), PNR_LUT, EG4_ABC9, EG4_RIPPLE_SLICE, PNR_HEAPCFG,
# PNR_PREDICT, HDS_IMAGE=unit (unit-test image); diagnosis only: PNR_HEAP_TW, PNR_HEAP_BETA, PNR_NEG_NOPAD, IOL_REF.
# Netlist per fork: forks.tsv column nl -> PNR_NL for flow_build.sh: synth = nextpnr reads synth.json of
# eg4_legalize (every row before ec25787n1s0); synth0 = it reads the yosys output synth0.json and the fork's pack() legalizes
# (pack.cc legalize(), the C++ port of eg4_legalize) with the EG4_RIPPLE_SLICE / EG4_NO_RIPPLE_FF / EG4_LUTG knobs as -o options.
# Image (required): HDS_BUILD=<4 hex digits of the image commit> (register 0x06; refused when unset), HDS_IMAGE=product|debug|unit (default product;
# debug = page 1 of the unit test bank, unit = the whole bank, an unknown value is refused); both reach the log line
# below and the stamp DEVIATIONS line (image=..., build=...).
set -u
case "${HDS_BUILD:-}" in [0-9a-fA-F][0-9a-fA-F][0-9a-fA-F][0-9a-fA-F]) ;;
  *) echo "PNR refused: HDS_BUILD='${HDS_BUILD:-}' not 4 hex digits (the first 4 hex digits of the image commit, register 0x06)"; exit 1;; esac
export HDS_BUILD
case "${HDS_IMAGE:-product}" in product|debug|unit) ;;
  *) echo "PNR refused: HDS_IMAGE='$HDS_IMAGE' is not product, debug or unit"; exit 1;; esac
export HDS_IMAGE=${HDS_IMAGE:-product}
O=fpga/build/pnr; mkdir -p $O; ABS=$PWD
# PNR_RECORDED_NL_DIR=DIR (used by the fork replay scripts): replay a RECORDED netlist instead of emitting this tree's:
# chip.v + chip_nl.v of DIR (a finished job's fpga/build/pnr) are copied unchanged; everything after the emit runs as usual
if [ -n "${PNR_RECORDED_NL_DIR:-}" ]; then
  [ -f "$PNR_RECORDED_NL_DIR/chip.v" ] && [ -f "$PNR_RECORDED_NL_DIR/chip_nl.v" ] || { echo "PNR_RECORDED_NL_DIR $PNR_RECORDED_NL_DIR has no chip.v + chip_nl.v"; exit 1; }
  cp -p "$PNR_RECORDED_NL_DIR/chip.v" "$PNR_RECORDED_NL_DIR/chip_nl.v" $O/ || exit 1
  cp -p "$PNR_RECORDED_NL_DIR/clocks.sdc" $O/ || exit 1
  echo "PNR recorded netlist from $PNR_RECORDED_NL_DIR: chip.v $(sha256sum < $O/chip.v | cut -c1-12) chip_nl.v $(sha256sum < $O/chip_nl.v | cut -c1-12) (no emit)"
else
(cd fpga && ${AMARANTH_PY:-python3} -m hds307s.emit chip $ABS/$O) || { echo "PNR emit FAILED"; exit 1; }
fi
# the yosys fork (set up by yosys_fork, sourced below) tracks ABC bits by (name, index), so the netlist needs no \x[k] rename
. toolchain/nextpnr_eg4/yosys_fork.sh
[ -n "${PNR_RECORDED_NL_DIR:-}" ] || cp $O/chip.v $O/chip_nl.v
# our pad_clk (fpga/verify/chip/pad_clk.txt; the stock file names the stock lcd_18 net; nextpnr takes -o pad_clk only once)
# clock constraints: emit.py writes $O/clocks.sdc from the clock table (fpga/hds307s/clock_table.py); every PLL output with
# a load, the oscillator pin and the bus write strobe. A recorded netlist brings its own clocks.sdc (its net names belong to it)
[ -s $O/clocks.sdc ] || { echo "PNR FAILED (no $O/clocks.sdc: emit.py chip writes it; a recorded netlist needs the one of its job)"; exit 1; }
for N in $(sed -n 's/^create_clock .*get_nets \(.*\)\]$/\1/p' $O/clocks.sdc | sed 's/.*\.//'); do
  grep -qE "wire $N;|input $N;" $O/chip_nl.v || { echo "PNR FAILED (constrained net $N is not in chip_nl.v)"; exit 1; }
done
# PNR_NO_STOCK_REF=1: this tree lacks the references that three checks of pll_post.py compare with (the factory stock
# image and the TD-built PLL oracle of pad T7; a clean clone has neither). Such a check whose file is missing prints
# NOT RUN <check>: <what is missing> and does not fail the seed; the seed verdict is then PARTIAL (not PASS) and the stamp
# gets the NOT RUN lines, so the build is refused by the package and flash tools. Without the switch a missing reference
# fails as before. A reference that is there is always used. (the newfail check needs no switch: without its stock table a build with no
# negative endpoint passes, every negative one is NEW.)
NOREF=; [ "${PNR_NO_STOCK_REF:-}" != 1 ] || NOREF=--no-stock-ref
HOLD_MIN=$(cd fpga && python3 -m hds307s.clock_table hold_min) || exit 1   # smallest accepted hold slack in ns
# Not used (flow_build.sh has none of them): stock pad GND ties, the unused-pin opener, stock clock-route constraints, a BEL
# placement file. PLL placement is free; per seed pll_post.py checks the decoded PLL refclk source against TD-built
# references and runs the decoded STA with the decoded names of each PLL output at its placed site (net_names.json +
# pll<K>_clkc_<n>, any layout).
# nextpnr fork: binary $BIN + chip database $DBN from the snap directory of the nextpnr fork tree (not published; lineage in <bin>.src, which must
# name $TAR). Each entry = its predecessor + the listed change; the default is the row with default=1. The older entries
# stay selectable for comparisons; recorded runs on them are judged from their logs, not re-run.
. fpga/verify/chip/fork.sh   # the fork table fpga/verify/chip/forks.tsv (one row per fork: DBN, BIN, TAR, knobs, what each adds)
PNR_FORK=${PNR_FORK:-$(fork_default)}
fork_resolve $PNR_FORK || { echo "PNR unknown PNR_FORK ($(fork_names))"; exit 1; }
# forks.tsv nl (header comment above): the netlist nextpnr reads; recorded in the DEVIATIONS line as legalize=
export PNR_NL=$(fork_get $PNR_FORK nl)
case "$PNR_NL" in synth|synth0) ;; *) echo "PNR forks.tsv nl='$PNR_NL' of $PNR_FORK: only synth, synth0"; exit 1;; esac
echo "PNR netlist for nextpnr: $PNR_NL ($([ $PNR_NL = synth0 ] && echo 'synth0.json, legalized by the fork pack()' || echo 'synth.json of eg4_legalize.py'))"
# a fork built from a ref of the nextpnr fork clone (made by the fork build script with REF TAG) has the forks.tsv tar token
# fork-version=<git describe of the ref>: the binary check chk_npnr (run by flow_build.sh and eg4_nlflow) then demands `$BIN --version` to print exactly that
# version (a binary of another ref is refused); other rows keep the partfix marker check
unset NPNR_EXPECT_VERSION
case "$TAR" in fork-version=*) export NPNR_EXPECT_VERSION=${TAR#fork-version=}; echo "PNR $BIN must be fork version $NPNR_EXPECT_VERSION";; esac
# the uarch timing tables are generated per run from the current eg4_iopath.json / eg4_checks.json (a stale copy would
# miss later timing-model changes); pip classes from the run's chipdb meta
(. toolchain/prjeagle_env.sh && . toolchain/timing_tables.sh && python3 -m prjeagle.uarch_timing $PRJEAGLE_DB toolchain/ext/nextpnr-eg4/snap/$DBN/eg4x20_meta.json \
  $IOPATH_JSON $CHECKS_JSON -o $O/td_timing.txt) \
  > $O/td_timing.log || { echo "PNR mk_uarch_timing failed"; exit 1; }
# the P lines (pip class index -> name) of td_timing.txt must be the pip class table of THIS run's chipdb
# (meta pip_class_idx; the uarch looks the classes up by index); chk_chipdb below binds the meta to the chipdb .bin
python3 -I toolchain/nextpnr_eg4/chk_td_pips.py $O/td_timing.txt toolchain/ext/nextpnr-eg4/snap/$DBN/eg4x20_meta.json --log $O/td_timing.log \
  || { echo "PNR FAILED (td_timing.txt pip classes != chipdb $DBN)"; exit 1; }
# no non-3.3 V PAD key may be left out of the nextpnr tables (they would be untimed)
grep "^PAD keys:" $O/td_timing.log | grep -v " 0 VCCIO-tagged left out" | grep . && { echo "PNR FAILED (VCCIO-tagged PAD keys left out)"; exit 1; }
grep -q "^PAD keys:" $O/td_timing.log || { echo "PNR FAILED (no PAD keys line in td_timing.log)"; exit 1; }
# negative test of the td_pad_nodata gate (diagnosis only): PNR_NEG_NOPAD=1 tags every PAD IOPATH signature
# (;NEGTAG=1) -> exact + subset lookups miss while the PAD port classes survive -> each PAD arc nextpnr asks must log
# td_pad_nodata (run FAILS). Deleting the rows instead would also delete the classes (td_regout/td_combout come from the
# same rows) = the chipdb default path, and the negative test would prove nothing.
[ -z "${PNR_NEG_NOPAD:-}" ] || { sed -i "s/^I PAD \([^ ]*\) /I PAD \1;NEGTAG=1 /" $O/td_timing.txt; echo "PNR NEG: PAD IOPATH signatures tagged ($(grep -c "^I PAD [^ ]*;NEGTAG=1 " $O/td_timing.txt) of $(grep -c "^I PAD " $O/td_timing.txt))"; }
SNAP=toolchain/ext/nextpnr-eg4/snap
export TDF=$ABS/$O/td_timing.txt NPNR=$ABS/$SNAP/$BIN DB=$SNAP/$DBN/chipdb-eg4x20.bin META=$SNAP/$DBN/eg4x20_meta.json YOSYS
echo "PNR td_timing: $(tail -1 $O/td_timing.log); $(grep '^PAD keys' $O/td_timing.log | head -1)"
grep -q $TAR toolchain/ext/nextpnr-eg4/snap/$BIN.src || { echo "PNR $BIN.src does not name $TAR"; exit 1; }
python3 toolchain/nextpnr_eg4/chk_chipdb.py toolchain/ext/nextpnr-eg4/snap/$DBN/eg4x20_meta.json > /dev/null || { echo "PNR $DBN stale vs its generator (eg4_chipdb.py stamp, or the fork chipdb.src hashes)"; exit 1; }
# Carry chains: the yosys fork's synth_anlogic -eg4 maps every adder and compare onto them (eg4_synthopt); without them
# every adder would be a LUT4 ripple (31 LUT levels, ~45 MHz).
SEEDS=${*:-1 2 3 4 5 6}       # 6 seeds: enough spread for an A/B compare of flow options
echo "PNR image: HDS_IMAGE=$HDS_IMAGE HDS_BUILD=$HDS_BUILD, map native, PNR_FORK=$PNR_FORK"
# carry chains as LSLICE ripples (l, default) or MSLICE (m, kept as an A/B reference). Stock LSLICE ripples use one INIT
# template only; an image with free-form LSLICE ripples was dead on the scope although its decoded netlist simulated
# correctly. l therefore legalizes to the stock/TD template + a whitelist of TD-seen ripple configurations (RIPLS_SEEN,
# checked against TD-built references), and an image built this way passed on the scope.
export EG4_RIPPLE_SLICE=${EG4_RIPPLE_SLICE:-l}
echo "PNR EG4_RIPPLE_SLICE=$EG4_RIPPLE_SLICE (l = carry chains as LSLICE ripples, m = MSLICE)"
# HeAP strict legalisation PER-CELL attempt limit = cells^2 / divisor (PNR_HEAP_DIV). Older forks override the upstream
# divisor, so it is passed explicitly as the upstream 8 (better timing than 25 over 6 seeds); fd34d and later use the
# upstream default and get it only when PNR_HEAP_DIV is set. A 'Unable to find legal placement' on a short carry chain
# was not cured by a larger limit (it moved to another chain per seed); cause HYPOTHESIS: such a chain is nearly
# unplaceable at that slice use.
HEAP="--placer-heap-cell-placement-timeout ${PNR_HEAP_DIV:-8}"
[ "$(fork_get $PNR_FORK heap_up)" != 1 ] || HEAP="${PNR_HEAP_DIV:+--placer-heap-cell-placement-timeout $PNR_HEAP_DIV}"   # fd34d and later: upstream flags (forks.tsv heap_up)
# env PNR_HEAPCFG (fork -o heapcfg: g LUT4+DFF group, s whole-slice group, c ctrl-set FF legalisation, a all types at
# once = chains legalised before the singles fill their slices). Default gsac (better timing); PNR_HEAPCFG= (empty) =
# none. fd34n and later have gsac as the uarch default -> unset PNR_HEAPCFG passes no option there; the stamp field and
# the applied check below use the effective config (the uarch logs "HeAP config 'X'" for its default too).
if [ "${PNR_HEAPCFG+set}" = set ]; then HEAP="$HEAP -o heapcfg=$PNR_HEAPCFG"
else [ "$(fork_get $PNR_FORK gsac)" = 1 ] || HEAP="$HEAP -o heapcfg=gsac"; fi   # forks.tsv gsac
PNR_HEAPCFG=${PNR_HEAPCFG-gsac}
# env PNR_PREDICT = fork -o predict=C,KX,KY[,B,K2X,K2Y]|fit (placer pre-route delay estimate; log tag [timing3]).
# Default for fd34f: the median (L1) knee fit on our routed data (line below; post-place STA within ~1-2 ns of routed);
# fd34h and later have it built in; else the fork default (fd34e: fit; fd34d: base)
[ "$(fork_get $PNR_FORK knee)" != 1 ] || PNR_PREDICT=${PNR_PREDICT:-250,92,91,4,40,38}   # forks.tsv knee
[ -n "${PNR_PREDICT:-}" ] && HEAP="$HEAP -o predict=$PNR_PREDICT"
# diagnosis only (off-upstream, never for an image): env PNR_HEAP_TW = HeAP timing weight (upstream 10): does net
# criticality weighting alone pull the store q regs to their BRAM as TD does?
[ -n "${PNR_HEAP_TW:-}" ] && HEAP="$HEAP --placer-heap-timingweight $PNR_HEAP_TW"
# diagnosis only (off-upstream, never for an image): env PNR_HEAP_BETA = HeAP region fill target (upstream 0.9): does a
# denser spread close the occupied-slice gap vs TD?
[ -n "${PNR_HEAP_BETA:-}" ] && HEAP="$HEAP --placer-heap-beta $PNR_HEAP_BETA"
# a reused run dir keeps older routed/decode files and a failed seed would read stale data. No deletes (no rm -rf on
# variable paths): the run dirs must be fresh (a job tree: fpga/build is not copied), and the hdssim netlist of
# each seed must be newer than this run's start mark (checked per seed below)
for S in $SEEDS; do
  [ -e $O/runs/s7pnr_s$S ] && { echo "PNR run dir $O/runs/s7pnr_s$S exists: not a fresh tree"; exit 1; }
done
# the netlist dir is per job tree ($O/hdssim), so a unit-test and a full pnr.sh may run at the same time
mkdir -p $O/hdssim
# PNR_LUT = abc LUT sizes, EG4_ABC9 = LUT mapper: both optional, their defaults are defined in eg4_synthopt only
# (eg4_synth_settings); FF pre-mapping always
. toolchain/nextpnr_eg4/eg4_synthopt.sh
eg4_synth_settings "${PNR_LUT-}" || { echo "PNR PNR_LUT=${PNR_LUT-}: only 4, 4:5, 4:6"; exit 1; }
export PNR_LUT=$EG4_LUT
# plain yosys-abc (upstream) instead of the abc wrapper of the build tools (same fpga.bin); no --ignore-loops / --ignore-rel-clk
# (upstream default)
export ABC=$YOSYS_ABC; [ -x "$ABC" ] || { echo "no yosys-abc beside $YOSYS"; exit 1; }
# no anlogic_fixcarry (it splits carry chains into fabric re-entries, worse timing); eg4_legalize keeps chains whole
# + carry taps (EG4 arch support). No own -o router2_set: router2 defaults + flow_build.sh's -o router2_set=stopIter=300 (PNR_STOPITER; the fork's own default is 0)
echo "PNR synth knobs: PNR_LUT=$PNR_LUT EG4_ABC9=$EG4_ABC9 abc=$ABC tdt=upstream r2=upstream"
# every flow knob + tool version ("DEVIATIONS: ..." line), appended to each seed's stamp.txt below; the image packaging
# step prints it and refuses a knob set that differs from the live image's without an explicit review
DEV="DEVIATIONS: fork=$PNR_FORK carry=1 ripple=$EG4_RIPPLE_SLICE ripff=${EG4_NO_RIPPLE_FF:+off}${EG4_NO_RIPPLE_FF:-on}"
# cmp2lut=0: fixed (every compare on a carry chain); the token stays because the stamps of older images say cmp2lut=1
DEV="$DEV abc9=$EG4_ABC9 cmp2lut=0 lut=$PNR_LUT heap=$(echo $HEAP | tr ' ' '_') cons_crit=${EG4_CONS_CRIT:-0} legalize=$([ $PNR_NL = synth0 ] && echo fork_pack || echo eg4_legalize) heapcfg=${PNR_HEAPCFG:-none}"
# pad electrical keys: own table fpga/hds307s/pins.py pad_table() (pins_elec.py -> prjeagle.bitgen --pads)
DEV="$DEV pads=own"
DEV="$DEV yosys=$($YOSYS -V 2>/dev/null | awk '{print $2}')"; case "$DEV" in *"yosys=") DEV="${DEV}missing";; esac
# YOSYS_FORK_BIN (yosys_fork) skips the pin check: the stamp says so, so the packaging step sees a differing DEVIATIONS line
[ -z "${YOSYS_FORK_BIN:-}" ] || DEV="$DEV yosys_unpinned=1"
# the image this run builds (two images of one commit differ here only: image kind; build = register 0x06)
DEV="$DEV image=$HDS_IMAGE build=$HDS_BUILD"
echo "PNR $DEV"
# unit-test images (HDS_IMAGE=unit, docs/44) check the TDC cells on synth.json before placement (flow_build.sh)
touch $O/pnr_start
# emitted-RTL sums of this job's own tree (tool versions in line 1) = the package's emit_sums.txt (the packaging step copies it)
bash fpga/verify/emit_sums_tree.sh $O/emit_sums.txt . > $O/emit_sums.log 2>&1 &
SUMS_PID=$!
# the synthesis is seed-independent -> SYNTH_CACHE (flow_build.sh) = one yosys + legalize per job, the other seeds wait
# on its lock + restore (one synthesis per seed took longer than the whole flow)
PIDS=
for S in $SEEDS; do
  env SYNTH_CACHE=$O/synth_cache bash fpga/verify/chip/flow_seed.sh s7pnr_s$S $S $HEAP > $O/s7pnr_s$S.run 2>&1 &
  PIDS="$PIDS $S:$!"
done
SEED_RC=; for sp in $PIDS; do r=0; wait ${sp#*:} || r=$?; SEED_RC="$SEED_RC ${sp%%:*}:$r"; done
rc=0
# a recorded netlist may run without Amaranth: its sums are those of its own job
wait $SUMS_PID || [ -n "${PNR_RECORDED_NL_DIR:-}" ] || { echo "PNR FAILED (emit_sums_tree.sh: $O/emit_sums.log)"; tail -3 $O/emit_sums.log; rc=1; }
for S in $SEEDS; do
  R=$O/runs/s7pnr_s$S; L=$R/pnr.log
  [ -f $R/stamp.txt ] && echo "$DEV" >> $R/stamp.txt
  echo "=== seed $S"
  # per-seed verdict for the image packaging step; FAILED until every gate below passed (a 'continue' leaves it FAILED)
  rcs=$rc; rc=0; [ -d $R ] && echo "FAILED (pnr.sh seed gates incomplete or failed: job log)" > $R/pnr_verdict.txt
  grep -q "flow rc=0" $O/s7pnr_s$S.run || { grep -q "rc=124" $O/s7pnr_s$S.run $R.out 2>/dev/null && echo "PNR FAILED (timeout, placement spin?)" \
    || echo "PNR FAILED (flow rc != 0)"; grep -m2 "^ERROR\|^FF-INIT-CHECK FAIL\|START VALUE \|Unable to find legal placement" $R.out $L 2>/dev/null | cut -c1-200; rc=1; continue; }
  # flow_seed.sh ends 0 only when the timing analysis ran and the tile check found no violation
  case "$SEED_RC " in *" $S:0 "*) ;; *) echo "PNR FAILED (flow_seed.sh:$SEED_RC; end of $O/s7pnr_s$S.run)"; tail -3 $O/s7pnr_s$S.run; rc=1; continue ;; esac
  # heapcfg log line: "[upstream] HeAP config 'X'"
  [ -z "${PNR_HEAPCFG:-}" ] || grep -q "HeAP config '$PNR_HEAPCFG'" $L || { echo "PNR FAILED (heapcfg not applied by $BIN)"; rc=1; continue; }
  # a hold arc the post-route repair left failing fails the seed; only a final slack < HOLD_MIN counts ('slack A -> B
  # ns', B < HOLD_MIN; clock_table.py HOLD_SLACK_MIN_NS with the reason)
  HN=$(grep '\[hold\] NOT repaired' $L | awk -v min="$HOLD_MIN" '{for (i = 1; i < NF; i++) if ($i == "->" && $(i-2) == "slack") if ($(i+1) + 0 < min + 0) n++} END {print n + 0}')
  [ "$HN" = 0 ] || { grep -m2 '\[hold\] NOT repaired' $L | cut -c1-200; echo "PNR FAILED (hold arc NOT repaired, $HN below $HOLD_MIN ns)"; rc=1; continue; }
  # the requested value must be in the log line (fd34e and later print the estimate line on every run, base or fit)
  case ${PNR_PREDICT:-} in '') PW= ;; base) PW="estimate base" ;; fit) PW="estimate 371 + 77*|dx| + 71*|dy|" ;; *,*,*,*,*,*) PW="estimate $(echo $PNR_PREDICT | awk -F, '{printf "%s + %s|%s*|dx| + %s|%s*|dy| ps (slope after %s tiles", $1, $2, $5, $3, $6, $4}')" ;;
    *) PW="estimate $(echo $PNR_PREDICT | sed 's/,/ + /; s/,/*|dx| + /')*|dy|" ;; esac
  # fd34h and later without PNR_PREDICT = the uarch default knee -> it must be in the log too (a stale binary under the
  # w17fd34h name would otherwise run another predict unnoticed)
  [ -z "${PNR_PREDICT:-}" ] && case $BIN in w17fd34h|w17fd34m|w17fd34n|w17fd34o) true;; *) false;; esac && PW="estimate 250 + 92|40*|dx| + 91|38*|dy| ps (slope after 4 tiles"
  [ -z "$PW" ] || grep -qF "[timing3] placer delay $PW" $L || { echo "PNR FAILED (predict=$PNR_PREDICT not applied by $BIN)"; rc=1; continue; }
  # the PLL premux log line proves the binary is fd34o (not a stale fd34n under its name) or a fork-ref binary: every row whose
  # forks.tsv tar column is fork-version=<describe> (ec25787n1 and later, the same rows that must print their version above)
  # carries the R11 clk_dedicated rule too
  PREMUX=0; { [ "$BIN" = w17fd34o ] || case "$(fork_get_bin $BIN tar)" in fork-version=*) true;; *) false;; esac; } && PREMUX=1
  [ "$PREMUX" = 0 ] || grep -q "PLL outputs on their dedicated premux path" $L || { echo "PNR FAILED ($BIN without its R11 clk_dedicated line)"; rc=1; continue; }
  # LUT5/LUTG packing and the router estimate are not checked against TD -> a log with them is no evidence
  grep -q "\[pack\] modes\|\[upstream\] router estimate" $L && { echo "PNR FAILED (unreviewed fork option: [pack] / router estimate in $L)"; rc=1; continue; }
  # power-up value of every flip-flop = start value of its register (flow_build.sh, once per synthesis; the cache restores the log)
  tail -1 $R/ff_init.log 2>/dev/null | grep "^FF-INIT-CHECK PASS" || { echo "PNR FAILED (no FF-INIT-CHECK PASS in $R/ff_init.log)"; rc=1; continue; }
  grep -q "^flow: synth_anlogic -eg4 " $R.out || { echo "PNR FAILED (flow did not run synth_anlogic -eg4: $R.out)"; rc=1; continue; }
  [ -f $L ] || { echo "PNR FAILED (no pnr.log; $R.out)"; tail -5 $R.out; rc=1; continue; }
  grep -q "clock constraints:" $L && { echo "PNR FAILED (stock clock-route constraints active in $L)"; rc=1; continue; }
  # a PAD configuration without TD IOPATH data has no arc (fork w17p14b) -> refused here
  N=$(grep -c "td_pad_nodata:" $L); [ "$N" = 0 ] || { echo "PNR FAILED ($N td_pad_nodata PAD arcs without TD data: oracle them)"; grep -m3 "td_pad_nodata:" $L | cut -c1-200; rc=1; }
  # a DSP / FIFO / EMB_32K / BRAM configuration without TD data has no configuration-free arc or check (nextpnr td_hard_block) -> refused here
  N=$(grep -c "td_hard_nodata:" $L); [ "$N" = 0 ] || { echo "PNR FAILED ($N td_hard_nodata hard-block arcs / checks without TD data: learn the configuration)"; grep -m3 "td_hard_nodata:" $L | cut -c1-200; rc=1; }
  # pad electrical terms of the decoded image = the own pad table per ball (fpga/hds307s/pins.py pad_table(), every image);
  # damage case: pad_table_check.py --selftest
  # (no tee /dev/stderr: it reopens a redirected log file with O_TRUNC)
  PT=$(python3 fpga/verify/chip/pad_table_check.py $R/decoded.json 2>&1); echo "$PT" | tail -4
  echo "$PT" > $R/pad_table.txt   # records s7pkg.sh copies (pkg_records.sh)
  echo "$PT" | grep -q '^PAD_TABLE_CHECK PASS' || { echo "PNR FAILED (pad electrical terms != own pad table: pad_table_check.py)"; rc=1; }
  # paths of the MCU bus pads within the bus budget (flow_seed.sh, docs/41 section 2)
  grep '^BUS_IO' $O/s7pnr_s$S.run
  { grep -q '^BUS_IO PASS' $O/s7pnr_s$S.run && ! grep -q '^BUS_IO FAIL' $O/s7pnr_s$S.run; } || { echo "PNR FAILED (MCU bus pad paths: $R/bus_io.txt)"; rc=1; }
  # every parameter of a block RAM / FIFO / multiplier / PLL / pad cell has its decoded term or sits on the listed
  # no-bit table, no unused block RAM / multiplier / pad input is tied to constant 0 (eg4_bitgen drops an
  # unknown PROPERTY silently), and the INIT_xx / INITP_xx start content of every block RAM equals the memory blocks
  # dumped from fpga.bin ($R/dump/bram); damage cases: net_terms_check.py --selftest
  NT=$(python3 fpga/verify/chip/net_terms_check.py $R 2>&1); echo "$NT" | grep "^FAIL" | head -6; echo "$NT" | tail -8
  echo "$NT" > $R/net_terms.txt   # NET_TERMS_CHECK + BRAMINIT lines
  echo "$NT" | grep -q '^NET_TERMS_CHECK PASS' || { echo "PNR FAILED (cell parameters != decoded terms or unused inputs tied to 0: net_terms_check.py)"; rc=1; }
  # DRC (prjeagle.drc) PASS without R5c (IO register unclocked) / R7 / R9 / R11 (clock routing rules)
  grep -q "^\[drc\] PASS" $R/drc.txt || { echo "PNR FAILED (drc not PASS: $R/drc.txt)"; rc=1; }
  grep -E "^\[drc\] [A-Z]+ R(5c|7|9|11):" $R/drc.txt | cut -c1-200 | grep . && { echo "PNR FAILED (drc R5c/R7/R9/R11)"; rc=1; }
  # slice occupancy = emitted netlist instances; pnr.log 'EG_PHY_[LM]SLICE n/4900' counts whole-slice cells only
  echo "PNR occupancy s$S (of 4900 each): $(grep -h 'instances EG_PHY_[LM]SLICE' $R/verilog.log | tr -s ' ' | tr '\n' ';')"
  grep -E "Max frequency for clock|ERROR" $L | tail -8
  for c in cap125; do   # the core clock
    echo "nextpnr critical path $c:"
    awk "/Critical path report for clock .u_clocks.clk_${c}_ps_pre/,/^Info: *\$/" $L | grep -E 'Net |ns logic' | grep -v 'abc\$\|\$frontend\$' | tail -4 | cut -c1-160
  done
  grep -q "fixed placement:" $L && { echo "PNR FAILED (BEL constraints read: placement pins are not allowed)"; rc=1; }   # legality comes from the checks, not from pins
  [ $O/hdssim/hds_s7pnr_s$S.v -nt $O/pnr_start ] || { echo "PNR FAILED ($O/hdssim/hds_s7pnr_s$S.v older than this run: stale)"; rc=1; continue; }
  cp $O/hdssim/hds_s7pnr_s$S.v $R/hds.v   # pll_post reads the run's own netlist copy
  PLLRC=0; python3 fpga/verify/chip/pll_post.py $R s7pnr_s$S toolchain/ext/nextpnr-eg4/snap/$DBN/eg4x20_meta.json $NOREF || PLLRC=1   # meta = the run's chipdb
  # checks that could not run for want of a reference (PNR_NO_STOCK_REF=1 only): named in the stamp and in the verdict below
  if [ -s $R/not_run.txt ]; then cat $R/not_run.txt >> $R/stamp.txt; fi
  [ $PLLRC = 0 ] || { rc=1; continue; }
  # with the switch the build has to be clean on its own: no setup endpoint below 0 ns (newfail.txt last line "N new failing
  # endpoints vs stock"; without the stock table every negative endpoint is NEW). Without the switch the judgement of the STA
  # stays with the package step
  if [ -n "$NOREF" ]; then
    NF=$(tail -1 $R/newfail.txt 2>/dev/null | awk '{print $1}')
    [ "$NF" = 0 ] || { echo "PNR FAILED (PNR_NO_STOCK_REF=1: '$NF' failing endpoints in $R/newfail.txt)"; rc=1; }
  fi
  # cells the STA timed by a fallback instead of a learned value (an unlearned configuration, a missing arc): only the listed types may
  FB=$(python3 -I toolchain/nextpnr_eg4/timing/sta_fallback.py $R/dec_sdf.log 2>&1) || { echo "PNR FAILED (sta_fallback.py on $R/dec_sdf.log)"; rc=1; }
  echo "$FB"
  python3 -I fpga/verify/chip/sta_names.py $R/routed.json $R/sta.tsv 8 || rc=1
  # hold at the registers clocked by the write strobe, and the bound of the held-bus crossings (cdc.py handover_words)
  python3 fpga/verify/chip/nwe_hold.py $R/hds.v $R/dec.sdf > $R/nwe_hold.txt || { echo "PNR FAILED (nwe_hold.py: $R/nwe_hold.txt)"; rc=1; }
  tail -2 $R/nwe_hold.txt
  X=$(python3 -c 'import json, sys; d = json.load(open(sys.argv[1])); v = open(sys.argv[2]).read(); print(*[next((n for n in d.get(k, []) if "(%s)" % n in v), "none") for k in ("cap125", "lcd_pix", "pll0ref", "clk_in")])' $R/sta_domains.json $R/hds.v)
  read -r CORE LCD PS CIN <<< "$X"
  # timed: core to lcd / ps (held words, pulses); synchronizer first stage: lcd to core, and the oscillator clock (when the image has it) to every other clock
  XS="--cross $CORE=$LCD --cross $CORE=$PS --cross $LCD=$CORE"; SPECS="$CORE=$LCD:154 $CORE=$PS:8 $LCD=$CORE:sync+"
  if [ "$CIN" != none ]; then
    for T_ in $CORE $PS $LCD; do XS="$XS --cross $CIN=$T_"; SPECS="$SPECS $CIN=$T_:sync"; done
  fi
  ( . toolchain/prjeagle_env.sh && python3 -m prjeagle.sta.analyze --db $PRJEAGLE_DB $R/hds_thru.v $R/dec.sdf --clock $CORE=125 $XS ) > $R/cross.txt 2>&1 \
    || { echo "PNR FAILED (analyze --cross exit $?: $R/cross.txt)"; rc=1; }
  python3 fpga/verify/chip/cross_bound.py $R/cross.txt $R/hds.v $SPECS > $R/cross_bound.txt 2>&1; cat $R/cross_bound.txt
  grep -q "^CROSS_BOUND PASS" $R/cross_bound.txt || { echo "PNR FAILED (cross_bound.py: $R/cross.txt)"; rc=1; }
  # PASS only when every check ran; a seed with NOT RUN lines is PARTIAL (package and flash tools accept PASS only)
  if [ $rc = 0 ]; then
    if [ -s $R/not_run.txt ]; then { echo PARTIAL; cat $R/not_run.txt; } > $R/pnr_verdict.txt; echo "PNR PARTIAL s$S: $(grep -c '^NOT RUN' $R/not_run.txt) checks NOT RUN (pnr_verdict.txt)"
    else echo PASS > $R/pnr_verdict.txt; fi
  fi
  rc=$((rc | rcs))
done
# IO tile terms must not depend on the seed (pads sit at their balls; the IOL bits come from the pins + the own pad table
# only); env IOL_REF=<decoded.json> also compares every seed with a reference decode
F=; for S in $SEEDS; do D=$O/runs/s7pnr_s$S/decoded.json; [ -f $D ] || continue; [ -n "$F" ] || F=$D
  for B in $F ${IOL_REF:-}; do [ $B = $D ] && continue
    python3 -I fpga/verify/chip/iol_same.py $B $D | tail -1 | grep -q 'IOL_SAME PASS' || { echo "PNR FAILED (iol_same s$S vs $B)"; rc=1; }
  done; done
rc=$((rc | rcs))
# a PNR_NEG_NOPAD negative test that logged no td_pad_nodata never reached the guard: void
[ -z "${PNR_NEG_NOPAD:-}" ] || grep -q "td_pad_nodata:" $O/runs/*/pnr.log 2>/dev/null || { echo "PNR NEG VOID (0 td_pad_nodata: guard not reached)"; exit 2; }
exit $rc
