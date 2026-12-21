# Shared by the block verify.sh (sourced; build host, cwd = hds307s/; after B, O, V, ABS are set): . fpga/verify/lib.sh
[ -n "$GF_PREFLIGHT" ] || . toolchain/heavy_guard.sh   # review 2026-12-21-desktop-heavy-fable D4: block verify.sh = build host only
# PY: the amaranth venv python, one definition (AMARANTH_PY overrides it for a local run).
PY=${AMARANTH_PY:-$HOME/amaranth-venv/bin/python}
VVP_ARGS=   # vvp plusargs of the next run_tb (a block sets it around its damage runs, e.g. gen +QUICK, frontend +short)
# synf FILE: prints " synth=FAILED" when the quick synth in FILE never produced numbers (so LUT=0 can not read as a
# PASS): "yosys FAILED", "YOSYS FORK: missing" (off gf) or no stat line (no "levels=") at all. Prints nothing when fine.
synf() { if grep -q "yosys FAILED\|YOSYS FORK: missing" "$1" || ! grep -q "levels=" "$1"; then echo " synth=FAILED"; fi; }
# run_tb TB OUT "SRCS" "ARGS" -> "ok bad" (empty when the compile failed or the tb printed no RESULT line):
# iverilog TB + SRCS + the EG4 primitives (-I $O: the block's fields.vh; ARGS = extra iverilog args, e.g. a -P tb
# parameter) into $O/OUT.vvp, vvp it (+ $VVP_ARGS) in $TB_CWD (default hds307s/; trigger's reference tb reads its vector
# file from $O) into $O/OUT.log (stdbuf -oL: a timeout-cut run keeps its lines, TB-LOGBUF); the first 20 BAD lines go to stderr. The old binary is removed first: a damaged
# netlist that does not compile must not rerun the previous binary (a stale binary would read as caught).
run_tb() {
  rm -f $O/$2.vvp; ivl -g2005 -I $O $4 -o $O/$2.vvp $1 $3 toolchain/sim/eg4_prims.v \
    || { echo "BAD iverilog ($2: no RESULT = run void, damage not caught)" >&2; return; }
  (cd "${TB_CWD:-.}" && stdbuf -oL vvp -n "$ABS/$O/$2.vvp" $VVP_ARGS > "$ABS/$O/$2.log"); grep BAD $O/$2.log | head -20 >&2 || true
  sed -n 's/^RESULT ok=\([0-9]*\) bad=\([0-9]*\)$/\1 \2/p' $O/$2.log
}
# simok OK BAD: true when the run produced a RESULT with ok > 0 and bad = 0.
simok() { [ -n "$1" ] && [ "$1" -gt 0 ] 2> /dev/null && [ "$2" = 0 ]; }
# synth DIR MOD...: the quick synth (toolchain/nextpnr_eg4/probe.sh) of the emitted DIR -> $O/synth.txt (and the log);
# sets S (its text), SYNF (synf), LUT FF BRAM B32K MULT (cell sums) and DEPTH (the levels= values, comma-joined).
synth() {
  bash toolchain/nextpnr_eg4/probe.sh "$@" | tee $O/synth.txt
  S=$(cat $O/synth.txt); SYNF=$(synf $O/synth.txt)   # a failed quick synth must not read as 0 cells
  LUT=$(cnt LUT); FF=$(cnt 'DFF|_FF|REG'); B32K=$(cnt BRAM32K); BRAM=$(( $(cnt BRAM) - B32K )); MULT=$(cnt MULT18)
  DEPTH=$(echo "$S" | grep -o "levels=[0-9-]*" | cut -d= -f2 | paste -sd,)
}
cnt() { echo "$S" | grep -oE "[A-Za-z0-9_\$]*($1)[A-Za-z0-9_\$]*=[0-9]+" | awk -F= '{s+=$2} END{print s+0}'; }
# verdict R "FIELDS": the last line of a block verify.sh (format: fpga/verify/README.md; parsed by toolchain/gate.sh):
# VERDICT <B> <R> FIELDS LUT=.. FF=.. BRAM=.. B32K=.. MULT=.. depth=..[ synth=FAILED]; a failed quick synth makes the
# run void, never a PASS (R -> FAIL-synth). Call synth first.
verdict() {
  local r=$1; [ -z "$SYNF" ] || r=FAIL-synth
  echo "VERDICT $B $r $2 LUT=$LUT FF=$FF BRAM=$BRAM B32K=$B32K MULT=$MULT depth=$DEPTH$SYNF"
}
