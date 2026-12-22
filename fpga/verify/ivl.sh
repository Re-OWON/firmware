# iverilog with the port-width guard (a testbench port width must match the module port), sourced by every fpga/verify/<blk>/verify.sh: same arguments
# as iverilog. A port-width mismatch (iverilog "Port N (x) of module M expects W bit(s), given V." + Padding / Pruning) means a tb
# still wires an old port shape: the compile counts as failed (non-zero exit), so the caller's "BAD iverilog" path
# voids the run. The compile messages stay on stderr (kept in the job log).
ivl() {
  _ivl_log=$(mktemp)
  iverilog "$@" 2> "$_ivl_log"; _ivl_rc=$?
  cat "$_ivl_log" >&2
  if grep -qE 'expects [0-9]+ bit\(s\), given [0-9]+' "$_ivl_log"; then
    echo "BAD port width (TB-PORTW): $(grep -cE 'expects [0-9]+ bit\(s\), given [0-9]+' "$_ivl_log") mismatch(es) above" >&2
    _ivl_rc=1
  fi
  rm -f "$_ivl_log"
  return $_ivl_rc
}
