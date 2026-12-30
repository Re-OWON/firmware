#!/usr/bin/env bash
# Signal generator (docs/developer/42-gen.md): arithmetic check (arith_check.py), testbench tb_gen.v, damages,
# quick synthesis. Variants: main = the full testbench; quick = without the long burst rows
# (+QUICK). Last line `VERDICT gen PASS|FAIL ...` and exit status: fpga/verify/README.md.
# Run from the directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/verify/gen/verify.sh [undamaged | damages]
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
damages_only
AR=FAIL; (cd fpga && $PY -m verify.gen.arith_check) && AR=PASS
good main; SOK=$OK; SBAD=$BAD
damages
synth $O/full $B
simok "$SOK" "$SBAD" && [ "$DMG_OK" = 1 ] && [ $AR = PASS ] && R=PASS || R=FAIL
verdict $R "sim=$SOK/$SBAD arith=$AR dmg=$DMG"
