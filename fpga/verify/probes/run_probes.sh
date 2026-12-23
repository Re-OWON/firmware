#!/bin/bash
# Memory mapping probes (build host, cwd = the tree root): emit the RAM shapes of probes/mem_probes.py and synthesize them
# with the quick synth of the build tools. Last line: VERDICT probes <cell counts per probe>.
#   bash fpga/verify/probes/run_probes.sh
set -e
O=fpga/build/probes; mkdir -p $O; ABS=$PWD
(cd fpga && ${AMARANTH_PY:-python3} -m verify.probes.mem_probes $ABS/$O)
bash toolchain/nextpnr_eg4/probe.sh $O | tee $O/probes.txt
echo "VERDICT probes $(tr '\n' ';' < $O/probes.txt)"
