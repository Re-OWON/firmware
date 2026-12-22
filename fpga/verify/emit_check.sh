#!/bin/bash
# Emit check (build host, cwd = hds307s/): emit <block> and the top, iverilog compile both with the EG4 simulation
# primitives, the port ledger negative test (product top with trigger.timebase unwired must fail), the two unnamed net
# negative tests (emit.py must refuse a Signal and a memory port without a name), then the register
# table self-check (regmap_v3.py check() + --block-sources) and the unread-settings negative test. Last line on success: EMIT_CHECK <block> PASS.
#   toolchain/gf.sh run -j -n NAME -i fpga -- bash fpga/verify/emit_check.sh <block>
set -e
. fpga/verify/ivl.sh   # iverilog -> ivl: a port-width mismatch fails the compile (TB-PORTW)
B=$1; O=fpga/build/$B; mkdir -p $O
ABS=$PWD; T=fpga/verify/emit_damages.tsv   # the source changes of the negative tests
for t in $B top; do
  (cd fpga && ${AMARANTH_PY:-python3} -m hds307s.emit $t $ABS/$O)
  M=$t; [ $t = chip ] && M=hds307s_fpga
  ivl -g2005 -o $O/$t.vvp -s $M $O/$t.v toolchain/sim/eg4_prims.v toolchain/sim/eg4_logic_sim.v \
    fpga/hds307s/eg4_async.v || { echo "iverilog $t FAIL"; exit 1; }   # '&& echo' would hide a failed compile from set -e
  echo "iverilog $t OK"
done
# port ledger negative test (top.py PortLedger): a copied tree with one block port left unwired (trigger dropped from
# the timebase list: trigger.timebase, an In member = a silent constant 0) must FAIL to emit top with the ledger's
# error text; the undamaged top emitted above. Fresh mktemp dir under fpga/build (no deletes).
D=$(mktemp -d "$ABS/fpga/build/ledger_dmg.XXXXXX"); mkdir "$D/fpga" "$D/toolchain"
cp -r fpga/hds307s "$D/fpga/"; cp toolchain/amaranth_pin.txt "$D/toolchain/"   # emit.py reads its pin from there
python3 -I -B fpga/verify/damage.py apply $T 1 "$D/fpga/hds307s/top.py"
if (cd "$D/fpga" && env -u HDS_REDUCED -u HDS_TEST_FLAG ${AMARANTH_PY:-python3} -m hds307s.emit top "$D" > "$D/emit.log" 2>&1); then
  echo "LEDGER damage (trigger.timebase unwired) emitted: NOT caught"; exit 1
fi
grep -q 'top: port ledger: unwired block ports.*trigger\.timebase' "$D/emit.log" || {
  tail -5 "$D/emit.log"; echo "LEDGER damage failed without the ledger error"; exit 1; }
echo "LEDGER damage caught: trigger.timebase ($D/emit.log)"
# unnamed net negative tests (emit.py): the emit of a copied tree with one unnamed Signal / memory port must FAIL with
# the text of its line in $T
python3 -I fpga/verify/damage.py list $T > "$D/damages.list"
for n in 3 4; do
  IFS=$'\t' read -r _ file blk want _ < <(sed -n "${n}p" "$D/damages.list")
  N=$(mktemp -d "$ABS/fpga/build/unnamed_dmg.XXXXXX"); mkdir "$N/fpga" "$N/toolchain"
  cp -r fpga/hds307s "$N/fpga/"; cp toolchain/amaranth_pin.txt "$N/toolchain/"
  python3 -I -B fpga/verify/damage.py apply $T $n "$N/fpga/hds307s/$file"
  if (cd "$N/fpga" && ${AMARANTH_PY:-python3} -m hds307s.emit $blk "$N" > "$N/emit.log" 2>&1); then
    echo "UNNAMED damage ($file) emitted: NOT caught"; exit 1
  fi
  grep -qF -- "$want" "$N/emit.log" || {
    tail -5 "$N/emit.log"; echo "UNNAMED damage ($file) failed without the unnamed-net error"; exit 1; }
  echo "UNNAMED damage caught: $file ($N/emit.log)"
done
# unread-settings negative test (regmap_v3.unread_settings, review 12-17 D2): a copied tree where the zip row sinks into
# the recorder again (it never reads zip: F1-04) must FAIL the block-source check with its error text.
Z=$(mktemp -d "$ABS/fpga/build/unread_dmg.XXXXXX"); cp -r fpga/hds307s "$Z/"
python3 -I -B fpga/verify/damage.py apply $T 2 "$Z/hds307s/regmap_v3.py"
if python3 -I -B "$Z/hds307s/regmap_v3.py" --no-docs --block-sources > "$Z/check.log" 2>&1; then
  echo "UNREAD damage (recorder zip sink re-added) passed the check: NOT caught"; exit 1
fi
grep -q 'settings field no block source reads: recorder\.zip' "$Z/check.log" || {
  tail -5 "$Z/check.log"; echo "UNREAD damage failed without the unread-settings error"; exit 1; }
echo "UNREAD damage caught: recorder.zip ($Z/check.log)"
python3 -I -B fpga/hds307s/regmap_v3.py --no-docs --block-sources && echo "EMIT_CHECK $B PASS"   # docs/46 stale compare: MCU host test docs46_current.rs, not an RTL gate
