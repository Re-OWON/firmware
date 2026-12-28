#!/bin/bash
# Test of the PLL check of one seed in chip/pnr.sh: the real text of pll_rules() and of its call in
# the seed loop, cut out of the script, run with a made-up pll_post.py that prints given lines and
# ends with a given exit code. The lines are those of the end of main() of chip/pll_post.py:
# "PLL_POST PASS <name>", "PLL_POST FAILED <name>: ...".
# Usage: bash fpga/verify/chip/pnr_seed_test.sh   (cwd anywhere); last line pnr_seed_test: PASS|FAIL
H=$(cd "$(dirname "$0")" && pwd); T=$(mktemp -d); bad=0
sed -n '/^pll_rules() {/,/^}/p' "$H/pnr.sh" > "$T/function.sh"
grep '^  pll_rules \$R s7pnr_s\$S ' "$H/pnr.sh" > "$T/call.sh"
[ -s "$T/function.sh" ] && [ "$(wc -l < "$T/call.sh")" = 1 ] ||
  { echo "pnr_seed_test: FAIL (pll_rules or its one call not found in pnr.sh)"; exit 1; }
mkdir -p "$T/fpga/verify/chip" "$T/run"
cat > "$T/fpga/verify/chip/pll_post.py" <<'P'
import os, sys
assert sys.argv[1:3] == ["run", "s7pnr_s7"] and sys.argv[3].split("/")[-2:] == ["db", "eg4x20_meta.json"], sys.argv
sys.stdout.write(os.environ["STUB_TEXT"])
sys.exit(int(os.environ["STUB_RC"]))
P
{ echo 'set -u; rc=0; R=run; DBN=db; CLOCK_LIST='; cat "$T/function.sh"; echo 'for S in 7; do'; cat "$T/call.sh"
  echo '  echo SEED-GOES-ON'; echo 'done'; echo 'exit $rc'; } > "$T/loop"
seed() {  # $1 = name, $2 = pass | fail, $3 = exit code of pll_post.py, $4 = its output
  # what an earlier run left behind must not count
  echo "PLL_POST PASS s7pnr_s7" > "$T/run/pll_post.txt"
  out=$(cd "$T" && STUB_TEXT=$4 STUB_RC=$3 bash loop 2>&1); rc=$?
  got=other
  case "$out" in
    *"PNR FAILED (pll_post.py rc $3 "*) case "$out" in *SEED-GOES-ON*) ;; *) [ $rc != 1 ] || got=fail ;; esac ;;
    *SEED-GOES-ON) [ $rc != 0 ] || got=pass ;;
  esac
  r=PASS; [ $got = "$2" ] || { r=FAIL; bad=1; }
  echo "$r $1: $got, want $2 (rc $rc)"
}
N=$'\n'; OK="PLL ok u_clocks.pll3 on X0Y71/PLL"; END="PLL_POST PASS s7pnr_s7"
seed "rc 0 and the final line" pass 0 "$OK$N$END$N"
seed "a comparison that did not run" pass 0 "comparison not run: a.bin$N$END$N"
seed "rc 0 without the final line" fail 0 "$OK$N"
seed "the final line with rc 1" fail 1 "$OK$N$END$N"
seed "the final line of another run" fail 0 "$OK${N}PLL_POST PASS s7pnr_s70$N"
seed "a line after the final line" fail 0 "$END${N}Traceback$N"
seed "the failed line" fail 1 "PLL_POST FAILED s7pnr_s7: 1 failures$N"
seed "the failed line with rc 0" fail 0 "PLL_POST FAILED s7pnr_s7: 1 failures$N"
seed "no output, rc 0" fail 0 ""
seed "no output, rc 1" fail 1 ""
echo "pnr_seed_test: $([ $bad = 0 ] && echo PASS || echo FAIL)"
exit $bad
