#!/usr/bin/env bash
# Restore chip on its pins (docs/developer/43-top.md, "Restore image"): bus rows, reload trigger, LCD scan,
# fixed pin levels. Damages that must be caught: damages.tsv; checks per undamaged run: checks.tsv.
# Writes one frame of the LCD pins to fpga/build/verify_restore/frame.txt (README.md). Exit 0 only
# when the last line is `VERDICT restore PASS ...` (format: fpga/common/verify/README.md). Run from the
# directory that holds fpga/ and toolchain/:
#   [HDS_BOARD=<board>] AMARANTH_PY=<python with amaranth> bash fpga/restore/verify/restore/verify.sh [undamaged | damages]
set -e
B=restore; O=fpga/build/verify_$B; V=fpga/restore/verify/$B; mkdir -p $O/full $O/synth
. fpga/common/verify/lib.sh; . fpga/common/verify/damage.sh
python3 -I fpga/common/verify/check_names.py $V/damages.tsv main $V/tb_$B.v
export HDS_BUILD=C0DE   # the build word; the testbench reads it back
(cd fpga && $PY restore/verify/restore/mk_restore_vh.py "$ABS/$O/full")
dut() { (cd "$2" && $PY -m restore.emit "$ABS/$3"); }
sim() {
  local VVP_ARGS=
  [ "$3" != good_main ] || VVP_ARGS="+frame=$ABS/$O/frame.txt"
  run_tb $V/tb_$B.v "$3" "$2/chip.v" "-s tb -I $2"
}
damages_only
good main; SOK=$OK; SBAD=$BAD
damages
TOP=$(sed -n 's/^`define TOP //p' $O/full/restore.vh)
cp $O/good_main/chip.v $O/synth/$TOP.v
synth $O/synth $TOP
simok "$SOK" "$SBAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$SOK/$SBAD dmg=$DMG"
