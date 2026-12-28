#!/bin/bash
# Record model (docs/47-record-contract.md): its self-test. cwd = the tree root:
#   AMARANTH_PY=<python with amaranth> bash fpga/verify/model/verify.sh
# One row per rule of the contract (`fpga/verify/model/README.md`, "Rows to have in the self-test")
# with the contract's rules, then once more for each of its faults: the row must fail with the check
# named for the fault (selftest.py). Then the runs of all commands and requests, the random ones
# with a check of what they reach. The number of runs is pinned in checks.tsv. The model against the
# blocks is run by the verify.sh of record_writer, record_capture and slot_manager (replay.py) and
# of prefetch, readout and xy (readers.py). The log is in $O/selftest.log. Last line:
#   VERDICT model PASS selftest=<ok>/<bad> ...
set -e
B=model; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O
. fpga/verify/lib.sh   # PY, verdict, expect_checks, simok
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
