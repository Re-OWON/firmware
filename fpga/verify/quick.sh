#!/usr/bin/env bash
# The simulations of a pull request, blocks side by side: the short blocks with their damages
# (verify.sh, PASS), the long ones only undamaged (DMG_ONLY=none of damage.sh). No replacement for
# all.sh: a long block gets no verdict here, and whoever changes a testbench runs its verify.sh.
# Run from the directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/verify/quick.sh [BLOCK | rest]
# BLOCK = only this one of LONG; rest = the self-tests and the blocks that are not in LONG.
#   bash fpga/verify/quick.sh --judge BLOCK LOG     only the verdict on the log of an undamaged run
# One line per block with its seconds; logs: fpga/build/verify_<block>.log
# Last line: QUICK PASS|FAIL <good>/<n>. Exit 0 only for PASS, 2 = an argument.
FULL="facade slot_manager frontend restore trig_align port_rules model"
UNDAMAGED="chip trigger record_capture record_writer prefetch readout stats xy compose gen fectl"
# minutes each: a `sim` job of its own on GitHub, `chip` is the job `bench` there
LONG="slot_manager chip trigger stats facade frontend"

# own_checks NAME: the checks of a long block beside its simulations: how often a good log has the
# line that starts with this text. A script that crashed leaves no such line.
own_checks() {
  case $1 in
    chip) printf '%s\n' '1 DAMAGE_TEXT PASS' '2 ADC_PINS PASS' '2 CDC_CROSS PASS' '1 CDC_CROSS selftest \([0-9]*\)/\1$' \
      '1 flow_build_test: PASS' '1 cross_bound_test: PASS' ;;
    gen) echo '1 ARITH_CHECK PASS' ;;
  esac
}

# undamaged_good NAME LOG: an undamaged run ends with the verdict FAIL by design, so it is judged by
# its parts: the log is complete, every simulation ended with checks and none bad, the block's own
# checks passed, and nothing reported a fault. FAIL-budget and FAIL-synth are real faults.
undamaged_good() {
  local n text
  tail -1 "$2" | grep -q "^VERDICT $1 FAIL .* depth=[0-9,-]*\( synth=not-run\)\?$" || return 1
  grep -q '^undamaged ' "$2" || return 1
  ! grep '^undamaged ' "$2" | grep -qv ': ok=[1-9][0-9]* bad=0$' || return 1
  ! grep -q '^BAD\|=FAIL\|^TIMEOUT\|^void run\|^Traceback' "$2" || return 1
  while read -r n text; do [ "$(grep -c "^$text" "$2")" = "$n" ] || return 1; done < <(own_checks "$1")
}

# block MODE NAME: one block, its line, exit 0 when it is good
block() {
  local mode=$1 b=$2 log=fpga/build/verify_$2.log rc=0 r=FAIL
  SECONDS=0
  if [ "$mode" = undamaged ]; then export DMG_ONLY=none; fi
  bash "fpga/verify/$b/verify.sh" > "$log" 2>&1 || rc=$?
  if [ "$mode" = undamaged ]; then
    ! undamaged_good "$b" "$log" || r=PASS
  elif [ $rc = 0 ] && tail -1 "$log" | grep -q "^VERDICT $b PASS "; then r=PASS; fi
  echo "$b $mode $r ${SECONDS}s"
  [ $r = PASS ] || { grep '^BAD\|FAIL\|^undamaged\|^void run\|not caught' "$log" | head -20; tail -5 "$log"; return 1; }
}

if [ "${1:-}" = --judge ] && [ $# = 3 ]; then
  if undamaged_good "$2" "$3"; then echo "$2 PASS"; else echo "$2 FAIL"; exit 1; fi
  exit
fi
if [ "${1:-}" = --block ] && [ $# = 3 ]; then block "$2" "$3"; exit; fi
blocks=$({ printf 'undamaged %s\n' $UNDAMAGED; printf 'full %s\n' $FULL; })
case " $LONG rest " in
  *" ${1:-rest} "*) [ $# -le 1 ] || { echo "quick.sh: one argument expected: $*" >&2; exit 2; } ;;
  *) echo "quick.sh: '$1' is neither rest nor one of: $LONG" >&2; exit 2 ;;
esac
mkdir -p fpga/build; failed=0
case ${1:-} in
  '') ;;
  rest) blocks=$(grep -vwF "$(printf '%s\n' $LONG)" <<< "$blocks") ;;
  *) blocks=$(grep -wF "$1" <<< "$blocks"); export DMG_JOBS=${DMG_JOBS:-$(nproc)} ;;
esac
case ${1:-rest} in rest) bash fpga/verify/selftests.sh || failed=1 ;; esac
xargs -P "$(nproc)" -L 1 bash "$0" --block <<< "$blocks" | tee fpga/build/quick.txt
n=$(wc -l <<< "$blocks"); good=$(grep -c '^[a-z_]* [a-z]* PASS ' fpga/build/quick.txt)
R=FAIL; [ $failed != 0 ] || [ "$good" != "$n" ] || R=PASS
echo "QUICK $R $good/$n"
[ $R = PASS ]
