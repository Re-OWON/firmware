#!/usr/bin/env bash
# Signal generator (table upload, interpolation, gain, burst gate, noise, band PWMs, DAC clock
# switch): arithmetic check,
# testbench, damages, quick synthesis.
# arith_check.py: the interpolation for every difference and weight, the period and the level of the
# noise. Variants: main = the full testbench; quick = without the long burst rows (+QUICK). Damages
# that must be caught: damages.tsv. Checks per undamaged run: checks.tsv. Exit 0 only when the last
# line is `VERDICT gen PASS ...` (format: fpga/verify/README.md). Run from the directory that holds
# fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/verify/gen/verify.sh
set -e
B=gen; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full
. fpga/verify/lib.sh; . fpga/verify/damage.sh
python3 -I fpga/verify/check_names.py $V/damages.tsv main,quick $V/tb_$B.v
# fields.vh: offsets of the settings record fields that the testbench drives
(cd fpga && $PY -m hds307s.emit $B "$ABS/$O/full" && $PY verify/native/mk_fields_vh.py $B > "$ABS/$O/full/fields.vh")
dut() { (cd "$2" && $PY -m hds307s.emit $B "$ABS/$3"); }
sim() {
  case $1 in quick) VVP_ARGS=+QUICK ;; *) VVP_ARGS= ;; esac
  run_tb $V/tb_$B.v "$3" "$2/$B.v" "-I $2"
}
AR=FAIL; (cd fpga && $PY -m verify.gen.arith_check) && AR=PASS
good main; SOK=$OK; SBAD=$BAD
damages
synth $O/full $B
simok "$SOK" "$SBAD" && [ "$DMG_OK" = 1 ] && [ $AR = PASS ] && R=PASS || R=FAIL
verdict $R "sim=$SOK/$SBAD arith=$AR dmg=$DMG"
