#!/bin/bash
# Cosim model key (cwd = the tree root): sha of the emitted top AND every file compiled into the model (wrapper, C harness,
# primitives) AND the tool and flags that build it: the `$VL --version` line, the Verilator flag line, the OPT_* make
# variables, the C++ compiler line and the harness compile/link flags. Two job trees with the same RTL but a different
# wrapper, or the same sources built by another Verilator version or another flag set, never share the model directory
# vl_s7top_<key> or libcosim_s7top_<key>.so (one tree once overwrote the lib of another).
# Used by build.sh and v3stim/run.sh; the toolchain/verilator/bench.sh configs reach it through the COSIM_* variables below.
# This file is also the one definition of those flags: `. fpga/verify/cosim/libkey.sh` (build.sh) sets the variables and
# prints nothing; `bash fpga/verify/cosim/libkey.sh` prints the key.
#   VL                 the verilator binary (default verilator, as build.sh)
#   COSIM_VL_FLAGS     extra Verilator flags, appended to the base line   (bench config field 2)
#   OPT_FAST OPT_SLOW OPT_GLOBAL   Verilator's make variables, given to make only when set   (fields 3-5)
#   COSIM_GXX_FLAGS    extra flags of the harness g++ line (compile and link), appended   (field 6)
#   CXX                the C++ compiler of model and harness (default g++)   (field 7)
# Switch: +define+CS_EXTCLK in COSIM_VL_FLAGS = the clocks come from the C harness instead of delays in cosim_top.v; then
# --timing becomes --no-timing and the harness gets -DCS_EXTCLK. Both land in the key, so the two forms never share a model.
VL=${VL:-verilator}
TIMING=--timing EXTCLK_DEF=
case " ${COSIM_VL_FLAGS:-} " in *" +define+CS_EXTCLK "*) TIMING=--no-timing EXTCLK_DEF=" -DCS_EXTCLK" ;; esac
VL_BASE_FLAGS="$TIMING -j 8 --default-language 1364-2005 -O3 --x-assign fast --x-initial fast -Wno-fatal -Wno-lint -Wno-style -Wno-UNOPTFLAT -Wno-MULTIDRIVEN -Wno-COMBDLY -Wno-TIMESCALEMOD -Wno-INITIALDLY -CFLAGS -fPIC"
VL_FLAGS="$VL_BASE_FLAGS ${COSIM_VL_FLAGS:-}"
GXX=${CXX:-g++}
GXX_BASE_FLAGS="-O2 -fPIC -shared -std=c++20 -fcoroutines$EXTCLK_DEF"
GXX_FLAGS="$GXX_BASE_FLAGS ${COSIM_GXX_FLAGS:-}"
GXX_LIBS="-pthread -latomic"
[ "${BASH_SOURCE[0]}" = "$0" ] || return 0
{
  cat fpga/build/top/top.v fpga/verify/cosim/cosim_top.v toolchain/cosim/cosim_c.cpp toolchain/sim/eg4_prims.v
  echo "VL: $($VL --version 2>&1 | head -1)"
  echo "VL_FLAGS: $VL_FLAGS"
  echo "OPT: fast=${OPT_FAST:-} slow=${OPT_SLOW:-} global=${OPT_GLOBAL:-}"
  echo "CXX: $GXX $($GXX --version 2>&1 | head -1)"
  echo "GXX: $GXX_FLAGS | $GXX_LIBS"
} | sha256sum | cut -c1-16
