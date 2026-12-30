#!/usr/bin/env bash
# Record capture = slot manager, record writer and segment table connected: every output in every
# clock against the record model (docs/developer/47-record-contract.md; bench: ../model/replay.py,
# tb_replay.v). Only the outer ports are driven and compared; the port rules watch the signals
# between manager and writer. Damages, quick synthesis. Damages that must be caught: damages.tsv.
# Checks per undamaged run: checks.tsv. Exit 0 only when the last line is
# `VERDICT record_capture PASS ...` (format: fpga/common/verify/README.md). Run from the
# directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/scope/verify/record_capture/verify.sh [undamaged | damages]
set -e
B=record_capture; O=fpga/build/verify_$B; V=fpga/scope/verify/$B; mkdir -p $O/full
. fpga/common/verify/lib.sh; . fpga/common/verify/damage.sh
VEC=$(mktemp -d "$O/vectors.XXXXXX")   # one set for all runs: it does not depend on the design
$PY fpga/scope/verify/model/replay.py $B "$VEC" > $O/vectors.log; tail -1 $O/vectors.log
python3 -I fpga/common/verify/check_names.py $V/damages.tsv main "$VEC/ports.vh" fpga/scope/verify/model/tb_replay.v
VVP_ARGS="+vectors=$ABS/$VEC/bench.txt"
(cd fpga && $PY -m scope.emit $B "$ABS/$O/full")
dut() { (cd "$2" && $PY -m scope.emit $B "$ABS/$3"); }
sim() { run_tb fpga/scope/verify/model/tb_replay.v "$3" "$2/$B.v fpga/scope/verify/port_rules/port_rules.v" "-I $VEC"; }
damages_only
good main; SOK=$OK; SBAD=$BAD
damages
synth $O/full $B
simok "$SOK" "$SBAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$SOK/$SBAD dmg=$DMG"
