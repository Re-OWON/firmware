#!/bin/bash
# Record model (docs/47-record-contract.md) against the recorder and read-out built today. Build host, cwd = hds307s/:
#   bash fpga/verify/model/verify.sh
# 1. self-test of the model and of the comparison; 2. the recorder bench in its three builds and the read-out bench, each
# with tap.v as a second top module that writes a trace; 3. compare.py on the four traces; 4. three faults per trace;
# 5. a wrong model: each switch of `Rules` off, one at a time, over the four traces (RULE_JOBS processes, default half of
# the threads). The list of differences is in $O/compare.log, the faults are in $O/damage.log, the switches in $O/rules.log.
# Last line; rules = switches caught / without evidence in the traces / all switches. A switch of EVIDENCE (compare.py)
# that is not caught any more fails the run:
#   VERDICT model PASS selftest=<ok>/0 toy=<ok>/0 compare=<ok>/0 dmg=<ok>/0 rules=<caught>/<without>/<total> ...
set -e
. fpga/verify/ivl.sh   # iverilog -> ivl
B=model; O=fpga/build/verify_$B; V=fpga/verify; mkdir -p $O/rec $O/deep $O/readout; ABS=$PWD
. fpga/verify/lib.sh   # PY, run_tb, verdict
(cd fpga && for b in recorder store readout; do $PY -m hds307s.emit $b $ABS/$O/rec; done
 $PY -m hds307s.emit recorder $ABS/$O/deep slots=1
 $PY verify/native/mk_fields_vh.py recorder > $ABS/$O/rec/fields.vh
 $PY verify/native/mk_fields_vh.py readout > $ABS/$O/readout/fields.vh
 $PY verify/native/mk_fields_vh.py recorder --prefix R --vec rset > $ABS/$O/readout/fields_rec.vh)

# trace NAME TB "SRCS" "iverilog args" -> $O/NAME.trace, closed only if the bench printed a RESULT line
trace() {
  local t=$O/$1.trace ok bad
  : > $t
  read ok bad <<< "$(VVP_ARGS="+trace=$ABS/$t" run_tb $2 $1 "$3 $V/model/tap.v" "$4")" || true
  echo "bench $1: ok=$ok bad=$bad, $(stat -c %s $t) bytes"
  [ -z "$ok" ] || echo "Z $ok $bad $(stat -c %s $t)" >> $t
}
# check LOG ARGS...: runs a Python program, shows its log, returns "ok/bad" of its RESULT line in RES; clears PASSED on a fault
PASSED=1
check() {
  local log=$O/$1; shift
  $PY "$@" > $log 2>&1 || PASSED=0
  cat $log
  RES=$(sed -n 's/^RESULT [a-z]* ok=\([0-9]*\) bad=\([0-9]*\)$/\1\/\2/p' $log | tail -1)
  case "$RES" in 0/*|"") PASSED=0;; */0) ;; *) PASSED=0;; esac
}
check selftest.log $V/model/selftest.py; SELF=$RES
check toy.log $V/model/compare.py --self-test; TOY=$RES
R=$V/recorder/tb_recorder.v
trace recorder $R "$O/rec/recorder.v $O/rec/store.v" "-I $O/rec"
trace recorder_deep $R "$O/deep/recorder.v $O/rec/store.v" "-I $O/rec -Ptb_recorder.SLOTS=1"
trace recorder_deeprt $R "$O/rec/recorder.v $O/rec/store.v" "-I $O/rec -Ptb_recorder.DEEPRT=1"
trace readout $V/readout/tb_readout.v "$O/rec/readout.v $O/rec/recorder.v $O/rec/store.v" "-I $O/readout -DTAP_READOUT"
T="$O/recorder.trace $O/recorder_deep.trace $O/recorder_deeprt.trace $O/readout.trace"
check compare.log $V/model/compare.py $T; CMP=$RES
check damage.log $V/model/compare.py --damage $T; DMG=$RES
check rules.log $V/model/compare.py --rules ${RULE_JOBS:+--jobs $RULE_JOBS} $T
RULES=$(sed -n 's/^RULES caught=\([0-9]*\) without=\([0-9]*\) total=\([0-9]*\)$/\1\/\2\/\3/p' $O/rules.log)
LUT=0 FF=0 BRAM=0 B32K=0 MULT=0 DEPTH=0 SYNF=   # nothing is synthesized here
[ $PASSED = 1 ] && R=PASS || R=FAIL
verdict $R "selftest=$SELF toy=$TOY compare=$CMP dmg=$DMG rules=$RULES"
[ $R = PASS ]
