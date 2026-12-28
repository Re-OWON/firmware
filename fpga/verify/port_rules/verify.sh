#!/usr/bin/env bash
# Proof of the checkers of port_rules.v (port_rules and owned_ring_rule; used by the benches of
# record_writer, record_capture and slot_manager) on the port values of the record model
# (`fpga/verify/model/README.md`, "Port values of each clock"):
#   good     the model writes the vector files of `port_commands` and `port_random_0`; no checker may count an error on any
#   broken   per rule, port_rules_edit.py changes one line of a vector file; the run must print the message of that rule
#            only, at the time of the changed clock (8 * clock + 4 ns), and count 1 error, in the checker of that rule. ring and mode
#            are two inputs of one rule, own_xy and own_host the instances of owned_ring_rule for the two readers
# Exit 0 only when the last line is
# `VERDICT port_rules PASS good=<files without error>/<files> broken=<rules found>/8 ...` (format:
# fpga/verify/README.md). Run from the directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/verify/port_rules/verify.sh
set -e
B=port_rules; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O
. fpga/verify/lib.sh   # PY, ivl, vvp_slot, verdict
LUT=0 FF=0 BRAM=0 B32K=0 MULT=0 DEPTH=0 SYNF=   # nothing is synthesized here
R=PASS; GOOD=0; FILES=0; FOUND=0; RULES=0
ivl -g2005 -o $O/tb_port_rules.vvp $V/tb_port_rules.v $V/port_rules.v \
  || { echo "BAD iverilog failed, messages above"; verdict FAIL "good=0/0 broken=0/0"; }
PYTHONPATH=fpga $PY fpga/verify/model/selftest.py --vectors $O port_commands port_random_0 > $O/vectors.log 2>&1 \
  || { tail -5 $O/vectors.log; echo "BAD no vector files"; verdict FAIL "good=0/0 broken=0/0"; }
cat $O/vectors.log

# run RULE VECTORS NAME "COUNTS" ["TEXT"]: simulate; the log must hold the message TEXT at the
# changed clock and no other message of a checker, this RESULT line for all lines of the file, and
# no BAD line
run() {
  local log=$O/$3.log lines clock want=
  python3 -I $V/port_rules_edit.py "$1" "$2" "$O/$3.lines" > "$O/$3.edit" || { echo "BAD $3: no input"; return 1; }
  cat "$O/$3.edit"
  lines=$(wc -l < "$O/$3.lines"); clock=$(sed -n 's/^[a-z_]* clock=\([0-9]*\) .*/\1/p' "$O/$3.edit")
  [ -z "${5:-}" ] || want="port_rules: $5 at $((8 * clock + 4)) ns"
  vvp_slot timeout "${TB_TIMEOUT:-3600}" vvp -n $O/tb_port_rules.vvp "+lines=$O/$3.lines" > "$log" || echo "BAD vvp: exit $?" >> "$log"
  [ "$(grep '^port_rules:' "$log")" = "$want" ] && [ "$lines" -gt 0 ] && grep -qx "RESULT $4 lines=$lines" "$log" && ! grep -q '^BAD' "$log" \
    || { echo "BAD $3, wanted: ${want:-no message}, RESULT $4 lines=$lines; got:"; tail -5 "$log"; return 1; }
}

for f in $O/port_commands.*.vec $O/port_random_0.0.vec; do
  FILES=$((FILES + 1))
  if run none "$f" "good_$(basename "$f" .vec)" "writer=0 xy=0 host=0"; then GOOD=$((GOOD + 1)); else R=FAIL; fi
done
while IFS='|' read -r rule vectors counts text <&3; do
  RULES=$((RULES + 1))
  if run "$rule" "$O/$vectors.0.vec" "broken_$rule" "$counts" "$text"; then FOUND=$((FOUND + 1)); else R=FAIL; fi
done 3<< 'END'
strobes|port_commands|writer=1 xy=0 host=0|strobes: start, drop and finish are not exclusive
start|port_commands|writer=1 xy=0 host=0|start: start while busy = 1
finish|port_commands|writer=1 xy=0 host=0|finish: finish while ended is not 1
extent|port_commands|writer=1 xy=0 host=0|extent: extent changed while ended = 1
ring|port_commands|writer=1 xy=0 host=0|ring: ring or mode changed without start in the clock before
mode|port_commands|writer=1 xy=0 host=0|ring: ring or mode changed without start in the clock before
own_xy|port_random_0|writer=0 xy=1 host=0|sequence_live_ring: store write into a ring that a reader owns
own_host|port_random_0|writer=0 xy=0 host=1|sequence_live_ring: store write into a ring that a reader owns
END
verdict $R "good=$GOOD/$FILES broken=$FOUND/$RULES"
