#!/bin/bash
# Co-simulation model build (cwd = the tree root; run by fpga/verify/v3stim/run.sh): emit the top,
# Verilate it inside fpga/verify/cosim/cosim_top.v and link the C harness of the build tools -> the
# model library libcosim_s7top_<sha>.so (+ a libcosim_s7top.so copy; loaded by
# fpga/verify/cosim/cosim_new.py, raw bus values). Last line: "built ... in N s (verilate_s=..
# compile_s=..)"
# or "BUILD FAIL first errors: ...".   bash fpga/verify/cosim/build.sh
# Model form: the default model (activity-gated, clang++; needs yosys, clang++, ld.lld) unless
# COSIM_PLAIN=1 or another COSIM_* / OPT_* / CXX variable is set; the first output line names it
# (libkey.sh has the flags and the rules). COSIM_DAMAGE=<register>: the gated model with one wrong
# next state (libkey.sh), own key; it is never copied to libcosim_s7top.so. VL_EXTRA: extra
# verilator args (diagnosis probes, e.g. '+define+PROBE0=...', read via cs_probe0): the plain form,
# own key.
set -e
# flags, tool and OPT_* of the model: the one definition in libkey.sh (it also keys the model name
# on them) (`|| exit`: set -e alone does not stop at the `return 1 || exit 1` of a sourced file)
. fpga/verify/cosim/libkey.sh || exit 1
# COSIM_ENV (bench config field 9, e.g. NIX_HARDENING_ENABLE= for the nix compiler wrapper):
# exported for everything below
[ -z "${COSIM_ENV:-}" ] || export $COSIM_ENV
# COSIM_OUT: another model/lib directory (toolchain/verilator/bench.sh builds into a fresh one of
# its own); default = the shared one
E=${COSIM_OUT:-toolchain/ext/cosim}
O=fpga/build/top; mkdir -p $O $E
(cd fpga && ${AMARANTH_PY:-python3} -m hds307s.emit top $PWD/../$O)
# obj dir + .so per model key (libkey.sh: top.v + wrapper + harness + primitives + Verilator version
# and flags), so parallel jobs (they share the model directory) never overwrite each other's model;
# v3stim/run.sh loads libcosim_s7top_<key>.so of its own tree (S7TOP_LIB)
SHA=$(bash fpga/verify/cosim/libkey.sh)
# a probe build (VL_EXTRA) has its own key (libkey.sh): a probed lib never replaces the plain one in
# the shared model directory
M=$E/vl_s7top_$SHA
echo "model form: $COSIM_FORM (key $SHA)${COSIM_DAMAGE:+ DAMAGED next state of $COSIM_DAMAGE}"
$VL --version
T0=$(date +%s.%N)
# Verilator copy with the open DFF CE/SR tied (2-state: EG4_Z = 0 -> keep_reg would never load);
# top.v unchanged
python3 fpga/verify/cosim/vl_tie.py $O/top.v $O/top_vl.v
fail() { tail -30 $M.build.log; echo "BUILD FAIL first errors: $(grep -m3 -E '%Error|error:|Killed|signal' $M.build.log | cut -c1-200 | tr '\n' '|')"; exit 1; }
# two steps instead of `--build` (the same make call, `make -C Mdir -f Vcosim_top.mk -j N`) so the
# log gets verilate_s and compile_s
J=$(echo "$VL_FLAGS" | sed -n 's/.*-j \([0-9][0-9]*\).*/\1/p')
RTL="$O/top_vl.v toolchain/sim/eg4_prims.v"
case "$VL_FLAGS" in *CS_GATED*)
  RTL=$M.gated.v; python3 fpga/verify/cosim/vl_flat.py $O/top_vl.v toolchain/sim/eg4_prims.v $M.flat.json > $M.build.log 2>&1 || fail
  python3 fpga/verify/cosim/vl_gate.py $M.flat.json fpga/verify/cosim/cosim_top.v $RTL --groups fpga/verify/cosim/vl_groups.json \
    ${COSIM_DAMAGE:+--damage "$COSIM_DAMAGE"} 2>> $M.build.log || fail ;;
esac
T1=$(date +%s.%N)
$VL --cc $VL_FLAGS $VL_EXTRA --top-module cosim_top --Mdir $M fpga/verify/cosim/cosim_top.v $RTL \
  >> $M.build.log 2>&1 || fail
T2=$(date +%s.%N)
# OPT_* and CXX go on the make command line: the generated makefile assigns them with `=`, which
# beats the environment
MV=(); for v in OPT_FAST OPT_SLOW OPT_GLOBAL CXX; do [ -z "${!v:-}" ] || MV+=("$v=${!v}"); done
[ -z "${COSIM_MAKE:-}" ] || MV+=($COSIM_MAKE)      # words, e.g. AR=llvm-ar for ThinLTO bitcode in the archives
make -C $M -f Vcosim_top.mk -j ${J:-8} "${MV[@]}" >> $M.build.log 2>&1 || fail
T3=$(date +%s.%N)
VR=$($VL --getenv VERILATOR_ROOT)
PREV=; case "$GXX_FLAGS" in *-DCS_ONEEVAL*) PREV=$(cosim_prev $M 2>> $M.build.log) || fail ;; esac
$GXX $GXX_FLAGS $PREV -I$M -I$VR/include -I$VR/include/vltstd toolchain/cosim/cosim_c.cpp \
  $M/Vcosim_top__ALL.a $M/libverilated.a $GXX_LIBS -o $E/libcosim_s7top_$SHA.so >> $M.build.log 2>&1 \
  || fail
T4=$(date +%s.%N)
# verilate_s = Verilator; compile_s = make of the model + g++ of the harness and link (M3 = both)
STAGES=$(awk -v a=$T1 -v b=$T2 -v d=$T4 'BEGIN { printf "verilate_s=%.1f compile_s=%.1f", b - a, d - b }')
# provenance (job trees share the model directory via symlink): a runner compares this sha with its
# own tree's top.v before and after each s7top run
[ -n "${VL_EXTRA:-}" ] && { echo "built $E/libcosim_s7top_$SHA.so (probe)"; exit 0; }
[ -n "${COSIM_DAMAGE:-}" ] && { echo "built $E/libcosim_s7top_$SHA.so (DAMAGED next state of $COSIM_DAMAGE)"; exit 0; }
cp $E/libcosim_s7top_$SHA.so $E/libcosim_s7top.so.$$ && mv $E/libcosim_s7top.so.$$ $E/libcosim_s7top.so
echo $SHA > $E/libcosim_s7top.sha
echo "built $E/libcosim_s7top.so ($(cat $E/libcosim_s7top.sha)) in $(printf %.0f $(awk -v a=$T0 -v b=$T4 'BEGIN { print b - a }')) s ($STAGES)"
