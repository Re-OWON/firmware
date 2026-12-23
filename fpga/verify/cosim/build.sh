#!/bin/bash
# Co-simulation model build (build host, cwd = the tree root; run by fpga/verify/v3stim/run.sh): emit the top, Verilate it
# inside fpga/verify/cosim/cosim_top.v and link the C harness of the build tools -> the model library libcosim_s7top_<sha>.so
# (+ a libcosim_s7top.so copy; loaded by fpga/verify/cosim/cosim_new.py, raw bus values). Last line: "built ... in N s"
# or "BUILD FAIL first errors: ...".   bash fpga/verify/cosim/build.sh
# VL_EXTRA: extra verilator args (diagnosis probes, e.g. '+define+PROBE0=...', read via cs_probe0).
set -e
O=fpga/build/top; mkdir -p $O toolchain/ext/cosim
(cd fpga && ${AMARANTH_PY:-python3} -m hds307s.emit top $PWD/../$O)
# obj dir + .so per model key (libkey.sh: top.v + wrapper + harness + primitives), so parallel build-host jobs (they share
# the model directory) never overwrite each other's model; v3stim/run.sh loads libcosim_s7top_<key>.so of its own tree (S7TOP_LIB)
SHA=$(bash fpga/verify/cosim/libkey.sh)
# probe builds (VL_EXTRA) get their own model name: a probed lib never replaces the plain one in the shared model directory
[ -n "${VL_EXTRA:-}" ] && SHA=${SHA}_p$(echo "$VL_EXTRA" | sha256sum | cut -c1-8)
M=toolchain/ext/cosim/vl_s7top_$SHA
VL=${VL:-verilator}; $VL --version
T0=$(date +%s)
# Verilator copy with the open DFF CE/SR tied (2-state: EG4_Z = 0 -> keep_reg would never load); top.v unchanged
python3 fpga/verify/cosim/vl_tie.py $O/top.v $O/top_vl.v
# on failure the LAST lines carry the first errors (callers often show only the tail of the log)
fail() { tail -30 $M.build.log; echo "BUILD FAIL first errors: $(grep -m3 -E '%Error|error:|Killed|signal' $M.build.log | cut -c1-200 | tr '\n' '|')"; exit 1; }
$VL --cc --build --timing -j 8 --default-language 1364-2005 -O3 --x-assign fast --x-initial fast \
  -Wno-fatal -Wno-lint -Wno-style -Wno-UNOPTFLAT -Wno-MULTIDRIVEN -Wno-COMBDLY -Wno-TIMESCALEMOD \
  -Wno-INITIALDLY $VL_EXTRA -CFLAGS -fPIC --top-module cosim_top --Mdir $M fpga/verify/cosim/cosim_top.v $O/top_vl.v \
  toolchain/sim/eg4_prims.v > $M.build.log 2>&1 || fail
VR=$($VL --getenv VERILATOR_ROOT)
g++ -O2 -fPIC -shared -std=c++20 -fcoroutines -I$M -I$VR/include -I$VR/include/vltstd toolchain/cosim/cosim_c.cpp \
  $M/Vcosim_top__ALL.a $M/libverilated.a -pthread -latomic -o toolchain/ext/cosim/libcosim_s7top_$SHA.so >> $M.build.log 2>&1 \
  || fail
# provenance (job trees on the build host share the model directory via symlink): a runner compares this sha with its own tree's top.v
# before and after each s7top run
[ -n "${VL_EXTRA:-}" ] && { echo "built toolchain/ext/cosim/libcosim_s7top_$SHA.so (probe)"; exit 0; }
cp toolchain/ext/cosim/libcosim_s7top_$SHA.so toolchain/ext/cosim/libcosim_s7top.so.$$ && mv toolchain/ext/cosim/libcosim_s7top.so.$$ toolchain/ext/cosim/libcosim_s7top.so
echo $SHA > toolchain/ext/cosim/libcosim_s7top.sha
echo "built toolchain/ext/cosim/libcosim_s7top.so ($(cat toolchain/ext/cosim/libcosim_s7top.sha)) in $(( $(date +%s) - T0 )) s"
