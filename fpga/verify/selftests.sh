#!/usr/bin/env bash
# Self-tests of the checkers in fpga/verify (needs Python, bash and iverilog; no Amaranth, no synthesis tools). all.sh
# calls it before the first block. Run from the directory that holds fpga/ and toolchain/: bash fpga/verify/selftests.sh
# Reads the checkers and the damages.tsv tables, writes $D/<name>.log in a fresh directory. Last line:
# VERDICT selftests PASS|FAIL <passed>/<n> [not-run=<names>]. Exit 0 only for PASS.
[ $# = 0 ] || { echo "selftests.sh: no argument expected: $*" >&2; exit 2; }
V=fpga/verify; D=$(mktemp -d) || exit 1; n=0; ok=0; notrun=
# run NAME CMD...: one self-test, judged by its exit code
run() {
  local name=$1; shift; n=$((n + 1))
  if "$@" > "$D/$name.log" 2>&1; then ok=$((ok + 1)); else echo "BAD selftest $name ($D/$name.log):"; tail -3 "$D/$name.log"; fi
}
run dmg_check python3 $V/dmg_check.py
run structure_check python3 $V/structure_check.py --selftest
run ivl bash $V/ivl_selftest.sh
run emit_pair_sums bash $V/emit_pair_sums_selftest.sh
run mboot_log_check bash $V/chip/mboot_log_check_test.sh
run pad_table python3 $V/chip/pad_table_test.py
run model_compare python3 -I $V/v3stim/model_compare.py --selftest
for s in pad_table_check net_terms_check noreg_loads nwe_hold ioclk_kinds; do run $s python3 $V/chip/$s.py --selftest; done
# the bitstream comparison reads the chip database, which only the build host has
if ls -d toolchain/ext/prjeagle_db/*/eagle_20 > /dev/null 2>&1; then run bitgen_own_cmp python3 $V/chip/bitgen_own_cmp.py --selftest
else notrun=" not-run=bitgen_own_cmp"; fi
r=FAIL; [ $ok != $n ] || r=PASS
echo "VERDICT selftests $r $ok/$n$notrun"
[ $r = PASS ]
