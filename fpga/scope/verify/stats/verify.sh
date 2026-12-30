#!/usr/bin/env bash
# Streaming statistics (frequency counters on both channels): testbench on the emitted block, damages,
# quick synthesis. Damages that must be caught: damages.tsv. Checks per undamaged run: checks.tsv.
# Exit 0 only when the last line is `VERDICT stats PASS ...` (format: fpga/common/verify/README.md). Run
# from the directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/scope/verify/stats/verify.sh [undamaged | damages]
set -e
B=stats; O=fpga/build/verify_$B; V=fpga/scope/verify/$B; mkdir -p $O/full
. fpga/common/verify/lib.sh; . fpga/common/verify/damage.sh
python3 -I fpga/common/verify/check_names.py $V/damages.tsv main $V/tb_$B.v
# fields.vh: offsets of the settings record fields that the testbench drives
(cd fpga && $PY -m scope.emit $B "$ABS/$O/full" && $PY scope/verify/native/mk_fields_vh.py $B > "$ABS/$O/full/fields.vh")
dut() { (cd "$2" && $PY -m scope.emit $B "$ABS/$3"); }
sim() { run_tb $V/tb_$B.v "$3" "$2/$B.v" "-I $2"; }
damages_only
good main; SOK=$OK; SBAD=$BAD
damages
synth $O/full $B
simok "$SOK" "$SBAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$SOK/$SBAD dmg=$DMG"
