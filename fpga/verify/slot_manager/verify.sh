#!/usr/bin/env bash
# Slot manager and segment table (docs/47 sections 4 to 6), three runs:
#   main   slot_manager.v alone, every output in every clock against the record model (`fpga/verify/model/README.md`, "Port values of each clock"; bench: ../model/replay.py,
#          tb_replay.v), with the port rules of port_rules/port_rules.v on its writer ports
#   table  segment_table.v alone, the same way
#   race   tb_slot_manager.v: both blocks with a small writer in front, the orders of take, finish and restart that the vectors
#          hardly reach, expected from the rules of docs/47
# Damages, quick synthesis. Damages that must be caught: damages.tsv. Checks per undamaged run: checks.tsv. Exit 0 only when the
# last line is `VERDICT slot_manager PASS ...` (format: fpga/verify/README.md). Run from the directory that holds fpga/ and
# toolchain/:
#   AMARANTH_PY=<python with amaranth> bash fpga/verify/slot_manager/verify.sh
set -e
B=slot_manager; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full
. fpga/verify/lib.sh; . fpga/verify/damage.sh
# one set for all runs: it does not depend on the design. The vectors lie in the first folder, the bench of each block in its own
VEC=$(mktemp -d "$O/vectors.XXXXXX"); VECT=$(mktemp -d "$O/vectors_table.XXXXXX")
$PY fpga/verify/model/replay.py slot_manager "$VEC" segment_table "$VECT" > $O/vectors.log; tail -3 $O/vectors.log
dut() {   # VARIANT TREE DIR
  (cd "$2" && case $1 in
    main) $PY -m hds307s.emit slot_manager "$ABS/$3" ;;
    table) $PY -m hds307s.emit segment_table "$ABS/$3" ;;
    *) $PY -m hds307s.emit slot_manager "$ABS/$3" && $PY -m hds307s.emit segment_table "$ABS/$3" ;;
  esac)
}
sim() {   # VARIANT DIR OUT
  local VVP_ARGS
  case $1 in
    main) VVP_ARGS="+vectors=$ABS/$VEC/bench.txt"
          run_tb fpga/verify/model/tb_replay.v "$3" "$2/slot_manager.v fpga/verify/port_rules/port_rules.v" "-I $VEC" ;;
    table) VVP_ARGS="+vectors=$ABS/$VECT/bench.txt"
           run_tb fpga/verify/model/tb_replay.v "$3" "$2/segment_table.v" "-I $VECT" ;;
    *) run_tb $V/tb_$B.v "$3" "$2/slot_manager.v $2/segment_table.v fpga/verify/port_rules/port_rules.v" "-I $2" ;;
  esac
}
python3 -I fpga/verify/model/check_names.py $V/damages.tsv race $V/tb_$B.v
python3 -I fpga/verify/model/check_names.py $V/damages.tsv main "$VEC/ports.vh" fpga/verify/model/tb_replay.v
python3 -I fpga/verify/model/check_names.py $V/damages.tsv table "$VECT/ports.vh" fpga/verify/model/tb_replay.v
dut race fpga $O/full
R=PASS
good table; simok "$OK" "$BAD" || R=FAIL; TABLE=$OK/$BAD
good race; simok "$OK" "$BAD" || R=FAIL; RACE=$OK/$BAD
good main; simok "$OK" "$BAD" || R=FAIL; SIM=$OK/$BAD
damages; [ "$DMG_OK" = 1 ] || R=FAIL
synth $O/full slot_manager segment_table
verdict $R "sim=$SIM table=$TABLE race=$RACE dmg=$DMG"
