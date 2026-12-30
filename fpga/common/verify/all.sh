#!/usr/bin/env bash
# Run the self-tests of the checkers (selftests.sh), then every block's verify.sh (or the blocks
# named as arguments), one after the other, and print the VERDICT lines.
# Exit 0 only when all pass. A passing verdict without synthesis (a line with the word
# synth=not-run: no synthesis tools on this machine) is marked in the last line:
# `ALL PASS n/n synth=not-run`. Run from the directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/common/verify/all.sh [BLOCK...]
# Logs: fpga/build/verify_<block>.log
[ $# -gt 0 ] || set -- model frontend trigger trig_align port_rules slot_manager record_writer record_capture prefetch readout stats xy compose gen fectl lvds_capture setup_bus link facade chip restore
mkdir -p fpga/build; failed=0; unsynth=
bash fpga/common/verify/selftests.sh | tee fpga/build/verify_selftests.log | grep '^BAD\|^VERDICT'; selftests=${PIPESTATUS[0]}
for b in "$@"; do
  bash fpga/*/verify/"$b"/verify.sh > "fpga/build/verify_$b.log" 2>&1; rc=$?
  line=$(grep "^VERDICT $b " "fpga/build/verify_$b.log" | tail -1)
  echo "${line:-VERDICT $b FAIL no VERDICT line, see fpga/build/verify_$b.log}"
  case $rc:$line in "0:VERDICT $b PASS "*) ;; *) failed=$((failed + 1)) ;; esac
  case $line in *synth=not-run*) unsynth=" synth=not-run" ;; esac
done
R=FAIL; [ $failed != 0 ] || [ "$selftests" != 0 ] || R=PASS
echo "ALL $R $(($# - failed))/$#$unsynth"
[ $R = PASS ]
