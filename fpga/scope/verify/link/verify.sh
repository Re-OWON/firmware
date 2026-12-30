#!/usr/bin/env bash
# Link block of the LVDS boards: testbench on the emitted block, damages, quick synthesis. The block
# and its rows exist only on a board with BOARD.has_link, so each variant is emitted for its board:
# main = hds2102_ls, 4 samples a word; paired = hds2202_ls, 8 samples a word, emitted to paired/
# (tb_link.v with PAIRED).
# Damages that must be caught: damages.tsv. Checks per undamaged run: checks.tsv. Exit 0 only when
# the last line is `VERDICT link PASS ...` (format: fpga/common/verify/README.md). Run from the
# directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/scope/verify/link/verify.sh [undamaged | damages]
set -e
B=link; O=fpga/build/verify_$B; V=fpga/scope/verify/$B; mkdir -p $O/full/paired
. fpga/common/verify/lib.sh; . fpga/common/verify/damage.sh
python3 -I fpga/common/verify/check_names.py $V/damages.tsv main,paired $V/tb_$B.v
# dut VARIANT TREE DIR (lib.sh)
dut() {
  case $1 in
    paired) mkdir -p "$3/paired"; (cd "$2" && HDS_BOARD=hds2202_ls $PY -m scope.emit $B "$ABS/$3/paired") ;;
    *) (cd "$2" && HDS_BOARD=hds2102_ls $PY -m scope.emit $B "$ABS/$3") ;;
  esac
}
dut main fpga $O/full; dut paired fpga $O/full
sim() {
  case $1 in
    paired) run_tb $V/tb_$B.v "$3" "$2/paired/$B.v" "-DPAIRED -I $2/paired" ;;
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
