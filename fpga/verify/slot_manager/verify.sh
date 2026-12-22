#!/usr/bin/env bash
# Slot manager and segment table (docs/47 sections 4 to 6): the port values that the record model writes for each clock
# (section 10.6) on the emitted blocks, two hand-written rows, damages, quick synthesis. Exit 0 only when the last line is
# `VERDICT slot_manager PASS ...` (format: fpga/verify/README.md). Run from the directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/verify/slot_manager/verify.sh
set -e
B=slot_manager; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full $O/model
. fpga/verify/lib.sh; . fpga/verify/damage.sh
ROWS="sequence_live_ring port_commands port_restart port_random_0 port_random_1 port_random_2 port_random_3"
# the columns that tb_slot_manager.v reads, in its order. An undefined digit is driven as f and compared as z = any value
INPUTS="run stop_req restart mode single_sweep seg_sel take_xy.want take_xy.kind take_host.want take_host.kind
  progress.busy progress.live progress.ended progress.extent progress.event"
OUTPUTS="writer.start writer.drop writer.finish writer.stop writer.ring writer.mode table.rd_ring table.rd_extent
  take_xy.done take_xy.record take_host.done take_host.record stopped done_any seg_count record_done seg_time"
# shellcheck disable=SC2086
$PY fpga/verify/model/selftest.py --vectors "$O/model" $ROWS > "$O/model.log" || { tail -5 "$O/model.log"; exit 1; }
N=0
for row in $ROWS; do for f in "$O/model/$row".*.vec; do
  awk -v inputs="$INPUTS" -v outputs="$OUTPUTS" '
    NR == 1 { for (i = 1; i <= NF; i++) at[$i] = i
              n = split(inputs, name); all = n + split(outputs, more)
              for (i = n + 1; i <= all; i++) name[i] = more[i - n]
              for (i = 1; i <= all; i++) if (!(name[i] in at)) { print "no column " name[i] > "/dev/stderr"; exit 1 }
              next }
    { line = $1
      for (i = 1; i <= all; i++) { value = $at[name[i]]; gsub(/x/, i <= n ? "f" : "z", value); line = line " " value }
      print line }' "$f" > "$O/full/$N.vec"
  echo "file $N = $(basename "$f")"; N=$((N + 1))
done; done
printf '`define FILES %d\n`define VECTORS "%s"\n' "$N" "$ABS/$O/full" > "$O/full/vectors.vh"
dut() { (cd "$2" && $PY -m hds307s.emit slot_manager "$ABS/$3" && $PY -m hds307s.emit segment_table "$ABS/$3"); }
sim() { run_tb $V/tb_$B.v "$3" "$2/slot_manager.v $2/segment_table.v fpga/verify/recorder/port_rules.v" "-I $2"; }
dut main fpga $O/full
good main; SOK=$OK; SBAD=$BAD
damages
synth $O/full slot_manager segment_table
simok "$SOK" "$SBAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$SOK/$SBAD dmg=$DMG"
