#!/bin/sh
# Per-file sha256 of the emitted RTL of THIS tree (same venv and yosys backend as the image
# build), line 1 = the tool versions. Sums of two hosts or venvs differ: compare only equal line 1.
#   sh fpga/common/verify/emit_sums_tree.sh OUT_FILE [TREE_ROOT]
# (cwd or TREE_ROOT = hds307s/; AMARANTH_PY = the Python that has Amaranth; PKG_EMIT_PY overrides)
# Exit 1 when a target was not emitted; 0 with `EMIT SUMS none` when there is no tree or no Python
# to emit with. Same targets as fpga/common/verify/emit_pair_sums.sh; no forced hash seed (the pinned
# Amaranth fork makes the text seed-independent).
OUT=$1; JT=${2:-.}; PY=${PKG_EMIT_PY:-${AMARANTH_PY:?set AMARANTH_PY to the Python that has Amaranth}}
T="frontend trigger recorder store readout stats compose gen fectl facade xy top chip"
[ "${HDS_IMAGE:-}" != restore ] || T=chip      # the restore chip has no blocks of its own to emit
[ -d "$JT/fpga" ] && [ -x "$PY" ] || { echo "EMIT SUMS none: no $JT/fpga or $PY"; exit 0; }
V=$($PY -c 'import sys, amaranth
from amaranth._toolchain.yosys import find_yosys
y = find_yosys(lambda v: True)
print("python=%s amaranth=%s yosys=%s" % (sys.version.split()[0], amaranth.__version__, ".".join(map(str, y.version()))))' 2>/dev/null) || V="python=? amaranth=? yosys=?"
O=$(mktemp -d) || exit 1; rc=0
for t in $T; do
  M="scope.emit $t"; [ "${HDS_IMAGE:-}" != restore ] || M=restore.emit
  (cd $JT/fpga && env -u HDS_BUILD $PY -m $M $O > /dev/null 2>&1) || { echo "EMIT SUMS EMITFAIL $t"; rc=1; }
done
{ echo "# tools: $V"; (cd $O && sha256sum *.v); } > $OUT 2>/dev/null || rm -f $OUT
rm -f $O/*.v; rmdir $O
echo "EMIT SUMS $(head -1 $OUT 2>/dev/null): $(grep -vc '^#' $OUT 2>/dev/null || echo 0) files in $OUT"
exit $rc
