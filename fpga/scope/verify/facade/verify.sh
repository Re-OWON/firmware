#!/usr/bin/env bash
# Host register interface: Amaranth simulation of Facade(), damages, quick synthesis. Variants: v3 =
# the register interface, f1 = a FIFO element that becomes valid inside a read, rows = the checks of
# the register table alone (part of v3), link = the same checks on the board with a serial link to the
# ADC (HDS_BOARD=hds2102_ls). What each checks: README.md beside this file; format of the
# last line, `VERDICT facade PASS|FAIL ...`, and exit status: fpga/common/verify/README.md.
# Run from the directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/scope/verify/facade/verify.sh [undamaged | damages]
set -e
B=facade; O=fpga/build/verify_$B; V=fpga/scope/verify/$B; TB=$V; mkdir -p $O/full $O/base
. fpga/common/verify/lib.sh; . fpga/common/verify/damage.sh
BASE=$O/base   # empty: the testbench runs the Python source, no generated file
(cd fpga && $PY -m scope.emit $B "$ABS/$O/full")
dut() { cp -r "$2/." "$3/"; }
sim() {
  local tb=$TB/tb_v3.py group=$1 log=$O/$3.log rc=0 why board=
  case $1 in rows | link) group=v3; tb=$TB/tb_rows.py ;; esac
  [ "$1" != link ] || board=hds2102_ls
  # GF_PREFLIGHT: syntax check only
  if [ -n "${GF_PREFLIGHT:-}" ]; then
    $PY -c 'import ast, sys; ast.parse(open(sys.argv[1]).read())' $tb || echo "PREFLIGHT-FAIL $tb does not compile" >&2
    return 0
  fi
  (cd fpga && HDS_BOARD=$board timeout "${TB_TIMEOUT:-3600}" $PY "$ABS/$tb" "$ABS/$2") > "$log" 2>&1 || rc=$?
  [ $rc != 124 ] || echo "TIMEOUT after ${TB_TIMEOUT:-3600} s" >> "$log"
  grep '^BAD\|^TIMEOUT' "$log" | head -5 >&2 || true
  why=; if grep -q '^TIMEOUT' "$log"; then why=TIMEOUT; elif ! grep -q "^RESULT $group ok=" "$log"; then why="no RESULT $group, exit status $rc: $(tail -1 "$log")"
  elif [ $rc != 0 ] && ! grep -q '^RESULT .* bad=[1-9]' "$log"; then why="exit status $rc without a BAD row"; fi
  [ -z "$why" ] || { echo "void run ($log): $why" >&2; return 0; }
  sed -n "s/^RESULT $group ok=\([0-9]*\) bad=\([0-9]*\).*$/\1 \2/p" "$log" | tail -1
}
damages_only
good v3; V3OK=$OK; V3BAD=$BAD
good f1; F1OK=$OK; F1BAD=$BAD
good link; LINKOK=$OK; LINKBAD=$BAD
[ ! -f $O/good_v3.log ] || grep '^SWEEP ' $O/good_v3.log || true
damages
synth $O/full $B
simok "$V3OK" "$V3BAD" && simok "$F1OK" "$F1BAD" && simok "$LINKOK" "$LINKBAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "v3=$V3OK/$V3BAD f1=$F1OK/$F1BAD link=$LINKOK/$LINKBAD v3dmg=$DMARKS"
