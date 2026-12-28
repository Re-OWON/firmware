#!/bin/bash
# Test of ff_init() of flow_build.sh: the REAL text of the function (cut out of the script, not a
# copy) runs under `set -e` with a stub for the checker (the checker of the constant registers, run
# with --init). The stub prints a crafted log and returns a crafted rc; the log lines model run_init
# of that checker (last line `FF-INIT-CHECK PASS|FAIL ...`; a `note:` line has the shape of the note
# lines of its log). Cases: PASS log without a note line (the one the checker prints with --init),
# PASS log with a note line, FAIL log. The build must go on after a PASS (marker line after the
# call) and stop after a FAIL with the log.
# Usage: bash fpga/verify/chip/flow_build_test.sh   (cwd anywhere; tmp dir via mktemp); last line flow_build_test: PASS|FAIL
H=$(cd "$(dirname "$0")" && pwd); T=$(mktemp -d); bad=0
sed -n '/^ff_init() {/,/^}/p' $H/flow_build.sh > $T/ff_init.sh
[ -s $T/ff_init.sh ] || { echo "flow_build_test: FAIL (no ff_init in flow_build.sh)"; exit 1; }
cat > $T/stub.py <<'P'
import os, sys
sys.stdout.write(open(os.environ['STUB_LOG']).read())
sys.exit(int(os.environ['STUB_RC']))
P
cat > $T/run.sh <<'P'
set -e
FFI=$STUB; EMIT=emit.v; W=$WDIR
. $FIN
ff_init
echo BUILD-GOES-ON
P
PASSL='FF-INIT-CHECK PASS 120 of 130 flip-flops compared (40 registers, 120 bits), 0 failures, 3 flip-flops without a register'
t() {  # $1 = name, $2 = want rc of the script, $3 = stub rc, $4 = want text in the output, rest = log lines
  n=$1; want=$2; src=$3; pat=$4; shift 4; W=$(mktemp -d -p $T); printf '%s\n' "$@" > $T/log
  out=$(STUB_LOG=$T/log STUB_RC=$src STUB=$T/stub.py WDIR=$W FIN=$T/ff_init.sh bash $T/run.sh 2>&1); rc=$?
  r=PASS; [ "$rc" = "$want" ] || r=FAIL
  case "$out" in *"$pat"*) ;; *) r=FAIL;; esac
  case "$out" in *BUILD-GOES-ON*) [ "$want" = 0 ] || r=FAIL;; *) [ "$want" != 0 ] || r=FAIL;; esac
  [ $r = PASS ] || bad=1
  echo "$r $n (rc $rc, want $want): $(echo "$out" | tail -2 | tr '\n' '|')"
}
t "PASS, no note line"   0 0 "$PASSL" "merged  a.b: x" "$PASSL"
t "PASS, with a note"    0 0 "note: allow 'x' has a FF now (1 registers)" "note: allow 'x' has a FF now (1 registers)" "$PASSL"
t "FAIL stops, log shown" 1 1 "FF-INIT-CHECK FAIL" "NO FLIP-FLOP  a.b" "FF-INIT-CHECK FAIL 1 of 2 flip-flops compared, 1 failures"
echo "flow_build_test: $([ $bad = 0 ] && echo PASS || echo FAIL)"
exit $bad
