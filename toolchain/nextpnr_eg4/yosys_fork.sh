# sourced by fpga/verify/chip/pnr.sh / probe.sh / eg4_nlflow.sh (on gf, cwd hds307s/): YOSYS = the pinned yosys fork
# (toolchain/yosys_pin.txt, or the file of env YOSYS_PIN; tag eg4-<base>-N built from src.tar, build_yosys.sh). Refuses a missing build, a build
# whose pin.stamp differs from the pin file, and a binary whose `yosys -V` does not name "git sha1 <tag>," (the build sets it).
# YOSYS_FORK_BIN=PATH: use that yosys binary instead (an experimental build), no pin check.
if [ -n "${YOSYS_FORK_BIN:-}" ]; then
  YOSYS=$YOSYS_FORK_BIN; [ -x "$YOSYS" ] || { echo "YOSYS FORK: YOSYS_FORK_BIN=$YOSYS is not executable"; exit 1; }
  echo "YOSYS FORK: YOSYS_FORK_BIN=$YOSYS ($($YOSYS -V 2>/dev/null)) UNPINNED"
else
_yf_pin=${YOSYS_PIN:-toolchain/yosys_pin.txt}
_yf_tag=$(sed -n 's/^tag=//p' $_yf_pin | head -1)
YF=$PWD/toolchain/ext/yosys-$_yf_tag    # as build_yosys.sh
YOSYS=$YF/result/bin/yosys
[ -x $YOSYS ] || { echo "YOSYS FORK: missing $YOSYS (run sh toolchain/nextpnr_eg4/build_yosys.sh)"; exit 1; }
[ "$(cat $YF/pin.stamp 2>/dev/null)" = "$(grep -v '^#' $_yf_pin)" ] ||
  { echo "YOSYS FORK: stale build (pin.stamp != $_yf_pin, run build_yosys.sh)"; exit 1; }
$YOSYS -V 2>/dev/null | grep -q "git sha1 $_yf_tag," ||
  { echo "YOSYS FORK: REFUSED: $YOSYS -V does not name 'git sha1 $_yf_tag,' (got: $($YOSYS -V 2>&1 | head -1)); run build_yosys.sh"; exit 1; }
fi
# the abc of the same build: the one on PATH belongs to another yosys version
YOSYS_ABC=$(dirname "$(readlink -f "$YOSYS")")/yosys-abc
