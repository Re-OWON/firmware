#!/usr/bin/env bash
# Readout with the recorder and the sample store, wired as in top.py (no block is modelled): testbench, damages, quick
# synthesis of the readout.
#   main      every row group; damages of the readout
#   arm_stop  row group AR only (+rows takes a hexadecimal mask): an arm or run/hold command in every read-out state
#   cmd_sweep row group CL only: a take, release or re-window command in every clock of a window load
#   recorder  every row group; damages of the recorder against the undamaged readout
# Damages that must be caught: damages.tsv. Checks per undamaged run: checks.tsv. Exit 0 only when the last line is
# `VERDICT readout PASS ...` (format: fpga/verify/README.md). Run from the directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/verify/readout/verify.sh
set -e
B=readout; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full
. fpga/verify/lib.sh; . fpga/verify/damage.sh
for m in readout recorder store; do (cd fpga && $PY -m hds307s.emit $m "$ABS/$O/full"); done
# offsets of the settings record fields that the testbench drives: fields.vh = the readout's, fields_rec.vh = the
# recorder's with the prefix R (RF_* on rset, RS_*)
(cd fpga && $PY verify/native/mk_fields_vh.py $B > "$ABS/$O/full/fields.vh" &&
  $PY verify/native/mk_fields_vh.py recorder --prefix R --vec rset > "$ABS/$O/full/fields_rec.vh")
# only one block comes from the damaged package: a fault in a shared file (iface.py) must not cancel out in the partner
dut() { local m=$B; [ "$1" != recorder ] || m=recorder; (cd "$2" && $PY -m hds307s.emit $m "$ABS/$3"); }
sim() {
  VVP_ARGS=; [ "$1" != arm_stop ] || VVP_ARGS=+rows=100
  [ "$1" != cmd_sweep ] || VVP_ARGS=+rows=200
  run_tb $V/tb_$B.v "$3" "$2/readout.v $2/store.v $2/recorder.v" "-I $2"
}
R=PASS
good arm_stop; simok "$OK" "$BAD" || R=FAIL
good cmd_sweep; simok "$OK" "$BAD" || R=FAIL
good recorder; simok "$OK" "$BAD" || R=FAIL
good main;     simok "$OK" "$BAD" || R=FAIL; SIM=$OK/$BAD
damages; [ "$DMG_OK" = 1 ] || R=FAIL
synth $O/full $B
verdict $R "sim=$SIM dmg=$DMG"
