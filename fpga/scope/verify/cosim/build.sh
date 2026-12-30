#!/bin/bash
# Co-simulation model build: `bash fpga/scope/verify/cosim/build.sh`, cwd = the tree root. Emits the top,
# Verilates it inside cosim_top.v and links the C harness toolchain/cosim/cosim_c.cpp into
# toolchain/ext/cosim/libcosim_s7top_<key>.so, with a copy libcosim_s7top.so. The first output line
# names the model form (fpga/scope/verify/cosim/README.md lists forms and variables). Last line: "built
# ... in N s (verilate_s=.. compile_s=..)", or "BUILD FAIL first errors: ..." and exit 1.
set -e
# Flags, tool and OPT_* of the model are defined in libkey.sh, which also puts them into the key.
# `|| exit`: set -e alone does not stop at the `return 1 || exit 1` of a sourced file
. fpga/scope/verify/cosim/libkey.sh || exit 1
# COSIM_ENV: exported for everything below, e.g. NIX_HARDENING_ENABLE= for the nix compiler wrapper
[ -z "${COSIM_ENV:-}" ] || export $COSIM_ENV
# COSIM_OUT: another directory for model and library (a fresh one of its own); without it the shared one
E=${COSIM_OUT:-toolchain/ext/cosim}
O=fpga/build/top; mkdir -p $O $E
(cd fpga && ${AMARANTH_PY:-python3} -m scope.emit top $PWD/../$O)
# One model directory and one library per key, so parallel jobs, which share the directory, never
# overwrite each other's model; v3stim/run.sh loads the library with the key of its own tree
SHA=$(bash fpga/scope/verify/cosim/libkey.sh)
# VL_EXTRA is part of the key: a probe build never replaces the model without probes
M=$E/vl_s7top_$SHA
echo "model form: $COSIM_FORM (key $SHA)${COSIM_DAMAGE:+ DAMAGED next state of $COSIM_DAMAGE}"
$VL --version
T0=$(date +%s.%N)
# The copy for Verilator has the open enable and reset pins of the DFF cells tied (vl_tie.py says
# why); top.v itself is not changed
python3 fpga/scope/verify/cosim/vl_tie.py $O/top.v $O/top_vl.v
fail() { tail -30 $M.build.log; echo "BUILD FAIL first errors: $(grep -m3 -E '%Error|error:|Killed|signal' $M.build.log | cut -c1-200 | tr '\n' '|')"; exit 1; }
# two steps instead of `--build` (the same make call, `make -C Mdir -f Vcosim_top.mk -j N`) so the
# log gets verilate_s and compile_s
J=$(echo "$VL_FLAGS" | sed -n 's/.*-j \([0-9][0-9]*\).*/\1/p')
RTL="$O/top_vl.v toolchain/sim/eg4_prims.v"
case "$VL_FLAGS" in *CS_GATED*)
  RTL=$M.gated.v; python3 fpga/scope/verify/cosim/vl_flat.py $O/top_vl.v toolchain/sim/eg4_prims.v $M.flat.json > $M.build.log 2>&1 || fail
  python3 fpga/scope/verify/cosim/vl_gate.py $M.flat.json fpga/scope/verify/cosim/cosim_top.v $RTL --groups fpga/scope/verify/cosim/vl_groups.json \
    ${COSIM_DAMAGE:+--damage "$COSIM_DAMAGE"} 2>> $M.build.log || fail ;;
esac
T1=$(date +%s.%N)
$VL --cc $VL_FLAGS $VL_EXTRA --top-module cosim_top --Mdir $M fpga/scope/verify/cosim/cosim_top.v $RTL \
  >> $M.build.log 2>&1 || fail
T2=$(date +%s.%N)
# OPT_* and CXX go on the make command line: the generated makefile assigns them with `=`, which
# beats the environment
MV=(); for v in OPT_FAST OPT_SLOW OPT_GLOBAL CXX; do [ -z "${!v:-}" ] || MV+=("$v=${!v}"); done
# COSIM_MAKE: words, e.g. AR=llvm-ar for ThinLTO bitcode in the archives
[ -z "${COSIM_MAKE:-}" ] || MV+=($COSIM_MAKE)
make -C $M -f Vcosim_top.mk -j ${J:-8} "${MV[@]}" >> $M.build.log 2>&1 || fail
T3=$(date +%s.%N)
VR=$($VL --getenv VERILATOR_ROOT)
PREV=; case "$GXX_FLAGS" in *-DCS_ONEEVAL*) PREV=$(cosim_prev $M 2>> $M.build.log) || fail ;; esac
$GXX $GXX_FLAGS $PREV -I$M -I$VR/include -I$VR/include/vltstd toolchain/cosim/cosim_c.cpp \
  $M/Vcosim_top__ALL.a $M/libverilated.a $GXX_LIBS -o $E/libcosim_s7top_$SHA.so >> $M.build.log 2>&1 \
  || fail
T4=$(date +%s.%N)
# verilate_s = Verilator; compile_s = make of the model, compile and link of the harness
STAGES=$(awk -v a=$T1 -v b=$T2 -v d=$T4 'BEGIN { printf "verilate_s=%.1f compile_s=%.1f", b - a, d - b }')
# The .sha file names the build that libcosim_s7top.so is a copy of. A probed or damaged model never
# becomes that copy: the two lines below end the script before it
[ -n "${VL_EXTRA:-}" ] && { echo "built $E/libcosim_s7top_$SHA.so (probe)"; exit 0; }
[ -n "${COSIM_DAMAGE:-}" ] && { echo "built $E/libcosim_s7top_$SHA.so (DAMAGED next state of $COSIM_DAMAGE)"; exit 0; }
cp $E/libcosim_s7top_$SHA.so $E/libcosim_s7top.so.$$ && mv $E/libcosim_s7top.so.$$ $E/libcosim_s7top.so
echo $SHA > $E/libcosim_s7top.sha
echo "built $E/libcosim_s7top.so ($(cat $E/libcosim_s7top.sha)) in $(printf %.0f $(awk -v a=$T0 -v b=$T4 'BEGIN { print b - a }')) s ($STAGES)"
