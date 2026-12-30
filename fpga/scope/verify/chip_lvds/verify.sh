#!/usr/bin/env bash
# Whole chip of the LVDS board on its pins: tb_chip_lvds.v on the emitted chip of HDS_BOARD=hds2102_ls,
# damages, quick synthesis. Damages that must be caught: damages.tsv. Checks per undamaged run:
# checks.tsv. Exit 0 only when the last line is `VERDICT chip_lvds PASS ...` (format:
# fpga/common/verify/README.md). Run from the directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> [HDS_BOARD=hds2102_ls] bash fpga/scope/verify/chip_lvds/verify.sh [undamaged | damages]
set -e
[ "${HDS_BOARD:-hds2102_ls}" = hds2102_ls ] || { echo "chip_lvds: no bench for the board '$HDS_BOARD'" >&2; exit 2; }
export HDS_BOARD=hds2102_ls HDS_BUILD=C0DE   # build word: the testbench reads it back
B=chip_lvds; O=fpga/build/verify_$B; V=fpga/scope/verify/$B
mkdir -p $O/base
. fpga/common/verify/lib.sh; . fpga/common/verify/damage.sh
python3 -I fpga/common/verify/check_names.py $V/damages.tsv product $V/tb_$B.v $V/tb_*.vh
BASE=$O/base
(cd fpga && $PY scope/verify/chip/mk_map_vh.py "$ABS/$BASE")
# the hard blocks with a time step of 1 fs: link_clk at 100 ppm off is 0.4 ps longer per period
sed 's|^`timescale 1ns/1ps|`timescale 1ns/1fs|' toolchain/sim/eg4_prims.v > $BASE/eg4_prims_fs.v
grep -q '^`timescale 1ns/1fs' $BASE/eg4_prims_fs.v
dut() { (cd "$2" && $PY -m scope.emit chip "$ABS/$3"); }
sim() {
  ivl -g2005 -s tb -I "$2" -I $V -o "$O/$3.vvp" $V/tb_$B.v "$2/chip.v" $V/eg4_iddrx2_sim.v \
    toolchain/sim/eg4_logic_sim.v "$2/eg4_prims_fs.v" || { echo "void run ($3): iverilog failed" >&2; return 0; }
  run_vvp "$O/$3.vvp" "$3"
}
damages_only
good product; SOK=$OK; SBAD=$BAD
damages
mkdir -p $O/synth; cp $O/good_product/chip.v $O/synth/hds2102_ls_fpga.v
synth $O/synth hds2102_ls_fpga
simok "$SOK" "$SBAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$SOK/$SBAD dmg=$DMG"
