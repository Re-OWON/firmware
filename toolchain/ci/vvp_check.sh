#!/bin/bash
# Runs one tiny simulation the way fpga/common/verify/lib.sh does, with the iverilog and vvp on PATH, and checks that they are the fast
# build of toolchain/icarus/default.nix. The last step of the Containerfile: a container whose simulator cannot run is not stored.
#   bash toolchain/ci/vvp_check.sh      (no argument, any current directory; writes to a fresh temporary directory only)
# Last line: VVP CHECK PASS, or VVP CHECK FAIL with the reason. Exit: 0 = PASS, 1 = FAIL, 2 = usage.
[ $# = 0 ] || { sed -n 4p "$0" >&2; exit 2; }
fail() { echo "VVP CHECK FAIL $*"; exit 1; }
D=$(mktemp -d) || exit 1
# default.nix compiles for x86-64-v3; abm = the name of lzcnt in /proc/cpuinfo
for f in avx2 bmi1 bmi2 f16c fma abm movbe; do
  grep -qw "$f" /proc/cpuinfo || fail "this processor has no $f: vvp is built for x86-64-v3"
done
printf '%s\n' 'module t; reg [7:0] a = 1; initial begin repeat (6) #1 a = a * 2; $display("SUM %0d", a); $finish; end endmodule' > "$D/t.v"
iverilog -g2005 -o "$D/t.vvp" "$D/t.v" > "$D/log" 2>&1 || fail "iverilog: exit $?: $(cat "$D/log")"
stdbuf -oL vvp -n "$D/t.vvp" > "$D/log" 2>&1 || fail "vvp: exit $? (127 = a library is missing, 132 = an instruction): $(cat "$D/log")"
grep -qx 'SUM 64' "$D/log" || fail "vvp gave a wrong result: $(cat "$D/log")"
version=$(vvp -V 2>&1 | head -1)
case $version in *+fast_cast+lto+pgo*) echo "VVP CHECK PASS $version" ;; *) fail "not the fast build: $version" ;; esac
