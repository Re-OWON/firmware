#!/usr/bin/env bash
# Front end (ADC arithmetic, element former, hi-res, acquisition low-pass): testbench, damages, quick synthesis.
# Variants: main = the full testbench; short = without its long hi-res rows (+short), used by the damages, which all fail
# before those rows. Damages that must be caught: damages.tsv. Checks per undamaged run: checks.tsv. Exit 0 only when the
# last line is `VERDICT frontend PASS ...` (format: fpga/verify/README.md). Run from the directory that holds fpga/ and
# toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/verify/frontend/verify.sh
set -e
B=frontend; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full
. fpga/verify/lib.sh; . fpga/verify/damage.sh
# fields.vh: offsets of the settings record fields that the testbench drives
(cd fpga && $PY -m hds307s.emit $B "$ABS/$O/full" && $PY verify/native/mk_fields_vh.py $B > "$ABS/$O/full/fields.vh")
dut() { (cd "$2" && $PY -m hds307s.emit $B "$ABS/$3"); }
sim() {
  case $1 in short) VVP_ARGS=+short ;; *) VVP_ARGS= ;; esac
  run_tb $V/tb_$B.v "$3" "$2/$B.v" "-I $2"
}
good main; SOK=$OK; SBAD=$BAD
damages
synth $O/full $B
simok "$SOK" "$SBAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$SOK/$SBAD dmg=$DMG"
