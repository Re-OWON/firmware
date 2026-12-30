# Source it (cwd = the tree root):  . fpga/common/flow/tables.sh || exit 2
# The pinned prjeagle and its timing tables (prjeagle_env.sh, timing_tables.sh) for the timing steps of
# pnr.sh, flow_seed.sh and the pad probe fpga/boards/lvds_pads. PRJ_NEW = a checkout of prjeagle whose
# tables and analysis are used in place of the pinned ones; the chip database stays the pinned one.
# Needed for a board with LVDS pads while the pin is v0.4: its tables have no delay of such a pad.
. toolchain/timing_tables.sh || return 1
. toolchain/prjeagle_env.sh || return 1
if [ -n "${PRJ_NEW:-}" ]; then
  _t=$PRJ_NEW/prjeagle/data/eg4x20
  [ -f "$_t/eg4_iopath.json" ] && [ -f "$_t/eg4_checks.json" ] || { echo "tables.sh: no timing tables in PRJ_NEW=$PRJ_NEW"; return 1; }
  export PYTHONPATH=$PRJ_NEW IOPATH_JSON=$_t/eg4_iopath.json CHECKS_JSON=$_t/eg4_checks.json
  unset _t
fi

# bank_voltages PINS_CSV OUT: the pin table of a board (ball,pad,net,mode,iotype,drive) as the pin file
# that prjeagle.sta.sdf and prjeagle.sta.analyze take with --adc: they read the bank voltages from it,
# because the decoded bits cannot tell 2.5 V from 3.3 V. LVCMOS18 is left out: there it names a bit
# pattern, not a voltage (docs/developer/50-lvds-board.md, section 7), and a bank that no other pad
# names has 3.3 V. Return code 1 = a used pad has no IOTYPE; an IOTYPE without a voltage and two
# voltages at one side of the chip are refused by prjeagle.
bank_voltages() {
  awk -F, 'NR == 1 || $4 == "" { next }
    $5 == "" { printf "bank_voltages: pad %s (%s) has no IOTYPE in %s, so its bank voltage is not known\n", $1, $3, FILENAME > "/dev/stderr"; bad = 1; next }
    $5 != "LVCMOS18" { printf "set_pin_assignment { %s } { LOCATION = %s; IOSTANDARD = %s; }\n", $3, $1, $5 }
    END { exit bad }' "$1" > "$2"
}
