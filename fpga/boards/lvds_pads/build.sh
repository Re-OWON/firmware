#!/bin/bash
# Builds lvds_pads.v with the flow of the product (flow_build.sh), runs its PLL rules (pll_post.py) and compares the pads (cwd = the tree root):
#   [FORK=ID] [PRJ_NEW=DIR] bash fpga/boards/lvds_pads/build.sh OUTDIR REFERENCE_FRAMES [SEED]
#   [FORK=ID] [PRJ_NEW=DIR] bash fpga/boards/lvds_pads/build.sh OUTDIR --table-only [SEED]
# HDS_BOARD=lvds_pads_2202: with the clocks of the HDS2202 board; not set or lvds_pads: of the HDS2102 board.
# SEED of the placement, default 1. The last part of OUTDIR names the run: it must differ between runs side by side.
# Reads the tools of toolchain/ext, as pnr.sh; FORK = row of fpga/common/flow/forks.tsv, default the default row (the
# 1:4 input registers need 8520994n5 or later, their delays 8520994n7). PRJ_NEW: see fpga/common/flow/tables.sh.
# OUTDIR must be new; it gets all files of the run. REFERENCE_FRAMES = the bits of the FPGA
# image 6B9C037A (docs/reverse-engineering/devices/firmware.md), not in this repository; from its fpga.bin:
#   . toolchain/prjeagle_env.sh; python3 -m prjeagle.bitfile FPGA.bin --dump DIR   (writes its frames.bin)
# pad_bits.py checks its sha256. --table-only: only the pad table is checked, no pad bit is proven.
# Exit code 0 = built and no difference, 1 = a step failed, a PLL rule failed or a pad differs, 2 = usage, no or a wrong reference.
# The timing report with the pads, and the delays the tables lack: timing.sh.
set -u
usage() { sed -n '3,4p' "$0"; exit 2; }
[ $# = 2 ] || [ $# = 3 ] || usage
O=$1; REF=$2; SEED=${3:-1}; NAME=$(basename "$O")
case "$SEED" in ""|*[!0-9]*) usage;; esac
export HDS_BOARD=${HDS_BOARD:-lvds_pads} HDS_IMAGE=pads
# the part of the board out of each `ifdef of lvds_pads.v: const_reg_check.py reads the source without a preprocessor
case "$HDS_BOARD" in
  lvds_pads) set -- -e '/^`ifdef HDS2202$/,/^`else$/d' -e '/^`endif$/d';;
  lvds_pads_2202) set -- -e '/^`else$/,/^`endif$/d' -e '/^`ifdef HDS2202$/d';;
  *) usage;;
esac
[ ! -e "$O" ] || { echo "lvds_pads: $O exists"; exit 2; }
case "$REF" in
  --table-only) REF=;;
  -*) usage;;
  *) python3 fpga/boards/lvds_pads/pad_bits.py --check-reference "$REF" || exit 2;;
esac
mkdir -p "$O" fpga/build/pnr/hdssim || exit 1
. fpga/common/flow/tables.sh || exit 1
. toolchain/nextpnr_eg4/yosys_fork.sh
. fpga/common/flow/fork.sh
FORK=${FORK:-$(fork_default)}; fork_resolve "$FORK" || exit 1
SNAP=toolchain/ext/nextpnr-eg4/snap
export NPNR=$PWD/$SNAP/$BIN DB=$SNAP/$DBN/chipdb-eg4x20.bin META=$SNAP/$DBN/eg4x20_meta.json YOSYS ABC=$YOSYS_ABC
export PNR_NL=$(fork_get "$FORK" nl) PNR_LUT= EG4_RIPPLE_SLICE=l
case "$TAR" in fork-version=*) export NPNR_EXPECT_VERSION=${TAR#fork-version=};; esac
python3 -m prjeagle.uarch_timing "$PRJEAGLE_DB" "$META" "$IOPATH_JSON" "$CHECKS_JSON" -o "$O/td_timing.txt" > "$O/td_timing.log" \
  || { tail -3 "$O/td_timing.log"; exit 1; }
python3 fpga/boards/lvds_pads/clocks_test.py || exit 1
sed "$@" fpga/boards/lvds_pads/lvds_pads.v > "$O/$HDS_BOARD.v" || exit 1
(cd fpga && python3 -m common.clock_table sdc) > "$O/clocks.sdc" || exit 1
export NPNR_ARGS="--sdc $O/clocks.sdc --seed $SEED -o td_timing=$O/td_timing.txt"
bash fpga/common/flow/flow_build.sh "$O/$HDS_BOARD.v" "$O" "$NAME" || { echo "lvds_pads: FAILED flow_build.sh"; exit 1; }
rc=0
cp "fpga/build/pnr/hdssim/hds_$NAME.v" "$O/hds.v" || exit 1
python3 -m prjeagle.sta.sdf --db "$PRJEAGLE_DB" write "$O/tiles/decoded.json" "$O/hds.v" --iop "$IOPATH_JSON" --checks "$CHECKS_JSON" \
  -o "$O/dec.sdf" > "$O/dec_sdf.log" 2>&1 || { tail -3 "$O/dec_sdf.log"; rc=1; }
python3 fpga/common/flow/pll_post.py "$O" "$NAME" "$META" > "$O/pll_post.txt" 2>&1 || rc=1
cat "$O/pll_post.txt"
python3 fpga/common/flow/pad_table_check.py "$O/decoded.json" || rc=1
if [ -n "$REF" ]; then
  python3 fpga/boards/lvds_pads/pad_bits.py "$O/dump/frames.bin" "$REF" || rc=1
else
  echo "lvds_pads: pad bits NOT compared (--table-only)"
fi
exit $rc
