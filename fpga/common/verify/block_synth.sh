#!/usr/bin/env bash
# Synthesis numbers of every block and of the core top (or the blocks named as arguments), without
# simulation. Run from
# the directory that holds fpga/ and toolchain/; needs yosys and the quick-synthesis script of the
# build tools:
#   AMARANTH_PY=<python with amaranth> bash fpga/common/verify/block_synth.sh [BLOCK...]
# One line per block: BLOCK <name> LUT= FF= carry= BRAM= B32K= MULT= levels= (LUT = LUT4 + 2 x LUT5
# + 4 x LUT6).
B=block_synth; O=$PWD/fpga/build/block_synth; mkdir -p "$O"
. fpga/common/verify/lib.sh
[ $# -gt 0 ] || set -- frontend trigger recorder store readout stats xy compose gen fectl lvds_capture setup_bus facade top
failed=0
for b in "$@"; do
  (cd fpga && ${AMARANTH_PY:-python3} -m scope.emit "$b" "$O") > "$O/$b.emit" 2>&1 || { echo "BLOCK $b emit FAILED, see $O/$b.emit"; failed=1; continue; }
  synth "$O" "$b" > "$O/$b.synth" 2>&1
  [ -z "$SYNF" ] || { echo "BLOCK $b synthesis unusable:$SYNF, see $O/$b.synth"; tail -n 5 "$O/$b.synth"; failed=1; continue; }
  echo "BLOCK $b LUT=$LUT FF=$FF carry=$(cnt AL_MAP_ADDER) BRAM=$BRAM B32K=$B32K MULT=$MULT levels=$DEPTH"
done
echo "VERDICT block_synth $([ $failed = 0 ] && echo PASS || echo FAIL)"
[ $failed = 0 ]
