#!/bin/sh
# The pinned prjeagle.bitgen still writes the bytes of a known image: the stored routed.json of one build of our design
# (toolchain/package/bitgen_golden/, sums in golden.txt) must give byte-identical images:
#   (a) bitgen alone: the stored params_own.json -> raw_fpga_bin (isolates a bitgen change)
#   (b) bitgen + header: the params of toolchain/bitstream/hds307s_header.py as it is now -> shipped_fpga_bin (isolates a header change)
#   sh toolchain/package/bitgen_golden.sh OUTDIR META     (cwd: the directory that holds fpga/; OUTDIR = fresh dir; META = eg4x20_meta.json of the chip
#   database of the run that is checked, any fork's: the image sums judge it; ~10 s; image_gates.sh calls it)
# Exit 0 = both identical; else "PKG FAIL: bitgen golden ..." with the first differing byte offsets.
set -e
O=$1; META=$2; G=toolchain/package/bitgen_golden; T=toolchain/nextpnr_eg4
[ -n "$O" ] && [ ! -e "$O" ] && [ -f "$META" ] || { echo "PKG FAIL: bitgen golden: OUTDIR missing or not fresh ($O), or no META ($META)"; exit 1; }
mkdir -p $O/a $O/b
gv() { sed -n "s/^$1 \([0-9a-f]*\).*/\1/p" $G/golden.txt; }
chk() { [ "$(sha256sum $2 | cut -d' ' -f1)" = "$(gv $1)" ] || { echo "PKG FAIL: bitgen golden input $2 sha != golden.txt $1"; exit 1; }; }
# Python unpacks it: the tools container of the pipeline has no xz program
python3 -I -c 'import lzma, shutil, sys; shutil.copyfileobj(lzma.open(sys.argv[1]), open(sys.argv[2], "wb"))' $G/routed.json.xz $O/routed.json
chk routed_json $O/routed.json; chk pads_json $G/pads.json; chk params_own_json $G/params_own.json
. toolchain/prjeagle_env.sh || exit 1   # the pinned prjeagle: PYTHONPATH, PRJEAGLE_DB = its chip database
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
echo "PKG bitgen golden PASS: pinned prjeagle.bitgen reproduces the golden image (raw $(gv raw_fpga_bin | cut -c1-12), shipped $(gv shipped_fpga_bin | cut -c1-12))"
