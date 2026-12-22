#!/usr/bin/env bash
# XY plane writer with the sample store: each plane is compared with a full-plane model; damages, quick synthesis.
# Damages that must be caught: damages.tsv. Checks per undamaged run: checks.tsv. Exit 0 only when the last line is
# `VERDICT xy PASS ...` (format: fpga/verify/README.md). Run from the directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/verify/xy/verify.sh
set -e
B=xy; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full
. fpga/verify/lib.sh; . fpga/verify/damage.sh
for m in xy store; do (cd fpga && $PY -m hds307s.emit $m "$ABS/$O/full"); done
dut() { (cd "$2" && $PY -m hds307s.emit $B "$ABS/$3"); }   # the store stays undamaged
sim() { run_tb $V/tb_$B.v "$3" "$2/$B.v $2/store.v"; }
good main; SOK=$OK; SBAD=$BAD
damages
synth $O/full $B
simok "$SOK" "$SBAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$SOK/$SBAD dmg=$DMG"
