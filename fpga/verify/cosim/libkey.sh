#!/bin/bash
# Cosim model key (cwd = the tree root): sha of the emitted top AND every file compiled into the
# model (wrapper, C harness, primitives) AND the tool and flags that build it: the `$VL --version`
# line, the Verilator flag line, the OPT_* make variables, the C++ compiler line and the harness
# compile/link flags. Two job trees with the same RTL but a different wrapper, or the same sources
# built by another Verilator version or another flag set, never share the model directory
# vl_s7top_<key> or libcosim_s7top_<key>.so (one tree once overwrote the lib of another). Used by
# build.sh and v3stim/run.sh; the toolchain/verilator/bench.sh configs reach it through the
# variables below. This file is also the one definition of the model flags: `.
# fpga/verify/cosim/libkey.sh` (build.sh) sets the variables and prints nothing; `bash
# fpga/verify/cosim/libkey.sh` prints the key. THE MODEL FORM. A build with none of COSIM_* / OPT_*
# / CXX set (and no VL_EXTRA) is the DEFAULT model: clocks from the C harness, one eval per rising
# edge, activity-gated top, clang++ with lld, the flag values under "default values" below (the
# config d_gate of toolchain/verilator/configs; 15.5x to 16.7x faster than the plain model,
# results/round3.md). The PLAIN model (delays in cosim_top.v, --timing, g++, no gating) is built by
# ONE switch: COSIM_PLAIN=1. Any other COSIM_* / OPT_* / CXX variable set (and COSIM_PLAIN=1) turns
# the default off and its value is added to the plain flags. A probe build (VL_EXTRA, build.sh:
# PROBE0, PROBE1, WRLOG, RDLOG, which read
# inner names of the design) is the plain form by itself, and VL_EXTRA is part of its key. The form is in $COSIM_FORM (default | plain | custom).
#   VL                 the verilator binary (default verilator, as build.sh)
#   COSIM_PLAIN        1 = the plain model (see above)
#   COSIM_VL_FLAGS     extra Verilator flags, appended to the base line   (bench config field 2)
#   OPT_FAST OPT_SLOW OPT_GLOBAL   Verilator's make variables, given to make only when set   (fields 3-5)
#   COSIM_GXX_FLAGS    extra flags of the harness C++ line (compile and link), appended   (field 6)
#   CXX                the C++ compiler of model and harness (default g++; CXX=g++ counts as not set)   (field 7)
#   COSIM_ENV          NAME=value words exported for the whole build, an empty value is exported empty   (field 9)
#   COSIM_DAMAGE       <register>: the gated model with bit 0 of the next state of that register of the top inverted (vl_gate.py
#                      --damage), for the proof that a comparison with the plain model sees a wrong gated model; own key, no other form
#   COSIM_MAKE         NAME=value words on the make command line of the model, where `=` lines of verilated.mk (AR, LINK) beat the environment   (field 10)
# Tools: a form that needs clang++ / ld.lld (CXX or -fuse-ld=lld) or yosys (CS_GATED) stops with a
# message naming the missing one. clang++ and ld.lld are looked for in `nix-shell -p clang lld` when
# not on PATH (a job on the build farm has no such environment); yosys is not (YOSYS names another
# binary). Switch: +define+CS_EXTCLK in COSIM_VL_FLAGS = the clocks come from the C harness instead
# of delays in cosim_top.v; then --timing becomes --no-timing and the harness gets -DCS_EXTCLK. Both
# land in the key, so the two forms never share a model. Switch: +define+CS_GATED (with CS_ONEEVAL)
# = the model is built from the activity-gated copy of the top (vl_flat.py + vl_gate.py, groups in
# vl_groups.json; needs yosys). No inner names of the design in it: probe builds (VL_EXTRA with
# PROBE0, WRLOG ..) use the plain form. Switch: +define+CS_ONEEVAL (needs CS_EXTCLK) = one eval per
# rising clock edge, no eval at a falling edge (cosim_top.v, cosim_c.cpp).
VL=${VL:-verilator}
# every nix stdenv shell (the job shell of the build farm too) exports CXX=g++: that is the plain
# default compiler, not a choice
[ "${CXX:-}" != g++ ] || unset CXX
if [ -n "${COSIM_PLAIN:-}" ]; then COSIM_FORM=plain
elif [ -n "${VL_EXTRA:-}" ]; then COSIM_FORM=plain
elif [ -z "${COSIM_VL_FLAGS:-}${OPT_FAST:-}${OPT_SLOW:-}${OPT_GLOBAL:-}${COSIM_GXX_FLAGS:-}${CXX:-}${COSIM_ENV:-}${COSIM_MAKE:-}" ]; then
  COSIM_FORM=default
  # default values (the one home of the d_gate flags)
  # unset first: a variable exported empty would hand its value to the `bash libkey.sh` of build.sh,
  # which then sees a custom form
  unset COSIM_VL_FLAGS OPT_FAST OPT_SLOW OPT_GLOBAL COSIM_GXX_FLAGS CXX COSIM_ENV COSIM_MAKE
  COSIM_VL_FLAGS="+define+CS_EXTCLK +define+CS_ONEEVAL +define+CS_GATED -CFLAGS -fno-semantic-interposition"
  OPT_FAST=-O2 OPT_SLOW=-O2 OPT_GLOBAL=-O2
  COSIM_GXX_FLAGS="-fuse-ld=lld -Wl,-Bsymbolic-functions"
  CXX=clang++
else COSIM_FORM=custom; fi
if [ "$COSIM_FORM" != plain ] || [ -n "${COSIM_VL_FLAGS:-}${OPT_FAST:-}${OPT_SLOW:-}${OPT_GLOBAL:-}${COSIM_GXX_FLAGS:-}${CXX:-}" ]; then
  # tools of the flags: a missing one stops here, with its name (return = sourced by build.sh under
  # set -e, exit = run as a script)
  cosim_need() { command -v "$1" > /dev/null || { echo "libkey.sh: $1 not found on PATH ($2)" >&2; return 1; }; }
  _tools=
  case "${CXX:-}" in clang*) _tools="$CXX" ;; esac
  case " ${COSIM_GXX_FLAGS:-} " in *" -fuse-ld=lld "*) _tools="$_tools ld.lld" ;; esac
  _miss=; for _t in $_tools; do command -v $_t > /dev/null || _miss="$_miss $_t"; done
  if [ -n "$_miss" ] && command -v nix-shell > /dev/null; then
    _p=$(nix-shell -p clang lld --run 'for t in clang++ ld.lld; do dirname "$(command -v $t)"; done' 2> /dev/null | paste -sd:) && PATH=$PATH:$_p
  fi
  for _t in $_tools; do cosim_need $_t "model form $COSIM_FORM, nix-shell -p clang lld has it" || { return 1 2> /dev/null || exit 1; }; done
  case " ${COSIM_VL_FLAGS:-} " in *" +define+CS_GATED "*) cosim_need "${YOSYS:-yosys}" "CS_GATED builds the activity-gated top (vl_flat.py); on the build farm it is there" || { return 1 2> /dev/null || exit 1; } ;; esac
fi
TIMING=--timing EXTCLK_DEF=
case " ${COSIM_VL_FLAGS:-} " in *" +define+CS_EXTCLK "*) TIMING=--no-timing EXTCLK_DEF=" -DCS_EXTCLK" ;; esac
case " ${COSIM_VL_FLAGS:-} " in *" +define+CS_ONEEVAL "*) EXTCLK_DEF="$EXTCLK_DEF -DCS_ONEEVAL" ;; esac
# cosim_prev MDIR: the harness define CS_PREV of a CS_ONEEVAL model = its clock edge memories
# (cosim_c.cpp). Fails when a memory is not one of a clk bit, or when the model has falling-edge
# logic: then the falling edge needs an eval and CS_ONEEVAL is wrong for this top.
cosim_prev() {
  local v p=
  ! grep -q '@(negedge' "$1"/Vcosim_top___024root__*.cpp || { echo "cosim_prev: the model has falling-edge logic" >&2; return 1; }
  for v in $(grep -ohE '__Vtrigprevexpr_h\w+' "$1"/Vcosim_top___024root.h | sort -u); do
    cat "$1"/Vcosim_top___024root__*.cpp | tr -s ' \n' ' ' | grep -qE "[.]$v = [(]1U & [(][^;]*__VprimaryPorts[.]clk[)]( >> 1U)?[)]+;" \
      || { echo "cosim_prev: $v is not the memory of a clk bit" >&2; return 1; }
    p="$p,top->rootp->$v"
  done
  [ -n "$p" ] || { echo "cosim_prev: no clock memory found" >&2; return 1; }
  echo "-DCS_PREV=${p#,}"
}
VL_BASE_FLAGS="$TIMING -j 8 --default-language 1364-2005 -O3 --x-assign fast --x-initial fast -Wno-fatal -Wno-lint -Wno-style -Wno-UNOPTFLAT -Wno-MULTIDRIVEN -Wno-COMBDLY -Wno-TIMESCALEMOD -Wno-INITIALDLY -CFLAGS -fPIC"
VL_FLAGS="$VL_BASE_FLAGS ${COSIM_VL_FLAGS:-}"
case "${COSIM_DAMAGE:+damage} $VL_FLAGS" in
  damage*CS_GATED*) ;;
  damage*) echo "libkey.sh: COSIM_DAMAGE needs the gated model, this is the form $COSIM_FORM" >&2; return 1 2> /dev/null || exit 1 ;;
esac
GXX=${CXX:-g++}
GXX_BASE_FLAGS="-O2 -fPIC -shared -std=c++20 -fcoroutines$EXTCLK_DEF"
GXX_FLAGS="$GXX_BASE_FLAGS ${COSIM_GXX_FLAGS:-}"
GXX_LIBS="-pthread -latomic"
[ "${BASH_SOURCE[0]}" = "$0" ] || return 0
{
  cat fpga/build/top/top.v fpga/verify/cosim/vl_tie.py fpga/verify/cosim/cosim_top.v toolchain/cosim/cosim_c.cpp toolchain/sim/eg4_prims.v
  echo "VL: $($VL --version 2>&1 | head -1)"
  echo "VL_FLAGS: $VL_FLAGS"
  echo "OPT: fast=${OPT_FAST:-} slow=${OPT_SLOW:-} global=${OPT_GLOBAL:-}"
  echo "CXX: $GXX $($GXX --version 2>&1 | head -1)"
  echo "GXX: $GXX_FLAGS | $GXX_LIBS"
  # only when set (a probe build): the key of a build without it is unchanged
  [ -z "${VL_EXTRA:-}" ] || echo "VL_EXTRA: $VL_EXTRA"
  # only when set, so the key of a build without them stays the one it had before these two existed
  case "$VL_FLAGS" in *CS_GATED*) cat fpga/verify/cosim/vl_flat.py fpga/verify/cosim/vl_gate.py fpga/verify/cosim/vl_groups.json; ${YOSYS:-yosys} -V ;; esac
  [ -z "${COSIM_DAMAGE:-}" ] || echo "DAMAGE: $COSIM_DAMAGE"
  [ -z "${COSIM_ENV:-}" ] || echo "ENV: $COSIM_ENV"
  [ -z "${COSIM_MAKE:-}" ] || echo "MAKE: $COSIM_MAKE"
} | sha256sum | cut -c1-16
