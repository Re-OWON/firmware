#!/bin/bash
# Emitted-RTL identity of two image commits, product variant, one host + venv.
# Input: DIR/{a,b}/{fpga,toolchain} = `git archive <commit> fpga toolchain/amaranth_pin.txt` trees
# and a file COMMIT in a and in b. Without DIR the script makes a fresh directory under $TMPDIR,
# prints its path and stops: fill it, then run again with it. Emits the targets of $T (11 blocks,
# top, chip; not prefetch, lowpass, record_capture, record_writer, slot_manager, segment_table)
# with the pinned Amaranth fork, prints one 'SAME|DIFF <file>' line per file, then EMIT_PAIR DONE.
# Exit 0 only after DONE; EMITFAIL = exit 1, no DONE; a DIR with out_a / out_b is refused (exit 2).
#   bash fpga/common/verify/emit_pair_sums.sh [DIR]     (cwd = the project directory)
set -e
if [ $# = 0 ]; then
  P=$(mktemp -d "${TMPDIR:-/tmp}/emitpair.XXXXXX"); mkdir "$P/a" "$P/b"
  echo "empty pair directory: $P (put the two trees into a and b, then: $0 $P)"; exit 2
fi
P=$(cd "$1" && pwd)
[ -f "$P/a/COMMIT" ] && [ -f "$P/b/COMMIT" ] || { echo "$P: no a/COMMIT or b/COMMIT"; exit 2; }
PY=${AMARANTH_PY:-python3}
T="frontend trigger recorder store readout stats compose gen fectl facade xy top chip"
FAIL=0
for s in a b; do
  mkdir $P/out_$s || { echo "$P/out_$s exists: use a fresh DIR"; exit 2; }
  for t in $T; do (cd $P/$s/fpga && env -u HDS_BUILD $PY -m scope.emit $t $P/out_$s > /dev/null) || { echo "EMITFAIL $s $t"; FAIL=1; }; done
  (cd $P/out_$s && sha256sum *.v > ../sums_$s.txt)
done
cat $P/a/COMMIT $P/b/COMMIT
for f in $(cd $P/out_b && ls *.v) $(cd $P/out_a && ls *.v); do echo $f; done | sort -u | while read f; do
  if cmp -s $P/out_a/$f $P/out_b/$f; then echo "SAME $f"; else echo "DIFF $f"; fi
done
[ $FAIL = 0 ] || { echo "EMIT_PAIR FAILED: a target did not emit"; exit 1; }
echo EMIT_PAIR DONE
