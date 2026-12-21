#!/bin/bash
# MBOOT reload-address check of a tb_chip.v NETLIST run log (RELOAD-B review F3 / D5): the decoded post-route netlist
# carries the real routed dynamic_addr / rebootn arcs, and the tb's `ifndef NETLIST rows cannot read inside it, so the
# only pre-unit evidence of the routed address is the MBOOT model's own print (toolchain/sim/eg4_prims.v, module
# EG_LOGIC_MBOOT: "MBOOT: rebootn fell at <t> -> reload from 0x%02x0000 (<n>)", "MBOOT: WARNING ..." on a rebootn
# fall without a preceding 1). The tb sequence (tb_chip.v, multiboot block): slot A key, slot B key, slot A key.
# Usage: mboot_log_check.sh LOG      exit 0 = the log has exactly
#   "reload from 0x000000 (1)", "reload from 0x100000 (2)", "reload from 0x000000 (3)" in that order and no "MBOOT: WARNING".
LOG=$1
[ -f "$LOG" ] || { echo "MBOOT-LOG FAIL: no log '$LOG'"; exit 1; }
if grep -q "MBOOT: WARNING" "$LOG"; then
  echo "MBOOT-LOG FAIL: $(grep -c 'MBOOT: WARNING' "$LOG") MBOOT: WARNING line(s): $(grep -m1 'MBOOT: WARNING' "$LOG")"; exit 1
fi
GOT=$(sed -n 's/.*reload from \(0x[0-9a-f]*\) (\([0-9]*\)).*/\1 (\2)/p' "$LOG" | paste -sd, -)
WANT="0x000000 (1),0x100000 (2),0x000000 (3)"
if [ "$GOT" != "$WANT" ]; then
  echo "MBOOT-LOG FAIL: reload lines '${GOT:-none}' != '$WANT'"; exit 1
fi
echo "MBOOT-LOG PASS: $WANT"
