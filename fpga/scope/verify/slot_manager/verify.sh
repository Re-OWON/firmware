#!/usr/bin/env bash
# Slot manager and segment table (docs/developer/47-record-contract.md), three runs: main = slot_manager.v
# alone and table = segment_table.v alone, every output in every clock against the record model
# (../model/replay.py, tb_replay.v); race = tb_slot_manager.v, both blocks with a small writer in
# front. Then damages (damages.tsv) and quick synthesis. Checks per undamaged run: checks.tsv. Exit
# 0 only when the last line is `VERDICT slot_manager PASS ...` (format: fpga/common/verify/README.md). Run
# from the directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/scope/verify/slot_manager/verify.sh [undamaged | damages]
set -e
B=slot_manager; O=fpga/build/verify_$B; V=fpga/scope/verify/$B; mkdir -p $O/full
. fpga/common/verify/lib.sh; . fpga/common/verify/damage.sh
# one set for all runs: it does not depend on the design. The vectors lie in the first folder, the
# bench of each block in its own
VEC=$(mktemp -d "$O/vectors.XXXXXX"); VECT=$(mktemp -d "$O/vectors_table.XXXXXX")
$PY fpga/scope/verify/model/replay.py slot_manager "$VEC" segment_table "$VECT" > $O/vectors.log; tail -3 $O/vectors.log
dut() {   # VARIANT TREE DIR
  (cd "$2" && case $1 in
    main) $PY -m scope.emit slot_manager "$ABS/$3" ;;
    table) $PY -m scope.emit segment_table "$ABS/$3" ;;
    *) $PY -m scope.emit slot_manager "$ABS/$3" && $PY -m scope.emit segment_table "$ABS/$3" ;;
  esac)
}
sim() {   # VARIANT DIR OUT
  local VVP_ARGS
  case $1 in
    main) VVP_ARGS="+vectors=$ABS/$VEC/bench.txt"
          run_tb fpga/scope/verify/model/tb_replay.v "$3" "$2/slot_manager.v fpga/scope/verify/port_rules/port_rules.v" "-I $VEC" ;;
    table) VVP_ARGS="+vectors=$ABS/$VECT/bench.txt"
           run_tb fpga/scope/verify/model/tb_replay.v "$3" "$2/segment_table.v" "-I $VECT" ;;
    *) run_tb $V/tb_$B.v "$3" "$2/slot_manager.v $2/segment_table.v fpga/scope/verify/port_rules/port_rules.v" "-I $2" ;;
  esac
}
python3 -I fpga/common/verify/check_names.py $V/damages.tsv race $V/tb_$B.v
python3 -I fpga/common/verify/check_names.py $V/damages.tsv main "$VEC/ports.vh" fpga/scope/verify/model/tb_replay.v
python3 -I fpga/common/verify/check_names.py $V/damages.tsv table "$VECT/ports.vh" fpga/scope/verify/model/tb_replay.v
dut race fpga $O/full
damages_only
R=PASS
good table; simok "$OK" "$BAD" || R=FAIL; TABLE=$OK/$BAD
good race; simok "$OK" "$BAD" || R=FAIL; RACE=$OK/$BAD
good main; simok "$OK" "$BAD" || R=FAIL; SIM=$OK/$BAD
damages; [ "$DMG_OK" = 1 ] || R=FAIL
synth $O/full slot_manager segment_table
verdict $R "sim=$SIM table=$TABLE race=$RACE dmg=$DMG"
