#!/usr/bin/env bash
# Host register interface: tb_v3.py runs Facade() under amaranth.sim (bus in clock steps, then on a
# nanosecond time base),
# damages, quick synthesis of the emitted facade.
# The testbench counts two groups of checks; each is a variant: v3 = the register interface, f1 = a
# FIFO element that becomes valid inside a read (either returned and popped, or underrun event and
# kept). Both must pass. Variant rows = the checks of the register table alone (tb_rows.py);
# tb_v3.py runs the same checks in its v3 group, and the damages of the register table are judged in
# variant rows. Damages that must be caught: damages.tsv. Checks per undamaged run: checks.tsv. Exit
# 0 only when the last line is `VERDICT facade PASS ... v3dmg=<id>+...` (format:
# fpga/verify/README.md). Run from the directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/verify/facade/verify.sh
set -e
B=facade; O=fpga/build/verify_$B; V=fpga/verify/$B; TB=$V; mkdir -p $O/full $O/base $O/tables
. fpga/verify/lib.sh; . fpga/verify/damage.sh
BASE=$O/base   # empty: the testbench runs the Python source, no generated file
(cd fpga && $PY -m hds307s.emit $B "$ABS/$O/full")
dut() { cp -r "$2/hds307s" "$3/"; }
sim() {
  local tb=$TB/tb_v3.py group=$1 log=$O/$3.log rc=0 why
  if [ "$1" = rows ]; then group=v3; tb=$TB/tb_rows.py; fi
  # GF_PREFLIGHT: syntax check only
  if [ -n "${GF_PREFLIGHT:-}" ]; then
    $PY -c 'import ast, sys; ast.parse(open(sys.argv[1]).read())' $tb || echo "PREFLIGHT-FAIL $tb does not compile" >&2
    return 0
  fi
  (cd fpga && timeout "${TB_TIMEOUT:-3600}" $PY "$ABS/$tb" "$ABS/$2") > "$log" 2>&1 || rc=$?
  [ $rc != 124 ] || echo "TIMEOUT after ${TB_TIMEOUT:-3600} s" >> "$log"
  grep '^BAD\|^TIMEOUT' "$log" | head -5 >&2 || true
  why=; if grep -q '^TIMEOUT' "$log"; then why=TIMEOUT; elif ! grep -q "^RESULT $group ok=" "$log"; then why="no RESULT $group, exit status $rc: $(tail -1 "$log")"
  elif [ $rc != 0 ] && ! grep -q '^RESULT .* bad=[1-9]' "$log"; then why="exit status $rc without a BAD row"; fi
  [ -z "$why" ] || { echo "void run ($log): $why" >&2; return 0; }
  sed -n "s/^RESULT $group ok=\([0-9]*\) bad=\([0-9]*\).*$/\1 \2/p" "$log" | tail -1
}
good v3; V3OK=$OK; V3BAD=$BAD
good f1; F1OK=$OK; F1BAD=$BAD
[ ! -f $O/good_v3.log ] || grep '^SWEEP ' $O/good_v3.log || true
# file names in the table may also be given from the directory that holds fpga/; damage.sh wants
# them from fpga/hds307s/
cp $V/checks.tsv $O/tables/; sed 's|^fpga/hds307s/||' $V/damages.tsv > $O/tables/damages.tsv
V=$O/tables damages
synth $O/full $B
simok "$V3OK" "$V3BAD" && simok "$F1OK" "$F1BAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "v3=$V3OK/$V3BAD f1=$F1OK/$F1BAD v3dmg=$DMARKS"
