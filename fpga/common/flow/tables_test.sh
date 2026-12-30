#!/bin/bash
# Test of bank_voltages() of flow/tables.sh, its real text on the pin table of the HDS307S. The fault it
# catches: a pad whose voltage nobody wrote down is timed as a 3.3 V pad, and a build passes with an
# output that is 1 ns later on the board.
# Usage: bash fpga/common/flow/tables_test.sh   (cwd anywhere); last line tables_test: PASS|FAIL
H=$(cd "$(dirname "$0")" && pwd); T=$(mktemp -d); bad=0
PINS=$H/../../boards/hds307s/pins.csv
eval "$(sed -n '/^bank_voltages() {/,/^}/p' "$H/tables.sh")"
check() { if [ "$2" = "$3" ]; then echo "PASS $1"; else echo "FAIL $1: $2, want $3"; bad=1; fi; }
bank_voltages "$PINS" "$T/pins.adc" 2> "$T/err"
check "the table as it is" "rc $? $(wc -c < "$T/err")" "rc 0 0"
check "every 3.3 V pad is written" "$(grep -c 'IOSTANDARD = LVCMOS33;' "$T/pins.adc")" "$(grep -c ',LVCMOS33,' "$PINS")"
check "no bit pattern is written" "$(grep -c LVCMOS18 "$T/pins.adc")" 0
sed 's/^\(A10,.*\),LVCMOS33,/\1,,/' "$PINS" > "$T/pins.csv"
bank_voltages "$T/pins.csv" "$T/pins.adc" 2> "$T/err"
check "a pad without IOTYPE" "rc $? $(grep -c '^bank_voltages: pad A10 (dac_d0) has no IOTYPE' "$T/err")" "rc 1 1"
echo "tables_test: $([ $bad = 0 ] && echo PASS || echo FAIL)"
exit $bad
