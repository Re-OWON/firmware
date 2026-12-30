#!/usr/bin/env bash
# Capture part of the LVDS boards: testbench on the emitted block, damages, quick synthesis.
# Variants: main = 4 samples a word (tb_lvds_capture.v); paired = 8 samples a word, emitted to
# paired/ (tb_lvds_capture_paired.v).
# Damages that must be caught: damages.tsv. Checks per undamaged run: checks.tsv. Exit 0 only when
# the last line is `VERDICT lvds_capture PASS ...` (format: fpga/common/verify/README.md). Run from the
# directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/scope/verify/lvds_capture/verify.sh [undamaged | damages]
set -e
B=lvds_capture; O=fpga/build/verify_$B; V=fpga/scope/verify/$B; mkdir -p $O/full
. fpga/common/verify/lib.sh; . fpga/common/verify/damage.sh
python3 -I fpga/common/verify/check_names.py $V/damages.tsv main $V/tb_$B.v
python3 -I fpga/common/verify/check_names.py $V/damages.tsv paired $V/tb_${B}_paired.v
(cd fpga && $PY -m scope.emit $B "$ABS/$O/full" && $PY -m scope.emit $B "$ABS/$O/full/paired" samples=8)
dut() {
  case $1 in
    paired) mkdir -p "$3/paired"; (cd "$2" && $PY -m scope.emit $B "$ABS/$3/paired" samples=8) ;;
    *) (cd "$2" && $PY -m scope.emit $B "$ABS/$3") ;;
  esac
}
sim() {
  case $1 in
    paired) run_tb $V/tb_${B}_paired.v "$3" "$2/paired/$B.v" "-I $2" ;;
    *) run_tb $V/tb_$B.v "$3" "$2/$B.v" "-I $2" ;;
  esac
}
damages_only
good main; SOK=$OK; SBAD=$BAD
good paired; POK=$OK; PBAD=$BAD
damages
synth $O/full/paired $B; PSYNF=$SYNF; cp $O/synth.txt $O/synth_paired.txt
echo "INFO synth paired LUT=$LUT FF=$FF BRAM=$BRAM depth=$DEPTH$SYNF"
synth $O/full $B
simok "$SOK" "$SBAD" && simok "$POK" "$PBAD" && [ "$DMG_OK" = 1 ] && [ "$PSYNF" != " synth=FAILED" ] && R=PASS || R=FAIL
verdict $R "sim=$SOK/$SBAD paired=$POK/$PBAD dmg=$DMG"
