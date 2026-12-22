#!/bin/bash
# Emitted-RTL identity of the three images (build host, cwd = hds307s/): emit chip + top for product, test flag
# (HDS_TEST_FLAG=1 HDS_BUILD=beef) and unit (HDS_REDUCED=1), print one sha256 per file. Run before and after a host-only
# refactor of top.py / clocks.py / pads.py / chip.py / emit.py and compare the lists (same lines = identical RTL). Compare lists
# from the same host and venv only (desktop yosys backend differs from gf): never local vs gf.
#   toolchain/gf.sh run -j -n NAME -i fpga -- bash fpga/verify/image_emit_sums.sh
set -e
ABS=$PWD; O=fpga/build/image_emit_sums; mkdir -p $O
PY=${AMARANTH_PY:-python3}
for v in product test unit; do
  case $v in
    product) E="";;
    test) E="HDS_TEST_FLAG=1 HDS_BUILD=beef";;
    unit) E="HDS_REDUCED=1";;
  esac
  for t in chip top; do (cd fpga && env $E $PY -m hds307s.emit $t $ABS/$O/$v > /dev/null); done
done
(cd $O && sha256sum */*.v)
echo IMAGE_EMIT_SUMS DONE
