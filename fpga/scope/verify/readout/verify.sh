#!/usr/bin/env bash
# Host read-out with the sample store: take port, window placement, `ready`, held record and every
# FIFO word against the host reader of the record model (docs/developer/47-record-contract.md, "Host
# read-out"; bench data: ../model/readers.py). Damages, quick synthesis. Damages that must be
# caught: damages.tsv. Checks per undamaged run: checks.tsv. Exit 0 only when the last line is
# `VERDICT readout PASS ...` (format: fpga/common/verify/README.md). Run from
# the directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/scope/verify/readout/verify.sh [undamaged | damages]
set -e
B=readout; O=fpga/build/verify_$B; V=fpga/scope/verify/$B; mkdir -p $O/full
. fpga/common/verify/lib.sh; . fpga/common/verify/damage.sh
VEC=$(mktemp -d "$O/vectors.XXXXXX")   # one set for all runs: it does not depend on the design
$PY fpga/scope/verify/model/readers.py $B "$VEC" > $O/vectors.log; tail -1 $O/vectors.log
VVP_ARGS="+dir=$ABS/$VEC"
python3 -I fpga/common/verify/check_names.py $V/damages.tsv main $V/tb_$B.v fpga/scope/verify/model/{reader_bench,fifo_reader}.vh
(cd fpga && for m in $B store; do $PY -m scope.emit $m "$ABS/$O/full"; done)
dut() { (cd "$2" && for m in $B store; do $PY -m scope.emit $m "$ABS/$3" || exit 1; done); }
sim() { run_tb $V/tb_$B.v "$3" "$2/$B.v $2/store.v" "-I $VEC -I fpga/scope/verify/model"; }
damages_only
good main; SOK=$OK; SBAD=$BAD
damages
synth $O/full $B
simok "$SOK" "$SBAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$SOK/$SBAD dmg=$DMG"
