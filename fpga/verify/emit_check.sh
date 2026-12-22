#!/bin/bash
# Emit check (build host, cwd = hds307s/): emit <block> and the top, iverilog compile both with the EG4 simulation
# primitives, the undriven input negative test (top with trigger.timebase not connected must fail), the two unnamed net
# negative tests (emit.py must refuse a Signal and a memory port without a name) and the four of the chip level (a clock
# domain that the chip does not define, an input that chip.py does not connect, a misspelt clock net, an output pin
# without a driver), then the register table self-check (regmap_v3.py check() + --block-sources) and the unread-settings
# negative test. Last line on success: EMIT_CHECK <block> PASS.
#   bash fpga/verify/emit_check.sh <block>
set -e
. fpga/verify/ivl.sh   # iverilog -> ivl: a port-width mismatch fails the compile
B=$1; O=fpga/build/$B; mkdir -p $O
ABS=$PWD; T=fpga/verify/emit_damages.tsv   # the source changes of the negative tests
for t in $B top; do
  (cd fpga && ${AMARANTH_PY:-python3} -m hds307s.emit $t $ABS/$O)
  M=$t; [ $t = chip ] && M=hds307s_fpga
  ivl -g2005 -o $O/$t.vvp -s $M $O/$t.v toolchain/sim/eg4_prims.v toolchain/sim/eg4_logic_sim.v \
    || { echo "iverilog $t FAIL"; exit 1; }   # '&& echo' would hide a failed compile from set -e
  echo "iverilog $t OK"
done
# undriven input negative test (hds307s/port_check.py): in a copied tree the connection of trigger.timebase is removed, so
# that input would be a silent constant 0; emit must refuse the top with the name of the input. The undamaged top emitted
# above. Fresh mktemp dir under fpga/build (no deletes).
D=$(mktemp -d "$ABS/fpga/build/undriven_dmg.XXXXXX"); mkdir "$D/fpga" "$D/toolchain"
cp -r fpga/hds307s "$D/fpga/"; cp toolchain/amaranth_pin.txt "$D/toolchain/"   # emit.py reads its pin from there
python3 -I -B fpga/verify/damage.py apply $T 1 "$D/fpga/hds307s/top.py"
if (cd "$D/fpga" && env -u HDS_REDUCED -u HDS_TEST_FLAG ${AMARANTH_PY:-python3} -m hds307s.emit top "$D" > "$D/emit.log" 2>&1); then
  echo "UNDRIVEN damage (trigger.timebase not connected) emitted: NOT caught"; exit 1
fi
grep -q 'emit top FAILED: undriven inputs .*: top\.trigger\.timebase$' "$D/emit.log" || {
  tail -5 "$D/emit.log"; echo "UNDRIVEN damage failed without the error of the check"; exit 1; }
echo "UNDRIVEN damage caught: trigger.timebase ($D/emit.log)"
# negative tests of the emit itself (emit.py): a copied tree with one unnamed Signal / memory port, or with a clock domain
# that the chip does not define (port_check.py foreign_ports), a chip-level input without a connection (undriven) or a
# misspelt clock net (clocks.py), must FAIL with the text of its line in $T
python3 -I fpga/verify/damage.py list $T > "$D/damages.list"
for n in 3 4 5 6 7 8; do
  IFS=$'\t' read -r _ file blk want _ < <(sed -n "${n}p" "$D/damages.list")
  N=$(mktemp -d "$ABS/fpga/build/emit_dmg.XXXXXX"); mkdir "$N/fpga" "$N/toolchain"
  cp -r fpga/hds307s "$N/fpga/"; cp toolchain/amaranth_pin.txt "$N/toolchain/"
  python3 -I -B fpga/verify/damage.py apply $T $n "$N/fpga/hds307s/$file"
  if (cd "$N/fpga" && ${AMARANTH_PY:-python3} -m hds307s.emit $blk "$N" > "$N/emit.log" 2>&1); then
    echo "EMIT damage ($file) emitted: NOT caught"; exit 1
  fi
  grep -qF -- "$want" "$N/emit.log" || {
    tail -5 "$N/emit.log"; echo "EMIT damage ($file) failed without its error"; exit 1; }
  echo "EMIT damage caught: $file ($N/emit.log)"
done
# unread-settings negative test (regmap_v3.unread_settings): a copied tree where the zip row sinks into
# the recorder again (it never reads zip) must FAIL the block-source check with its error text.
Z=$(mktemp -d "$ABS/fpga/build/unread_dmg.XXXXXX"); cp -r fpga/hds307s "$Z/"
python3 -I -B fpga/verify/damage.py apply $T 2 "$Z/hds307s/rows_readout.py"
if python3 -I -B "$Z/hds307s/regmap_v3.py" --no-docs --block-sources > "$Z/check.log" 2>&1; then
  echo "UNREAD damage (recorder zip sink re-added) passed the check: NOT caught"; exit 1
fi
grep -q 'settings field no block source reads: recorder\.zip' "$Z/check.log" || {
  tail -5 "$Z/check.log"; echo "UNREAD damage failed without the unread-settings error"; exit 1; }
echo "UNREAD damage caught: recorder.zip ($Z/check.log)"
python3 -I -B fpga/hds307s/regmap_v3.py --no-docs --block-sources && echo "EMIT_CHECK $B PASS"   # docs/46 stale compare: MCU host test docs46_current.rs, not an RTL gate
