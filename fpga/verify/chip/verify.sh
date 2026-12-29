#!/usr/bin/env bash
# Whole chip on its pins: tb_chip.v on the emitted chip of three images (regmap_v3.IMAGE_KINDS),
# damages, the ADC pin order (adc_pins_check.py), quick synthesis against the block RAM and
# multiplier budget of the EG4X20. Variants: product = default emit; test = HDS_IMAGE=debug; unit =
# HDS_IMAGE=unit. Damages: damages.tsv; checks per run: checks.tsv. Exit 0 only when the last line
# is `VERDICT chip PASS ...` (format: fpga/verify/README.md; others: FAIL, FAIL-budget, FAIL-synth).
# The damages run only if the testbench, a table or a check script changed since the run that
# damages_passed.txt names; else the verdict says dmg=not-run and names that run.
#   verify.sh --checks   no simulation, one line: `CHECKS <hash> same <run>` or `CHECKS <hash> changed`
# Run from the directory that holds fpga/ and toolchain/, AMARANTH_PY = a python with amaranth.
# Netlist mode (NETLIST_V=<netlist> HDS_BUILD_NL=<build word>): only the pin and bus rows on the
# netlist after place and route (chip/pnr.sh); last line `VERDICT chip-netlist PASS|FAIL-...`.
set -e
B=chip; O=fpga/build/verify_$B; V=fpga/verify/$B
[ $# = 0 ] || [ "$*" = --checks ] || { echo "verify.sh: '$*': only --checks" >&2; exit 2; }
CHECKS=$(cat $V/tb_chip.v $V/*.vh $V/checks.tsv $V/damages.tsv $V/verify.sh $V/mk_*.py \
  fpga/verify/lib.sh fpga/verify/ivl.sh fpga/verify/damage.sh fpga/verify/damage.py | sha256sum | cut -c1-12)
PASSED_IN=$(awk -v hash="$CHECKS" '$1 == hash { $1 = ""; print substr($0, 2); exit }' $V/damages_passed.txt)
if [ $# = 1 ]; then echo "CHECKS $CHECKS ${PASSED_IN:+same }${PASSED_IN:-changed}"; exit; fi
mkdir -p $O/base $O/synth
. fpga/verify/lib.sh; . fpga/verify/damage.sh
python3 -I fpga/verify/check_names.py $V/damages.tsv product,test,unit $V/tb_chip.v $V/tb_reset.vh
# known build word (register 0x06); the testbench reads it back (`BUILD, mk_map_vh.py)
export HDS_BUILD=C0DE
if [ -n "${NETLIST_V:-}" ]; then
  # one netlist simulation takes longer than the 3600 s of lib.sh
  export TB_TIMEOUT="${TB_TIMEOUT:-14400}"
  [ -f "$NETLIST_V" ] || { echo "VERDICT chip-netlist FAIL-sim no netlist '$NETLIST_V'"; exit 1; }
  [ -z "${HDS_BUILD_NL:-}" ] || export HDS_BUILD=$HDS_BUILD_NL
  TF=; [ "${HDS_IMAGE:-product}" != debug ] || TF=-DTEST
  # chip_map.vh: register addresses, image kinds, build word
  (cd fpga && $PY verify/chip/mk_map_vh.py "$ABS/$O/base")
  ivl -g2005 -DNETLIST $TF -I $V -I $O/base -s tb -o $O/tb_nl.vvp $V/tb_$B.v "$NETLIST_V" toolchain/sim/eg4_prims.v \
    toolchain/sim/eg4_logic_sim.v || { echo "VERDICT chip-netlist FAIL-sim iverilog"; exit 1; }
  NOK=; NBAD=; read -r NOK NBAD <<< "$(run_vvp $O/tb_nl.vvp tb_netlist)" || true
  read -r NOK NBAD <<< "$(expect_checks "netlist${TF:+_test}" "$NOK" "$NBAD")" || true
  ML=$(bash $V/mboot_log_check.sh $O/tb_netlist.log) && MR=ok || MR=bad; echo "$ML"
  simok "$NOK" "$NBAD" && R=PASS || R=FAIL-sim
  [ "$MR" = ok ] || R=FAIL-mboot
  DMG=0/0
  if [ "$R" = PASS ] && [ -z "$TF" ]; then   # a test image has no signal path rows
    ROW="CH1 signal path: a sample bit never changes"
    if [ -z "$(run_vvp $O/tb_nl.vvp tb_netlist_dmg +adc_bit_stuck 2> /dev/null)" ]; then
      DMG=0/1; R=FAIL-dmg; echo "damage (dead ADC pad, CH1 bit 3): void run"
    elif WHY=$(python3 -I fpga/verify/damage.py caught $O/tb_netlist_dmg.log "$ROW" 2>&1); then
      DMG=1/1; echo "damage (dead ADC pad, CH1 bit 3): caught by 'BAD $ROW'"
    else DMG=0/1; R=FAIL-dmg; echo "damage (dead ADC pad, CH1 bit 3): not caught: $WHY"; fi
  fi
  echo "VERDICT chip-netlist $R ok=${NOK:-0} bad=${NBAD:-1} dmg=$DMG mboot=$ML"
  [ "$R" = PASS ] || exit 1
  exit 0
fi
# files that every run starts from: the register names and the testbench (a damage may change
# either)
BASE=$O/base; cp $V/tb_$B.v $BASE/
(cd fpga && $PY verify/chip/mk_map_vh.py "$ABS/$BASE")
dut() {
  local flag=
  case $1 in test) flag=HDS_IMAGE=debug ;; unit) flag=HDS_IMAGE=unit ;; esac
  # held_regs.vh: the registers of this very design that must not move during the reset
  # (tb_reset.vh)
  (cd "$2" && env $flag $PY -m hds307s.emit $B "$ABS/$3" && env $flag $PY "$ABS/$V/mk_held_vh.py" "$ABS/$3")
}
sim() {
  local def=
  case $1 in test) def=-DTEST ;; unit) def=-DUT ;; esac
  run_tb "$2/tb_$B.v" "$3" "$2/$B.v toolchain/sim/eg4_logic_sim.v" "$def -s tb -I $2 -I $V"
}
goods product test unit
good product; SOK=$OK; SBAD=$BAD
good test; TOK=$OK; TBAD=$BAD
good unit; UOK=$OK; UBAD=$BAD
echo "CHECKS $CHECKS"
# DMG_ONLY=none keeps its meaning: such a run never passes
if [ -n "$PASSED_IN" ] && [ "${DMG_ONLY:-}" != none ]; then
  DMG=not-run; DMG_OK=1; DMG_NOTE=" damages: not run, checks unchanged since $PASSED_IN"; echo "${DMG_NOTE# }"
else damages; DMG_NOTE=; fi
PINS=PASS
# a change of the design can take away the text that a damage changes, also when no damage runs
python3 -I fpga/verify/damage.py fit $V/damages.tsv fpga/hds307s $O/good || PINS=FAIL
# ADC pin order against the board wiring, on the emitted text of the two images with a signal path
for image in product test; do python3 -I $V/adc_pins_check.py $O/good_$image/$B.v || PINS=FAIL; done
# clock crossings of the emitted chip: every one is a cdc.py cell or a row of cdc_cross.tsv (product
# and test; the unit image adds the timing test bank, which crosses the domains on purpose); the
# damaged trees and the stale row: --selftest
for image in product test; do python3 -I $V/cdc_cross_check.py $O/good_$image/$B.v || PINS=FAIL; done
AMARANTH_PY=$PY python3 -I $V/cdc_cross_check.py --selftest || PINS=FAIL
# the build script on its own: ff_init() of flow_build.sh (its real text, stub checker) under set
# -e: PASS without a note line goes on, FAIL stops
bash $V/flow_build_test.sh || PINS=FAIL
# cross_bound.py: a pair that needs a path (sync+) fails on an analysis text without it
python3 -I $V/cross_bound_test.py || PINS=FAIL
simok "$SOK" "$SBAD" && simok "$TOK" "$TBAD" && simok "$UOK" "$UBAD" && [ "$DMG_OK" = 1 ] && [ $PINS = PASS ] && R=PASS || R=FAIL
# budget of the EG4X20 per image: 64 BRAM9K, 16 BRAM32K, 32 MULT18, 19600 LUT4 and 19600 flip-flops
# (docs/developer/31-interfaces.md); no LUT at all = no usable synthesis (unless the tree has no synthesis
# tools: synth=not-run, all counts 0)
budget() {
  mkdir -p $O/synth_$1; cat $O/good_$1/$B.v > $O/synth_$1/hds307s_fpga.v
  synth $O/synth_$1 hds307s_fpga; cp $O/synth.txt $O/synth_$1.txt
  echo "BUDGET $1: BRAM9K=$BRAM/64 BRAM32K=$B32K/16 MULT18=$MULT/32 LUT=$LUT/19600 FF=$FF/19600"
  [ "$BRAM" -le 64 ] && [ "$B32K" -le 16 ] && [ "$MULT" -le 32 ] && [ "$LUT" -le 19600 ] && [ "$FF" -le 19600 ] &&
    { [ "$LUT" -gt 0 ] || [ "$SYNF" = " synth=not-run" ]; } || R=FAIL-budget
}
budget test; TS="test:LUT=$LUT,BRAM=$BRAM,B32K=$B32K,MULT=$MULT"; TSYNF=$SYNF
budget unit; TS="$TS unit:LUT=$LUT,BRAM=$BRAM,B32K=$B32K,MULT=$MULT"; TSYNF=${TSYNF:-$SYNF}
budget product; SYNF=${SYNF:-$TSYNF}
verdict $R "sim=$SOK/$SBAD test=$TOK/$TBAD ut=$UOK/$UBAD dmg=$DMG$DMG_NOTE $TS"
