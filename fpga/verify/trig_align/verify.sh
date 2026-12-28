#!/usr/bin/env bash
# Front end and trigger together (docs/47 section 1): the emitted front end and the emitted trigger
# connected by `raw` (emit_tb.py), one testbench (tb_trig_align.v): at every event the distance d =
# trig.idx - newest rec idx lies in [-LATENCY, TRIG_AHEAD], equals the value that the two latencies
# give, and trig.idx is the idx of the first rec element that holds the new value. Damages that must
# be caught: damages.tsv. Checks per undamaged run: checks.tsv. Exit 0 only when the last line is
# `VERDICT trig_align PASS ...` (format: fpga/verify/README.md). Run from the directory that holds
# fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/verify/trig_align/verify.sh
set -e
B=trig_align; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full
. fpga/verify/lib.sh; . fpga/verify/damage.sh
python3 -I fpga/verify/check_names.py $V/damages.tsv main $V/tb_$B.v
# fields.vh: settings record of the front end (+ Commands); tfields.vh: settings record of the
# trigger (prefix T, vector tset)
(cd fpga && $PY verify/native/mk_fields_vh.py frontend > "$ABS/$O/full/fields.vh" &&
  $PY verify/native/mk_fields_vh.py trigger --prefix T --vec tset > "$ABS/$O/full/tfields.vh" &&
  $PY "$ABS/$V/emit_tb.py" "$ABS/$O/full")
dut() { (cd "$2" && $PY "$ABS/$V/emit_tb.py" "$ABS/$3"); }
sim() { run_tb $V/tb_$B.v "$3" "$2/$B.v" "-I $2"; }
good main; SOK=$OK; SBAD=$BAD
damages
synth $O/full $B
simok "$SOK" "$SBAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$SOK/$SBAD dmg=$DMG"
