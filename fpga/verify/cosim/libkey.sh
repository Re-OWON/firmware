#!/bin/bash
# Cosim model key (cwd = hds307s/): sha of the emitted top AND every file compiled into the model (wrapper, C harness,
# primitives), so two gf -j trees with the same RTL but a different wrapper never share toolchain/ext/cosim/vl_s7top_<key>
# or libcosim_s7top_<key>.so (COSIM-LIBKEY V5068: mbase1 overwrote the v3s1 lib). Used by build.sh and v3stim/run.sh.
cat fpga/build/top/top.v fpga/verify/cosim/cosim_top.v toolchain/cosim/cosim_c.cpp toolchain/sim/eg4_prims.v | sha256sum | cut -c1-16
