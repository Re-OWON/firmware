#!/bin/bash
# Builds lvds_pads.v with the flow of the product (flow_build.sh, seed 1) and compares the pads (cwd = the tree root):
#   bash fpga/boards/lvds_pads/build.sh OUTDIR [REFERENCE_FRAMES]
# Reads the tools of toolchain/ext, as pnr.sh. OUTDIR must be new; it gets all files of the run. REFERENCE_FRAMES =
# frames.bin of the image to compare with (output of prjeagle.unpack); without it only the pad table is checked.
# Exit code 0 = built and no difference, 1 = a step failed or a pad differs, 2 = usage. No timing analysis: there is
# no delay data for these pads.
set -u
[ $# = 1 ] || [ $# = 2 ] || { sed -n '3,7p' "$0"; exit 2; }
O=$1; REF=${2:-}
[ ! -e "$O" ] || { echo "lvds_pads: $O exists"; exit 2; }
[ -z "$REF" ] || [ -f "$REF" ] || { echo "lvds_pads: no file $REF"; exit 2; }
mkdir -p "$O" fpga/build/pnr/hdssim || exit 1
export HDS_BOARD=lvds_pads HDS_IMAGE=pads
. toolchain/prjeagle_env.sh || exit 1
. toolchain/timing_tables.sh || exit 1
. toolchain/nextpnr_eg4/yosys_fork.sh
. fpga/common/flow/fork.sh
FORK=$(fork_default); fork_resolve "$FORK" || exit 1
SNAP=toolchain/ext/nextpnr-eg4/snap
export NPNR=$PWD/$SNAP/$BIN DB=$SNAP/$DBN/chipdb-eg4x20.bin META=$SNAP/$DBN/eg4x20_meta.json YOSYS ABC=$YOSYS_ABC
export PNR_NL=$(fork_get "$FORK" nl) PNR_LUT= EG4_RIPPLE_SLICE=l
case "$TAR" in fork-version=*) export NPNR_EXPECT_VERSION=${TAR#fork-version=};; esac
python3 -m prjeagle.uarch_timing "$PRJEAGLE_DB" "$META" "$IOPATH_JSON" "$CHECKS_JSON" -o "$O/td_timing.txt" > "$O/td_timing.log" \
  || { tail -3 "$O/td_timing.log"; exit 1; }
export NPNR_ARGS="--seed 1 -o td_timing=$O/td_timing.txt"
bash fpga/common/flow/flow_build.sh fpga/boards/lvds_pads/lvds_pads.v "$O" lvds_pads || { echo "lvds_pads: FAILED flow_build.sh"; exit 1; }
rc=0
python3 fpga/common/flow/pad_table_check.py "$O/decoded.json" || rc=1
[ -z "$REF" ] || python3 fpga/boards/lvds_pads/pad_bits.py "$O/dump/frames.bin" "$REF" || rc=1
exit $rc
