# Shared by every fpga/verify/<block>/verify.sh. Run from the directory that holds fpga/ and toolchain/.
#
# A verify.sh sets B (block name), O (output directory) and V (its own directory), sources this file, emits the design and
# defines two functions:
#   dut VARIANT TREE DIR   emit the module under test of VARIANT from the package TREE/hds307s into DIR
#   sim VARIANT DIR OUT    run the testbench of VARIANT on the files in DIR, log to $O/OUT.log, print "ok bad"
#                          (print nothing when the run is void: compile error, timeout, no RESULT line)
# It then calls `good VARIANT` (undamaged run), `damages` (damage.sh), `synth` and `verdict`. BASE is the directory of
# generated files that each run starts from (default $O/full).
#
# From the environment: AMARANTH_PY (Python with Amaranth, default python3), TB_TIMEOUT (seconds per simulation),
# GF_PREFLIGHT (set: vvp and yosys are stubs, only emits and compiles count).
ABS=$PWD
PY=${AMARANTH_PY:-python3}
BASE=$O/full
VVP_ARGS=   # vvp plusargs of run_tb
export PYTHONDONTWRITEBYTECODE=1
. fpga/verify/ivl.sh

# void_log LOG: the reason why a simulation log is no result, or nothing
void_log() {
  if grep -q '^TIMEOUT' "$1"; then echo TIMEOUT; elif ! grep -q '^RESULT ok=[0-9]* bad=[0-9]*$' "$1"; then echo "no RESULT"; fi
}

# run_vvp BINARY OUT [ARGS]: simulate, print "ok bad"; a run cut by TB_TIMEOUT gets a TIMEOUT line in its log
run_vvp() {
  local bin=$ABS/$1 log=$ABS/$O/$2.log rc=0 why; shift 2
  (cd "${TB_CWD:-.}" && timeout "${TB_TIMEOUT:-3600}" stdbuf -oL vvp -n "$bin" "$@" > "$log") || rc=$?
  [ $rc != 124 ] || echo "TIMEOUT after ${TB_TIMEOUT:-3600} s" >> "$log"
  grep '^BAD\|^TIMEOUT' "$log" | head -20 >&2 || true
  why=$(void_log "$log"); [ -z "$why" ] || { echo "void run ($log): $why" >&2; return 0; }
  sed -n 's/^RESULT ok=\([0-9]*\) bad=\([0-9]*\)$/\1 \2/p' "$log" | tail -1
}

# run_tb TB OUT "SOURCES" ["IVERILOG ARGS"]: compile TB + SOURCES + the EG4 primitives (include directory $O), simulate
# with $VVP_ARGS, print "ok bad". A failed compile runs nothing.
run_tb() {
  # shellcheck disable=SC2086
  ivl -g2005 $4 -I "$O" -o "$O/$2.vvp" "$1" $3 toolchain/sim/eg4_prims.v || { echo "void run ($2): iverilog failed" >&2; return 0; }
  # shellcheck disable=SC2086
  run_vvp "$O/$2.vvp" "$2" $VVP_ARGS
}

# simok OK BAD: at least one check ran and none failed
simok() { [ -n "$1" ] && [ "$1" -gt 0 ] 2> /dev/null && [ "$2" = 0 ]; }

# expect_checks NAME OK BAD: print "ok bad"; the checks run must equal the number in checks.tsv (NAME TAB number). A
# difference is one more bad: a testbench row was skipped, or rows were added and the table needs the new number.
expect_checks() {
  local want ok=$2 bad=$3
  want=$(awk -F'\t' -v n="$1" '$1 == n {print $2}' "$V/checks.tsv")
  if [ -n "$ok" ] && [ "$((ok + bad))" != "$want" ]; then
    echo "BAD rows run: $1 has $((ok + bad)) checks, $V/checks.tsv expects ${want:-no number for it}" >&2; bad=$((bad + 1))
  fi
  echo "$ok $bad"
}

# good VARIANT: the undamaged run of VARIANT, once; sets OK and BAD (empty = void). It takes the same way as a damage run:
# an unchanged copy of the package is emitted and simulated.
# src_copy DIR: a fresh copy of the package below DIR in the layout of the tree (fpga/hds307s, toolchain/amaranth_pin.txt:
# emit.py reads its pin from there); prints the directory that holds hds307s/
src_copy() {
  local t
  t=$(mktemp -d "$1/src.XXXXXX") && mkdir "$t/fpga" "$t/toolchain" && cp -r fpga/hds307s "$t/fpga/" &&
    cp toolchain/amaranth_pin.txt "$t/toolchain/" && echo "$t/fpga"
}
GOOD=" "
good() {
  local d=$O/good_$1 r=$O/good_$1.result t
  case $GOOD in *" $1 "*) ;; *)
    GOOD="$GOOD$1 "; : > "$r"; mkdir -p "$d"; cp -r "$BASE/." "$d/"
    t=$(src_copy "$O")
    if dut "$1" "$t" "$d" > "$O/good_$1.emit" 2>&1; then
      OK=; BAD=; read -r OK BAD <<< "$(sim "$1" "$d" "good_$1")" || true
      expect_checks "$1" "$OK" "$BAD" > "$r"
    else
      cat "$O/good_$1.emit"; echo "undamaged $1: emit failed"
    fi
    read -r OK BAD < "$r" || true
    echo "undamaged $1: ok=${OK:-none} bad=${BAD:-none}"
    [ ! -f "$O/good_$1.log" ] || grep '^INFO' "$O/good_$1.log" | head -40 || true ;;
  esac
  OK=; BAD=; read -r OK BAD < "$r" || true
}

# synth DIR MODULE...: quick synthesis (the probe script of the nextpnr EG4 flow) of the emitted DIR; sets LUT FF BRAM B32K MULT
# (LUT = LUT4 + 2 x LUT5 + 4 x LUT6)
# (cell sums), DEPTH (logic levels per module) and SYNF (not empty: synth=FAILED or synth=not-run, see synf)
synth() {
  quick_synth "$O/synth.txt" "$@"; SYNF=$(synf "$O/synth.txt"); S=$(cat "$O/synth.txt")
  LUT=$(( $(cnt LUT4) + 2 * $(cnt '[$]lut_5') + 4 * $(cnt '[$]lut_6') )); FF=$(cnt 'DFF|_FF|REG'); B32K=$(cnt BRAM32K); BRAM=$(( $(cnt BRAM) - B32K )); MULT=$(cnt MULT18)
  DEPTH=$(echo "$S" | grep -o "levels=[0-9-]*" | cut -d= -f2 | paste -sd,) || true
}
# quick_synth FILE DIR MODULE...: the cell counts to FILE. A tree without the probe script (a published export carries no
# synthesis tools) writes the line `synth=not-run` instead: the counts stay 0 and the result rests on simulation and damages.
quick_synth() {
  local out=$1; shift
  if [ ! -f toolchain/nextpnr_eg4/probe.sh ]; then echo "synth=not-run" | tee "$out"; return 0; fi
  bash toolchain/nextpnr_eg4/probe.sh "$@" | tee "$out"
}
# synf FILE: " synth=not-run" (no probe script), " synth=FAILED" (script ran, no usable numbers), or nothing
synf() {
  if grep -q "^synth=not-run" "$1"; then echo " synth=not-run"
  elif grep -q "yosys FAILED\|YOSYS FORK: missing" "$1" || ! grep -q "levels=" "$1"; then echo " synth=FAILED"; fi
}
cnt() { echo "$S" | grep -oE "[A-Za-z0-9_\$]*($1)[A-Za-z0-9_\$]*=[0-9]+" | awk -F= '{s+=$2} END{print s+0}'; }

# verdict RESULT "FIELDS": print the VERDICT line (format: fpga/verify/README.md; the gate script reads it) and end the
# script: exit 0 only for PASS. A failed quick synthesis turns every result into FAIL-synth; a missing one (synth=not-run)
# leaves the result as it is and the maintainers' gate refuses the word.
verdict() {
  local r=$1; [ "$SYNF" != " synth=FAILED" ] || r=FAIL-synth
  echo "VERDICT $B $r $2 LUT=$LUT FF=$FF BRAM=$BRAM B32K=$B32K MULT=$MULT depth=$DEPTH$SYNF"
  [ "$r" = PASS ] || exit 1
  exit 0
}
