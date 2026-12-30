#!/bin/bash
# Self-test of emit_pair_sums.sh with a stand-in emitter (no Amaranth). Reads: that script. Writes:
# a fresh mktemp -d under $TMPDIR. The stand-in models `$PY -m scope.emit <target> <outdir>`
# (emit_pair_sums.sh): <outdir>/<target>.v, rc 1 for the target in FAIL_T.
# Prints SELFTEST PASS|FAIL; exit 0 = PASS. Cases: all emit (rc 0, DONE), one target fails in both
# trees (rc 1, no DONE), a DIR that holds out_a (rc 2).
#   bash fpga/common/verify/emit_pair_sums_selftest.sh        (cwd = the project directory)
[ $# = 0 ] || { echo "usage: $0 (no argument)"; exit 2; }
S=$PWD/fpga/common/verify/emit_pair_sums.sh
T=$(mktemp -d "${TMPDIR:-/tmp}/emitpairtest.XXXXXX")
printf '#!/usr/bin/env bash\n[ "$3" = "$FAIL_T" ] && exit 1\necho "module $3;" > "$4/$3.v"\n' > $T/fakepy; chmod +x $T/fakepy
tree() { mkdir -p $T/$1/a/fpga $T/$1/b/fpga; echo A > $T/$1/a/COMMIT; echo B > $T/$1/b/COMMIT; }
tree ok; tree fail
AMARANTH_PY=$T/fakepy bash $S $T/ok > $T/ok.txt 2>&1; R1=$?
FAIL_T=gen AMARANTH_PY=$T/fakepy bash $S $T/fail > $T/fail.txt 2>&1; R2=$?
AMARANTH_PY=$T/fakepy bash $S $T/fail > $T/again.txt 2>&1; R3=$?
if [ $R1 = 0 ] && grep -q '^EMIT_PAIR DONE' $T/ok.txt && [ $R2 = 1 ] && ! grep -q '^EMIT_PAIR DONE' $T/fail.txt \
   && grep -q '^EMITFAIL a gen' $T/fail.txt && [ $R3 = 2 ]; then echo "SELFTEST PASS ($T)"; else echo "SELFTEST FAIL rc $R1 $R2 $R3 ($T)"; exit 1; fi
