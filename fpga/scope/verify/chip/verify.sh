#!/usr/bin/env bash
# Whole chip on its pins: tb_chip.v on the emitted chip of three images (regmap_v3.IMAGE_KINDS),
# damages, the ADC pin order (adc_pins_check.py), quick synthesis against the block RAM and
# multiplier budget of the EG4X20. Variants: product = default emit; test = HDS_IMAGE=debug; unit =
# HDS_IMAGE=unit. Damages: damages.tsv; checks per run: checks.tsv. Exit 0 only when the last line
# is `VERDICT chip PASS ...` (format: fpga/common/verify/README.md; others: FAIL, FAIL-budget, FAIL-synth).
# Run from the directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/scope/verify/chip/verify.sh [undamaged | damages]
# HDS_BOARD=hds2102_ls: product image only, the pin check, the crossing check and the budget; no
# testbench yet (board_bench): the verdict says sim=not-run. No netlist mode, no damages.
# Netlist mode (NETLIST_V=<netlist> HDS_BUILD_NL=<build word>): only the pin and bus rows on the
# netlist after place and route (flow/pnr.sh); last line `VERDICT chip-netlist PASS|FAIL-...`.
set -e
B=chip; O=fpga/build/verify_$B; V=fpga/scope/verify/$B
mkdir -p $O/base $O/synth
. fpga/common/verify/lib.sh; . fpga/common/verify/damage.sh
BOARD_TOP=$(cd fpga && python3 -c 'from boards import BOARD, NAME; print(NAME, BOARD.top)') || { echo "VERDICT chip FAIL HDS_BOARD"; exit 1; }
read -r HDS_BOARD TOP <<< "$BOARD_TOP"; export HDS_BOARD
# known build word (register 0x06); the testbench reads it back (`BUILD, mk_map_vh.py)
export HDS_BUILD=C0DE
# pin_checks IMAGE...: PINS=FAIL when a check on the emitted text of these images fails
pin_checks() {
  local image tables
  # ADC pins against the board wiring
  for image in "$@"; do python3 -I $V/adc_pins_check.py $O/good_$image/$B.v || PINS=FAIL; done
  # clock crossings: every one is a cdc.py cell or a row of cdc_cross*.tsv; the damaged trees and the
  # stale row: --selftest
  for image in "$@"; do
    tables=; [ $image != test ] || tables="$V/cdc_cross.tsv $V/cdc_cross_$HDS_BOARD.tsv $V/cdc_cross_test.tsv"
    python3 -I $V/cdc_cross_check.py $O/good_$image/$B.v $tables || PINS=FAIL
  done
  AMARANTH_PY=$PY python3 -I $V/cdc_cross_check.py --selftest || PINS=FAIL
}
# budget of the EG4X20 per image: 64 BRAM9K, 16 BRAM32K, 32 MULT18, 19600 LUT4 and 19600 flip-flops
# (docs/developer/31-interfaces.md); no LUT at all = no usable synthesis (unless the tree has no synthesis
# tools: synth=not-run, all counts 0)
budget() {
  mkdir -p $O/synth_$1; cat $O/good_$1/$B.v > $O/synth_$1/$TOP.v
  synth $O/synth_$1 $TOP; cp $O/synth.txt $O/synth_$1.txt
  echo "BUDGET $1: BRAM9K=$BRAM/64 BRAM32K=$B32K/16 MULT18=$MULT/32 LUT=$LUT/19600 FF=$FF/19600"
  [ "$BRAM" -le 64 ] && [ "$B32K" -le 16 ] && [ "$MULT" -le 32 ] && [ "$LUT" -le 19600 ] && [ "$FF" -le 19600 ] &&
    { [ "$LUT" -gt 0 ] || [ "$SYNF" = " synth=not-run" ]; } || R=FAIL-budget
}
# board_bench: the one place where the testbench and the damages of the board hds2102_ls are called,
# on $O/good_product/chip.v; sets BENCH=PASS or FAIL and SIM = the sim= and dmg= fields of the verdict
board_bench() {
  echo "INFO no testbench ran: the chip of the board $HDS_BOARD has none"
  BENCH=PASS; SIM="sim=not-run dmg=not-run"
}
if [ "$HDS_BOARD" != hds307s ]; then
  [ -z "${NETLIST_V:-}" ] && [ $MODE != damages ] || { echo "VERDICT chip FAIL no netlist mode and no damages for the board $HDS_BOARD"; exit 2; }
  mkdir -p $O/good_product
  (cd fpga && env -u HDS_IMAGE $PY -m scope.emit $B "$ABS/$O/good_product") || { echo "VERDICT chip FAIL emit board=$HDS_BOARD"; exit 1; }
  PINS=PASS; pin_checks product
  board_bench
  [ $PINS = PASS ] && [ $BENCH = PASS ] && R=PASS || R=FAIL
  budget product
  verdict $R "board=$HDS_BOARD $SIM pins=$PINS"
fi
python3 -I fpga/common/verify/check_names.py $V/damages.tsv product,test,unit $V/tb_chip.v $V/tb_reset.vh
if [ -n "${NETLIST_V:-}" ]; then
  # one netlist simulation takes longer than the 3600 s of lib.sh
  export TB_TIMEOUT="${TB_TIMEOUT:-14400}"
  [ -f "$NETLIST_V" ] || { echo "VERDICT chip-netlist FAIL-sim no netlist '$NETLIST_V'"; exit 1; }
  [ -z "${HDS_BUILD_NL:-}" ] || export HDS_BUILD=$HDS_BUILD_NL
  TF=; [ "${HDS_IMAGE:-product}" != debug ] || TF=-DTEST
  # chip_map.vh: register addresses, image kinds, build word
  (cd fpga && $PY scope/verify/chip/mk_map_vh.py "$ABS/$O/base")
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
    elif WHY=$(python3 -I fpga/common/verify/damage.py caught $O/tb_netlist_dmg.log "$ROW" 2>&1); then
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
(cd fpga && $PY scope/verify/chip/mk_map_vh.py "$ABS/$BASE")
dut() {
  local flag=
  case $1 in test) flag=HDS_IMAGE=debug ;; unit) flag=HDS_IMAGE=unit ;; esac
  # held_regs.vh: the registers of this very design that must not move during the reset
  # (tb_reset.vh)
  (cd "$2" && env $flag $PY -m scope.emit $B "$ABS/$3" && env $flag $PY "$ABS/$V/mk_held_vh.py" "$ABS/$3")
}
sim() {
  local def=
  case $1 in test) def=-DTEST ;; unit) def=-DUT ;; esac
  run_tb "$2/tb_$B.v" "$3" "$2/$B.v toolchain/sim/eg4_logic_sim.v" "$def -s tb -I $2 -I $V"
}
damages_only
goods product test unit
good product; SOK=$OK; SBAD=$BAD
good test; TOK=$OK; TBAD=$BAD
good unit; UOK=$OK; UBAD=$BAD
damages
PINS=PASS
# the two images with a signal path; the unit image adds the timing test bank, which crosses the
# domains on purpose
pin_checks product test
# the build script on its own: ff_init() of flow_build.sh (its real text, stub checker) under set
# -e: PASS without a note line goes on, FAIL stops
bash fpga/common/flow/flow_build_test.sh || PINS=FAIL
# cross_bound.py: a pair that needs a path (sync+) fails on an analysis text without it
python3 -I fpga/common/flow/cross_bound_test.py || PINS=FAIL
simok "$SOK" "$SBAD" && simok "$TOK" "$TBAD" && simok "$UOK" "$UBAD" && [ "$DMG_OK" = 1 ] && [ $PINS = PASS ] && R=PASS || R=FAIL
budget test; TS="test:LUT=$LUT,BRAM=$BRAM,B32K=$B32K,MULT=$MULT"; TSYNF=$SYNF
budget unit; TS="$TS unit:LUT=$LUT,BRAM=$BRAM,B32K=$B32K,MULT=$MULT"; TSYNF=${TSYNF:-$SYNF}
budget product; SYNF=${SYNF:-$TSYNF}
verdict $R "sim=$SOK/$SBAD test=$TOK/$TBAD ut=$UOK/$UBAD dmg=$DMG $TS"
