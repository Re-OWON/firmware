#!/bin/bash
# Runs the tests of the scripts, side by side: every *_test.py and *_test.sh that git knows below this tree, but not
#   fpga/hds307s/rows_unit_test.py               a table of registers, no test
#   toolchain/nextpnr_eg4/bitgen_emb32k_test.py  reads the chip database, whose data is not published
#
#   PRJEAGLE=<clone of prjeagle at toolchain/prjeagle_pin.txt> bash toolchain/ci/script_tests.sh
#
# Current directory: the one that holds fpga/, mcu/ and toolchain/.
# Writes only to a fresh temporary directory. One line per test with its seconds, the output of a failed one below it.
# Last line: SCRIPT TESTS PASS|FAIL <passed>/<n>. Exit: 0 = PASS, 1 = FAIL, 2 = usage.
[ $# = 0 ] || { sed -n 6p "$0" >&2; exit 2; }
D=$(mktemp -d) || exit 1; export D
run_test() {
  local how=(bash) log=$D/${1//\//_}.log r=PASS
  case $1 in *.py) how=(python3 -I) ;; esac
  SECONDS=0; "${how[@]}" "$1" > "$log" 2>&1 || r=FAIL
  echo "$r ${SECONDS}s $1"; [ $r = PASS ] || tail -40 "$log"
}
export -f run_test
git ls-files '*_test.py' '*_test.sh' ':!fpga/hds307s/rows_unit_test.py' ':!toolchain/nextpnr_eg4/bitgen_emb32k_test.py' > "$D/tests"
xargs -P "$(nproc)" -I{} bash -c 'run_test {}' < "$D/tests" | tee "$D/results"
n=$(wc -l < "$D/tests"); ok=$(grep -c '^PASS [0-9]*s ' "$D/results"); r=FAIL
[ "$n" = 0 ] || [ "$ok" != "$n" ] || r=PASS
echo "SCRIPT TESTS $r $ok/$n"
[ $r = PASS ]
