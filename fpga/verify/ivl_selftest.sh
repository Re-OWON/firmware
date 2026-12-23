#!/usr/bin/env bash
# Test of the compile guards that depend on the text of the iverilog messages (they stop working without notice when the
# compiler is replaced by another version or build). Run from the directory that holds fpga/ and toolchain/:
#   bash fpga/verify/ivl_selftest.sh
# 1. ivl() of fpga/verify/ivl.sh must fail with "BAD port width" for a testbench that wires a 4-bit value to an 8-bit port;
# 2. the compile of a testbench with an undefined macro must print a line matching 'macro .* undefined' (the pattern of
#    toolchain/gf_preflight.sh), and ivl() must keep it on stderr.
# Last line: `IVL-SELFTEST ok <iverilog -V first line>` (exit 0) or `IVL-SELFTEST FAIL: <what>` (exit 1). toolchain/gf_preflight.sh
# runs it with the real iverilog before every launch of a job.
D=$(mktemp -d) || exit 1
. fpga/verify/ivl.sh
cat > "$D/dut.v" <<'V'
module dut(input [7:0] a, output y);
  assign y = ^a;
endmodule
V
cat > "$D/width.v" <<'V'
module tb;
  wire y;
  dut u(.a(4'd1), .y(y));
endmodule
V
cat > "$D/macro.v" <<'V'
module tb;
  wire y;
  dut u(.a(8'd1), .y(y));
  initial if (`NO_SUCH_MACRO_DEFINED) $finish;
endmodule
V
fail() { echo "IVL-SELFTEST FAIL: $1"; echo "--- messages of the compile:"; head -10 "$D/err"; exit 1; }
ivl -g2005 -o "$D/width.vvp" "$D/width.v" "$D/dut.v" 2> "$D/err" && fail "port width mismatch: ivl() exited 0"
grep -q '^BAD port width' "$D/err" || fail "port width mismatch: no 'BAD port width' line"
ivl -g2005 -o "$D/macro.vvp" "$D/macro.v" "$D/dut.v" 2> "$D/err" || true
grep -q 'macro .* undefined' "$D/err" || fail "undefined macro: no message matching 'macro .* undefined'"
echo "IVL-SELFTEST ok $(iverilog -V 2> /dev/null | head -1)"
