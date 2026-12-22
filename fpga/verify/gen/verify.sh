#!/usr/bin/env bash
# Signal generator (table upload, gain, burst gate, noise, band PWMs): testbench, sweep of the DAC clock phase, damages,
# quick synthesis.
# Variants: main = the full testbench, DAC clock at its own rate; quick = without the long burst rows (+QUICK);
# phase_<ns> = quick with the DAC clock at the core rate, shifted by <ns>: 16 phases over one core period, all must pass.
# Damages that must be caught: damages.tsv. Checks per undamaged run: checks.tsv. Exit 0 only when the last line is
# `VERDICT gen PASS ...` (format: fpga/verify/README.md). Run from the directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/verify/gen/verify.sh
set -e
B=gen; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full
. fpga/verify/lib.sh; . fpga/verify/damage.sh
# fields.vh: offsets of the settings record fields that the testbench drives
(cd fpga && $PY -m hds307s.emit $B "$ABS/$O/full" && $PY verify/native/mk_fields_vh.py $B > "$ABS/$O/full/fields.vh")
dut() { (cd "$2" && $PY -m hds307s.emit $B "$ABS/$3"); }
sim() {
  case $1 in
    phase_*) VVP_ARGS="+QUICK +DAC_HALF=4 +DAC_PHASE=${1#phase_}" ;;
    quick) VVP_ARGS=+QUICK ;;
    *) VVP_ARGS= ;;
  esac
  run_tb $V/tb_$B.v "$3" "$2/$B.v" "-I $2"
}
good main; SOK=$OK; SBAD=$BAD
for ph in 0 0.5 1 1.5 2 2.5 3 3.5 4 4.5 5 5.5 6 6.5 7 7.5; do
  good phase_$ph; simok "$OK" "$BAD" || SBAD=$((SBAD + 1))   # a phase that fails or gives no result is one more bad
done
damages
synth $O/full $B
simok "$SOK" "$SBAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$SOK/$SBAD dmg=$DMG"
