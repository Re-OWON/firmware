#!/usr/bin/env bash
# Self-tests of the checkers in fpga/*/verify (needs Python, bash and iverilog; no Amaranth, no
# synthesis tools). all.sh calls it before the first block. Run from the directory that holds fpga/
# and toolchain/: bash fpga/common/verify/selftests.sh.
# Reads the checkers and the damages.tsv tables,
# writes $D/<name>.log in a fresh directory. Last line: VERDICT selftests PASS|FAIL <passed>/<n>.
# Exit 0 only for PASS; a line NOT RUN names the tests that need files which are not in the tree.
[ $# = 0 ] || { echo "selftests.sh: no argument expected: $*" >&2; exit 2; }
V=fpga/common/verify; D=$(mktemp -d) || exit 1; n=0; ok=0
# run NAME CMD...: one self-test, judged by its exit code
run() {
  local name=$1; shift; n=$((n + 1))
  if "$@" > "$D/$name.log" 2>&1; then ok=$((ok + 1)); else echo "BAD selftest $name ($D/$name.log):"; tail -3 "$D/$name.log"; fi
}
run dmg_check python3 $V/dmg_check.py
run structure_check python3 $V/structure_check.py --selftest
run ivl bash $V/ivl_selftest.sh
run eg4_prims bash $V/eg4_prims_selftest.sh
run emit_pair_sums bash $V/emit_pair_sums_selftest.sh
run mboot_log_check bash fpga/scope/verify/chip/mboot_log_check_test.sh
run model_compare python3 -I fpga/scope/verify/v3stim/model_compare.py --selftest
for s in net_terms_check noreg_loads nwe_hold ioclk_kinds; do run $s python3 fpga/common/flow/$s.py --selftest; done
# these two compare the pads with the pin list of the build tools
# a clone that is named (PRJEAGLE or TOOL_FORKS, environment or toolchain/local.env) but broken fails
prjeagle_named() {
  [ -f toolchain/prjeagle_env.py ] && python3 -I -c 'import sys; sys.path.insert(0, "toolchain"); import local_env
sys.exit(not (local_env.get("PRJEAGLE") or local_env.get("TOOL_FORKS")))'
}
if prjeagle_named; then
  run pad_table python3 fpga/common/flow/pad_table_test.py
  run pad_table_check python3 fpga/common/flow/pad_table_check.py --selftest
else echo "NOT RUN pad_table, pad_table_check: no prjeagle here (set PRJEAGLE)"; fi
r=FAIL; [ $ok != $n ] || r=PASS
echo "VERDICT selftests $r $ok/$n"
[ $r = PASS ]
