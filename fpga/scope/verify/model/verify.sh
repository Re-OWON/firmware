#!/bin/bash
# Record model (docs/developer/47-record-contract.md): its self-test, and a check that
# mcu/testdata/take_vectors.txt is what take_vectors.py writes. cwd = the tree root:
#   AMARANTH_PY=<python with amaranth> bash fpga/scope/verify/model/verify.sh
# Rows and faults: `fpga/scope/verify/model/README.md`, "Rows to have in the self-test"; checks.tsv pins
# the number of runs. The blocks are compared with the model by their own verify.sh (replay.py,
# readers.py). The log is in $O/selftest.log. Last line:
#   VERDICT model PASS selftest=<ok>/<bad> ...
set -e
B=model; O=fpga/build/verify_$B; V=fpga/scope/verify/$B; mkdir -p $O
. fpga/common/verify/lib.sh   # PY, verdict, expect_checks, simok
PYTHONPATH=fpga $PY $V/selftest.py > $O/selftest.log 2>&1 || true
grep '^BAD' $O/selftest.log || true
OK=; BAD=
read -r OK BAD <<< "$(sed -n 's/^RESULT model ok=\([0-9]*\) bad=\([0-9]*\)$/\1 \2/p' $O/selftest.log | tail -1)" || true
read -r OK BAD <<< "$(expect_checks selftest "$OK" "$BAD")" || true
simok "$OK" "$BAD" && R=PASS || R=FAIL
# the firmware's host tests replay the vectors: the file in the tree must be what the model writes
# now
PYTHONPATH=fpga $PY $V/take_vectors.py $O/take_vectors.txt >> $O/selftest.log 2>&1 && cmp $O/take_vectors.txt mcu/testdata/take_vectors.txt || { echo "BAD take_vectors.txt is not current: run take_vectors.py"; R=FAIL; }
LUT=0 FF=0 BRAM=0 B32K=0 MULT=0 DEPTH=0 SYNF=   # nothing is synthesized here
verdict $R "selftest=${OK:-none}/${BAD:-none}"
