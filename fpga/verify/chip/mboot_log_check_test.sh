#!/bin/bash
# Crafted-log test of mboot_log_check.sh (RELOAD-B review D5). The line shapes are the EG_LOGIC_MBOOT model's $display
# formats in toolchain/sim/eg4_prims.v ("MBOOT: rebootn fell at %0t -> reload from 0x%02x0000 (%0d)" and
# "MBOOT: WARNING rebootn=%b at %0t without a preceding 1"); the surrounding tb lines are tb_chip.v's INFO / RESULT.
# Usage: bash fpga/verify/chip/mboot_log_check_test.sh   (cwd anywhere; tmp dir via mktemp)
H=$(dirname "$0"); T=$(mktemp -d); bad=0
L1="MBOOT: rebootn fell at 1230000 -> reload from 0x000000 (1)"
L2="MBOOT: rebootn fell at 1450000 -> reload from 0x100000 (2)"
L3="MBOOT: rebootn fell at 1670000 -> reload from 0x000000 (3)"
W="MBOOT: WARNING rebootn=x at 1700000 without a preceding 1"
mk() { printf 'INFO something\n'; for l in "$@"; do printf '%s\n' "$l"; done; printf 'RESULT ok=21 bad=0\n'; }
t() {  # $1 = name, $2 = want rc, rest = log lines
  n=$1; want=$2; shift 2; mk "$@" > $T/log
  out=$(bash $H/mboot_log_check.sh $T/log); rc=$?
  [ "$rc" = "$want" ] && r=PASS || { r=FAIL; bad=1; }
  echo "$r $n (rc $rc, want $want): $out"
}
t "correct log"                         0 "$L1" "$L2" "$L3"
t "missing slot B line"                 1 "$L1" "$L3"
t "missing last line"                   1 "$L1" "$L2"
t "out of order (2,1,3 by text)"        1 "$L2" "$L1" "$L3"
t "wrong address on (2): 0x000000"      1 "$L1" "MBOOT: rebootn fell at 1450000 -> reload from 0x000000 (2)" "$L3"
t "address bit stuck: 0x110000"         1 "$L1" "MBOOT: rebootn fell at 1450000 -> reload from 0x110000 (2)" "$L3"
t "address X: 0xxx0000"                 1 "$L1" "MBOOT: rebootn fell at 1450000 -> reload from 0xxx0000 (2)" "$L3"
t "extra 4th reload"                    1 "$L1" "$L2" "$L3" "MBOOT: rebootn fell at 1900000 -> reload from 0x000000 (4)"
t "correct but a WARNING line"          1 "$L1" "$L2" "$W" "$L3"
t "WARNING only"                        1 "$W"
t "no MBOOT lines at all"               1
: > $T/empty; out=$(bash $H/mboot_log_check.sh $T/nonexistent); rc=$?
[ "$rc" = 1 ] && echo "PASS missing log file (rc 1): $out" || { echo "FAIL missing log file"; bad=1; }
echo "mboot_log_check_test: $([ $bad = 0 ] && echo PASS || echo FAIL)"
exit $bad
