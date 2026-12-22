#!/bin/sh
# [main] NI8-PKG-TOOLS D9 (ni8-diff review): per-file sha256 of the emitted RTL of THIS tree (the pnr job's own tree, same venv and
# yosys backend as the image build), line 1 = the tool versions. pnr.sh runs it once per job; s7pkg.sh copies the file into the
# package (pkg_diff_print.sh store); pkg_diff_print.sh print FAILs (via s7pkg pkgdiff_guard) on a live baseline whose line 1 differs.
#   sh fpga/verify/emit_sums_tree.sh OUT_FILE [TREE_ROOT]     (cwd or TREE_ROOT = hds307s/, gf: AMARANTH_PY = the Python that has Amaranth; PKG_EMIT_PY overrides it)
# Same targets as fpga/verify/emit_pair_sums.sh; no forced hash seed (the pinned Amaranth fork makes the text seed-independent). Sums of two hosts or venvs differ (V4285): compare only equal line 1.
OUT=$1; JT=${2:-.}; PY=${PKG_EMIT_PY:-${AMARANTH_PY:?set AMARANTH_PY to the Python that has Amaranth}}
T="frontend trigger recorder store readout stats compose gen fectl facade xy resample top chip"
[ -d "$JT/fpga" ] && [ -x "$PY" ] || { echo "EMIT SUMS none: no $JT/fpga or $PY"; exit 0; }
V=$($PY -c 'import sys, amaranth
from amaranth._toolchain.yosys import find_yosys
y = find_yosys(lambda v: True)
print("python=%s amaranth=%s yosys=%s" % (sys.version.split()[0], amaranth.__version__, ".".join(map(str, y.version()))))' 2>/dev/null) || V="python=? amaranth=? yosys=?"
O=$(mktemp -d) || exit 0
for t in $T; do (cd $JT/fpga && env -u HDS_BUILD $PY -m hds307s.emit $t $O > /dev/null 2>&1) || echo "EMIT SUMS EMITFAIL $t"; done
{ echo "# tools: $V"; (cd $O && sha256sum *.v); } > $OUT 2>/dev/null || rm -f $OUT
rm -f $O/*.v; rmdir $O
echo "EMIT SUMS $(head -1 $OUT 2>/dev/null): $(grep -vc '^#' $OUT 2>/dev/null || echo 0) files in $OUT"
