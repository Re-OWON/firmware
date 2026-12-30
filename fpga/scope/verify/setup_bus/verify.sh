#!/usr/bin/env bash
# Set-up buses of the LVDS board: testbench on the emitted block, damages, quick synthesis, and the
# recorded edges of bus S24: equal to s24_edges.txt, which the ADC model reads (cargo test -p lvds-adc).
# Damages that must be caught: damages.tsv. Checks per undamaged run: checks.tsv. Exit 0 only when
# the last line is `VERDICT setup_bus PASS ...` (format: fpga/common/verify/README.md). Run from the
# directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/scope/verify/setup_bus/verify.sh [undamaged | damages]
set -e
B=setup_bus; O=fpga/build/verify_$B; V=fpga/scope/verify/$B; mkdir -p $O/full
. fpga/common/verify/lib.sh; . fpga/common/verify/damage.sh
python3 -I fpga/common/verify/check_names.py $V/damages.tsv main $V/tb_$B.v
(cd fpga && $PY -m scope.emit $B "$ABS/$O/full")
dut() { (cd "$2" && $PY -m scope.emit $B "$ABS/$3"); }
sim() { run_tb $V/tb_$B.v "$3" "$2/$B.v"; }
damages_only
good main; SOK=$OK; SBAD=$BAD
EDGES=same
sed -n 's/^EDGE //p' $O/good_main.log 2> /dev/null | cmp $V/s24_edges.txt - || { EDGES=differ; echo "BAD edges of S24: $O/good_main.log is not $V/s24_edges.txt"; }
damages
synth $O/full $B
simok "$SOK" "$SBAD" && [ "$DMG_OK" = 1 ] && [ $EDGES = same ] && R=PASS || R=FAIL
verdict $R "sim=$SOK/$SBAD dmg=$DMG edges=$EDGES"
