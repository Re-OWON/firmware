#!/bin/bash
# Record model (docs/47-record-contract.md): its self-test. Build host, cwd = hds307s/:
#   AMARANTH_PY=<python with amaranth> bash fpga/verify/model/verify.sh
# One row per rule of the contract (section 10.1) with the contract's rules, then once more for each of its rules switched off:
# the row must fail (selftest.py). The model against the blocks (the vectors of replay.py / readers.py) is run by the verify.sh
# of record_writer, record_capture, slot_manager, readout and xy; the recorder of the first design, its traces and compare.py
# are gone. The log is in $O/selftest.log. Last line:
#   VERDICT model PASS selftest=<ok>/<bad> ...
set -e
B=model; O=fpga/build/verify_$B; mkdir -p $O
. fpga/verify/lib.sh   # PY, verdict
PYTHONPATH=fpga $PY fpga/verify/model/selftest.py > $O/selftest.log 2>&1 || true
tail -3 $O/selftest.log
RES=$(sed -n 's/^RESULT model ok=\([0-9]*\) bad=\([0-9]*\)$/\1\/\2/p' $O/selftest.log | tail -1)
case "$RES" in 0/* | "") R=FAIL ;; */0) R=PASS ;; *) R=FAIL ;; esac
LUT=0 FF=0 BRAM=0 B32K=0 MULT=0 DEPTH=0 SYNF=   # nothing is synthesized here
verdict $R "selftest=${RES:-none}"
