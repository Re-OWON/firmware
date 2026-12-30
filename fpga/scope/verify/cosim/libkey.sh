#!/bin/bash
# Flags and key of the co-simulation model; cwd = the tree root. Sourced by build.sh it sets the
# variables of the model build and prints nothing. `bash fpga/scope/verify/cosim/libkey.sh` prints the
# key: 16 hex digits of a sha256 over every source of the model, the tool versions and the flags.
# Two trees that differ in any of these never share a model directory vl_s7top_<key> or a library
# libcosim_s7top_<key>.so. The model forms (default, COSIM_PLAIN=1, custom) and the variables are
# described in fpga/scope/verify/cosim/README.md.
VL=${VL:-verilator}
# every nix stdenv shell exports CXX=g++: that is the plain default compiler, not a choice
[ "${CXX:-}" != g++ ] || unset CXX
if [ -n "${COSIM_PLAIN:-}" ]; then COSIM_FORM=plain
elif [ -n "${VL_EXTRA:-}" ]; then COSIM_FORM=plain
elif [ -z "${COSIM_VL_FLAGS:-}${OPT_FAST:-}${OPT_SLOW:-}${OPT_GLOBAL:-}${COSIM_GXX_FLAGS:-}${CXX:-}${COSIM_ENV:-}${COSIM_MAKE:-}" ]; then
  COSIM_FORM=default
  # The flags of the default model stand only here. Unset first: a variable that is exported empty
  # would hand its new value to the `bash libkey.sh` of build.sh, which then sees a custom form
  unset COSIM_VL_FLAGS OPT_FAST OPT_SLOW OPT_GLOBAL COSIM_GXX_FLAGS CXX COSIM_ENV COSIM_MAKE
  COSIM_VL_FLAGS="+define+CS_EXTCLK +define+CS_ONEEVAL +define+CS_GATED -CFLAGS -fno-semantic-interposition"
  OPT_FAST=-O2 OPT_SLOW=-O2 OPT_GLOBAL=-O2
  COSIM_GXX_FLAGS="-fuse-ld=lld -Wl,-Bsymbolic-functions"
  CXX=clang++
else COSIM_FORM=custom; fi
if [ "$COSIM_FORM" != plain ] || [ -n "${COSIM_VL_FLAGS:-}${OPT_FAST:-}${OPT_SLOW:-}${OPT_GLOBAL:-}${COSIM_GXX_FLAGS:-}${CXX:-}" ]; then
  # a missing tool stops here, with its name (return = sourced by build.sh under set -e, exit = run
  # as a script)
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
# cosim_prev MDIR: prints the harness define CS_PREV of a CS_ONEEVAL model, the list of the model's
# variables that hold the last value of a clock bit (used by toolchain/cosim/cosim_c.cpp). Fails
# when such a variable does not belong to a clk bit, and when the model has falling-edge logic: a
# falling edge would then need an eval, so CS_ONEEVAL would be wrong for this top.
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
  cat fpga/build/top/top.v fpga/scope/verify/cosim/vl_tie.py fpga/scope/verify/cosim/cosim_top.v toolchain/cosim/cosim_c.cpp toolchain/sim/eg4_prims.v
  echo "VL: $($VL --version 2>&1 | head -1)"
  echo "VL_FLAGS: $VL_FLAGS"
  echo "OPT: fast=${OPT_FAST:-} slow=${OPT_SLOW:-} global=${OPT_GLOBAL:-}"
  echo "CXX: $GXX $($GXX --version 2>&1 | head -1)"
  echo "GXX: $GXX_FLAGS | $GXX_LIBS"
  # only when set (a probe build), so a build without it has the key of the lines above
  [ -z "${VL_EXTRA:-}" ] || echo "VL_EXTRA: $VL_EXTRA"
  # the gating scripts are sources of the gated model only; the other variables count when set
  case "$VL_FLAGS" in *CS_GATED*) cat fpga/scope/verify/cosim/vl_flat.py fpga/scope/verify/cosim/vl_gate.py fpga/scope/verify/cosim/vl_groups.json; ${YOSYS:-yosys} -V ;; esac
  [ -z "${COSIM_DAMAGE:-}" ] || echo "DAMAGE: $COSIM_DAMAGE"
  [ -z "${COSIM_ENV:-}" ] || echo "ENV: $COSIM_ENV"
  [ -z "${COSIM_MAKE:-}" ] || echo "MAKE: $COSIM_MAKE"
} | sha256sum | cut -c1-16
