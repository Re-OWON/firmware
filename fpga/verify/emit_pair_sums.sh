#!/bin/bash
# [main] RTL-IMAGE-A review D1 (12-17): emitted-RTL identity of two image commits, product variant, one host + venv.
# Input: fpga/emitpair/{a,b}/{fpga,toolchain} = `git archive <commit> hds307s/fpga hds307s/toolchain/amaranth_pin.txt` trees (made on the
# desktop, pushed with -i fpga/emitpair). Emits every target of hds307s.emit (11 blocks, resample, top, chip) in each
# tree with the pinned Amaranth fork (its text does not depend on the hash seed) and prints one 'SAME|DIFF <file>' line per target, then EMIT_PAIR DONE.
#   toolchain/gf.sh run -j -n NAME -i fpga/emitpair -- bash fpga/verify/emit_pair_sums.sh
set -e
P=$PWD/fpga/emitpair
PY=${AMARANTH_PY:-python3}
T="frontend trigger recorder store readout stats compose gen fectl facade xy resample top chip"
for s in a b; do
  mkdir -p $P/out_$s
  for t in $T; do (cd $P/$s/fpga && env -u HDS_BUILD $PY -m hds307s.emit $t $P/out_$s > /dev/null) || echo "EMITFAIL $s $t"; done
  (cd $P/out_$s && sha256sum *.v > ../sums_$s.txt)
done
cat $P/a/COMMIT $P/b/COMMIT
for f in $(cd $P/out_b && ls *.v) $(cd $P/out_a && ls *.v); do echo $f; done | sort -u | while read f; do
  if cmp -s $P/out_a/$f $P/out_b/$f; then echo "SAME $f"; else echo "DIFF $f"; fi
done
echo EMIT_PAIR DONE
