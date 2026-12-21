#!/bin/bash
# Memory mapping probes (build host, cwd = hds307s/): emit the RAM shapes of probes/mem_probes.py and synthesize them
# with the quick synth (toolchain/nextpnr_eg4/probe.sh). Last line: VERDICT probes <cell counts per probe>.
#   toolchain/gf.sh run -j -n NAME -i fpga -- bash fpga/verify/probes/run_probes.sh
set -e
O=fpga/build/probes; mkdir -p $O; ABS=$PWD
(cd fpga && ~/amaranth-venv/bin/python -m verify.probes.mem_probes $ABS/$O)
bash toolchain/nextpnr_eg4/probe.sh $O | tee $O/probes.txt
echo "VERDICT probes $(tr '\n' ';' < $O/probes.txt)"
