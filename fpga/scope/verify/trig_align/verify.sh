#!/usr/bin/env bash
# Front end and trigger together: the emitted front end and the emitted trigger connected by `raw`
# (emit_tb.py), one testbench (tb_trig_align.v; what it checks: fpga/scope/verify/trig_align/README.md),
# damages (damages.tsv), quick synthesis. Checks per undamaged run: checks.tsv. Exit 0 only when the
# last line is `VERDICT trig_align PASS ...` (format: fpga/common/verify/README.md). Run from the directory
# that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/scope/verify/trig_align/verify.sh [undamaged | damages]
set -e
B=trig_align; O=fpga/build/verify_$B; V=fpga/scope/verify/$B; mkdir -p $O/full
. fpga/common/verify/lib.sh; . fpga/common/verify/damage.sh
python3 -I fpga/common/verify/check_names.py $V/damages.tsv main $V/tb_$B.v
# fields.vh: settings record of the front end (+ Commands); tfields.vh: settings record of the
# trigger (prefix T, vector tset)
(cd fpga && $PY scope/verify/native/mk_fields_vh.py frontend > "$ABS/$O/full/fields.vh" &&
  $PY scope/verify/native/mk_fields_vh.py trigger --prefix T --vec tset > "$ABS/$O/full/tfields.vh" &&
  $PY "$ABS/$V/emit_tb.py" "$ABS/$O/full")
dut() { (cd "$2" && $PY "$ABS/$V/emit_tb.py" "$ABS/$3"); }
sim() { run_tb $V/tb_$B.v "$3" "$2/$B.v" "-I $2"; }
damages_only
good main; SOK=$OK; SBAD=$BAD
damages
synth $O/full $B
simok "$SOK" "$SBAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$SOK/$SBAD dmg=$DMG"
