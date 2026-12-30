#!/usr/bin/env bash
# The simulations of a pull request: every fpga/*/verify/<block>/verify.sh, blocks side by side.
# Run from the directory that holds fpga/ and toolchain/, AMARANTH_PY = a python with amaranth:
#   quick.sh [undamaged [JOB]]   the undamaged designs of JOB (default: every block and the self-tests)
#   quick.sh damages JOB         the damages of JOB; of `rest` only the blocks whose checks changed
#   checks.sh | quick.sh jobs    no simulation: the two job lists of check.yml, `tests=` and `faults=`,
#                                as JSON; `faults` has the blocks that checks.sh calls changed
# JOB = a block, or `rest` = the blocks of REST together (undamaged: with the self-tests).
# A block that REST does not name has a job of its own, so a new folder needs no entry here.
# One line per block with its seconds; logs: fpga/build/verify_<block>.log
# Last line: QUICK PASS|FAIL <good>/<n>. Exit 0 only for PASS, 1 = FAIL, 2 = an argument or a bad list.
set -o pipefail
REST="model port_rules restore trig_align record_capture record_writer prefetch readout xy compose gen fectl lvds_capture setup_bus link"
PARTS="chip=8"   # BLOCK=<n>: the damages of BLOCK are shared by n jobs (DMG_PART of damage.sh)

stop() { echo "quick.sh: $*" >&2; exit 2; }
has() { case " $1 " in *" $2 "*) ;; *) return 1 ;; esac; }   # has LIST WORD

# block MODE NAME: one block, its line, exit 0 when it is good. A block without a damages.tsv has
# one kind of run.
block() {
  local mode=$1 b=$2 log=fpga/build/verify_$2.log rc=0 r=FAIL; local -a arg=("$1")
  [ -f fpga/*/verify/"$b"/damages.tsv ] || arg=()
  SECONDS=0
  bash fpga/*/verify/"$b"/verify.sh "${arg[@]}" > "$log" 2>&1 || rc=$?
  if [ $rc = 0 ] && tail -1 "$log" | grep -q "^VERDICT $b PASS "; then r=PASS; fi
  echo "$b $mode $r ${SECONDS}s"
  [ $r = PASS ] || { grep '^BAD\|FAIL\|^undamaged\|^void run\|not caught' "$log" | head -20; tail -5 "$log"; return 1; }
}
if [ "${1:-}" = --block ] && [ $# = 3 ]; then block "$2" "$3"; exit; fi

BLOCKS=$(printf '%s\n' fpga/*/verify/*/verify.sh | awk -F/ '{ print $(NF - 1) }' | sort | paste -sd' ')
for b in $REST; do has "$BLOCKS" "$b" || stop "REST names $b, which has no fpga/*/verify/$b/verify.sh"; done

# jobs: reads the lines of checks.sh. Every block with a damages.tsv has to be there once, in one of
# the two forms: a list that is cut short or garbled must not look like "nothing changed".
jobs() {
  local lines b changed="" n k name tests="" faults="" rest=
  lines=$(cat)
  ! grep -qvE '^CHECKS [a-z_0-9]+ [0-9a-f]{12} (same .+|changed)$' <<< "$lines" || stop "jobs: no line of checks.sh: $(grep -vE '^CHECKS ' <<< "$lines" | head -1)"
  [ "$(cut -d' ' -f2 <<< "$lines" | sort)" = "$(printf '%s\n' fpga/*/verify/*/damages.tsv | awk -F/ '{ print $(NF - 1) }' | sort)" ] || stop "jobs: not every block once"
  changed=$(sed -n 's/^CHECKS \([^ ]*\) [^ ]* changed$/\1/p' <<< "$lines" | paste -sd' ')
  for b in $BLOCKS; do
    if has "$REST" "$b"; then ! has "$changed" "$b" || rest=1; continue; fi
    name=$b; [ "$b" != chip ] || name="whole chip"
    tests="$tests,{\"block\":\"$b\",\"name\":\"$name\"}"
    has "$changed" "$b" || continue
    n=$(tr ' ' '\n' <<< "$PARTS" | sed -n "s/^$b=//p"); n=${n:-1}
    for ((k = 1; k <= n; k++)); do
      faults="$faults,{\"block\":\"$b\",\"name\":\"$name$([ "$n" = 1 ] || echo ", part $k of $n")\",\"part\":\"$k/$n\"}"
    done
  done
  tests="$tests,{\"block\":\"rest\",\"name\":\"rest\"}"
  [ -z "$rest" ] || faults="$faults,{\"block\":\"rest\",\"name\":\"rest\",\"part\":\"1/1\"}"
  printf '%s\n' "tests=[${tests#,}]" "faults=[${faults#,}]"
}

mode=${1:-undamaged} job=${2:-}
[ $# -le 2 ] || stop "too many arguments: $*"
case $mode:$job in
  jobs:) jobs; exit ;;
  undamaged:) list=$BLOCKS ;;
  undamaged:rest) list=$REST ;;
  damages:rest) list=$(bash fpga/common/verify/checks.sh | awk -v rest=" $REST " '$4 == "changed" && index(rest, " " $2 " ") { print $2 }') || exit 2 ;;
  undamaged:?* | damages:?*) list=$job; has "$BLOCKS" "$job" || stop "'$job' is neither rest nor a block" ;;
  *) stop "'$*': see the header" ;;
esac
[ -n "$list" ] || stop "no block of 'rest' has changed checks"
[ "$mode" = undamaged ] || [ "$job" = rest ] || [ -f fpga/*/verify/"$job"/damages.tsv ] || stop "$job has no damages.tsv"
case $job in '' | rest) ;; *) export DMG_JOBS=${DMG_JOBS:-$(nproc)} ;; esac
mkdir -p fpga/build; failed=0
case $mode:$job in undamaged: | undamaged:rest) bash fpga/common/verify/selftests.sh || failed=1 ;; esac
printf "$mode %s\n" $list | xargs -P "$(nproc)" -L 1 bash "$0" --block | tee fpga/build/quick.txt
n=$(wc -w <<< "$list"); good=$(grep -c '^[a-z_0-9]* [a-z]* PASS ' fpga/build/quick.txt)
R=FAIL; [ $failed != 0 ] || [ "$good" != "$n" ] || R=PASS
echo "QUICK $R $good/$n"
[ $R = PASS ]
