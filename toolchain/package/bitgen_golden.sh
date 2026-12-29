#!/bin/sh
# [top] BITGEN-GOLDEN (V3613, RTL-IMAGE-A ni6 review F4/D7): the pinned prjeagle.bitgen (+ hds307s_header.py) on the stored routed.json of the
# golden image (toolchain/package/bitgen_golden/, golden.txt = the sha pins) must give byte-identical images:
#   (a) bitgen alone: stored params_own.json -> raw fpga.bin of the golden run (isolates a bitgen change)
#   (b) bitgen + header: params from the current hds307s_header.py -> the shipped ni5.fpga.bin (persist bit; isolates a header change)
#   sh toolchain/package/bitgen_golden.sh OUTDIR     (cwd hds307s/, gf python3; OUTDIR = fresh dir; ~10 s; s7pkg.sh calls it)
# Exit 0 = both identical; else "PKG FAIL: bitgen golden ..." with the first differing byte offsets.
set -e
O=$1; G=toolchain/package/bitgen_golden; T=toolchain/nextpnr_eg4
[ -n "$O" ] && [ ! -e "$O" ] || { echo "PKG FAIL: bitgen golden: OUTDIR missing or not fresh ($O)"; exit 1; }
mkdir -p $O/a $O/b
gv() { sed -n "s/^$1 \([0-9a-f]*\).*/\1/p" $G/golden.txt; }
chk() { [ "$(sha256sum $2 | cut -d' ' -f1)" = "$(gv $1)" ] || { echo "PKG FAIL: bitgen golden input $2 sha != golden.txt $1"; exit 1; }; }
xz -dc $G/routed.json.xz > $O/routed.json; chk routed_json $O/routed.json; chk pads_json $G/pads.json; chk params_own_json $G/params_own.json
META=toolchain/ext/nextpnr-eg4/snap/db-f92h2/eg4x20_meta.json; chk meta_json $META
. toolchain/prjeagle_env.sh || exit 1   # TF-D17: the PINNED prjeagle (PYTHONPATH, PRJEAGLE_DB = its chip db)
DB_DIR=$PRJEAGLE_DB
python3 -m prjeagle.bitgen $O/routed.json $META $DB_DIR $G/params_own.json - $O/a --pads $G/pads.json > $O/a/bitgen.log
python3 toolchain/bitstream/hds307s_header.py $O/params_cur.json > $O/b/header.log
python3 -m prjeagle.bitgen $O/routed.json $META $DB_DIR $O/params_cur.json - $O/b --pads $G/pads.json > $O/b/bitgen.log
rm -f $O/routed.json
# the golden bin itself is not stored (780 KB), only its sha: on a mismatch the differing bytes are not known against the golden, so print a/b diff + shas
for X in "a raw_fpga_bin" "b shipped_fpga_bin"; do
  set -- $X; s=$(sha256sum $O/$1/fpga.bin | cut -d' ' -f1)
  [ "$s" = "$(gv $2)" ] || { echo "PKG FAIL: bitgen golden ($1): $O/$1/fpga.bin sha256 $s != golden.txt $2 $(gv $2)"
    [ "$1" = b ] && echo "  a vs b differing bytes (expected 3 = cfg1 + CRC): $(cmp -l $O/a/fpga.bin $O/b/fpga.bin | wc -l)"; exit 1; }
done
echo "PKG bitgen golden PASS: pinned prjeagle.bitgen reproduces the golden ni5 image (raw $(gv raw_fpga_bin | cut -c1-12), shipped $(gv shipped_fpga_bin | cut -c1-12))"
