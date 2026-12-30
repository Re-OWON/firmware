#!/usr/bin/env bash
# Front end (ADC arithmetic, element former, hi-res, acquisition low-pass): testbench, damages,
# quick synthesis. Variants: main = the full testbench; short = without its long hi-res rows
# (+short), used by the damages, which all fail before those rows; lowpass = the low-pass alone
# (tb_lowpass.v). Damages that must be caught: damages.tsv. Checks per undamaged run: checks.tsv.
# Exit 0 only when the last line is `VERDICT frontend PASS ...` (format: fpga/common/verify/README.md). Run
# from the directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/scope/verify/frontend/verify.sh [undamaged | damages]
set -e
B=frontend; O=fpga/build/verify_$B; V=fpga/scope/verify/$B; mkdir -p $O/full
. fpga/common/verify/lib.sh; . fpga/common/verify/damage.sh
python3 -I fpga/common/verify/check_names.py $V/damages.tsv main,short $V/tb_$B.v
python3 -I fpga/common/verify/check_names.py $V/damages.tsv lowpass $V/tb_lowpass.v
# fields.vh: offsets of the settings record fields that the testbench drives
(cd fpga && $PY -m scope.emit $B "$ABS/$O/full" && $PY scope/verify/native/mk_fields_vh.py $B > "$ABS/$O/full/fields.vh")
dut() {
  case $1 in lowpass) (cd "$2" && $PY -m scope.emit lowpass "$ABS/$3") ;; *) (cd "$2" && $PY -m scope.emit $B "$ABS/$3") ;; esac
  # frontend_n.vh: REC_D, SETTLE_CLOCKS and the low-pass numbers from the same package copy (a
  # damaged copy = damaged numbers)
  (cd "$2" && $PY "$ABS/$V/emit_n.py" "$ABS/$3")
}
sim() {
  case $1 in lowpass) VVP_ARGS=; run_tb $V/tb_lowpass.v "$3" "$2/lowpass.v" "-I $2"; return ;; esac
  case $1 in short) VVP_ARGS=+short ;; *) VVP_ARGS= ;; esac
  run_tb $V/tb_$B.v "$3" "$2/$B.v" "-I $2"
}
damages_only
good lowpass; LOK=$OK; LBAD=$BAD
good main; SOK=$OK; SBAD=$BAD
damages
synth $O/full $B
simok "$SOK" "$SBAD" && simok "$LOK" "$LBAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$SOK/$SBAD lowpass=$LOK/$LBAD dmg=$DMG"
