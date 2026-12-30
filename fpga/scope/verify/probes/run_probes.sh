#!/bin/bash
# Memory mapping probes (cwd = the tree root): emit the RAM shapes of probes/mem_probes.py and
# synthesize them with the quick synth of the build tools. Last line: VERDICT probes PASS|FAIL <cell
# counts per probe>; PASS = every probe has exactly the block RAM cells of expect.tsv. Exit 0 only
# for PASS.
#   bash fpga/scope/verify/probes/run_probes.sh
set -e
O=fpga/build/probes; mkdir -p $O; ABS=$PWD
(cd fpga && ${AMARANTH_PY:-python3} -m scope.verify.probes.mem_probes $ABS/$O)
bash toolchain/nextpnr_eg4/probe.sh $O | tee $O/probes.txt
# expect.tsv: probe TAB the BRAM cells of its line in probes.txt, sorted and separated by one space
R=PASS
while IFS=$'\t' read -r p want; do
  case $p in ''|'#'*) continue ;; esac
  got=$(sed -n "s/^$p: //p" $O/probes.txt | tr ' ' '\n' | grep BRAM | sort | paste -sd' ' || true)
  [ "$got" = "$want" ] || { echo "BAD probe $p: ${got:-no BRAM cells}, expected $want"; R=FAIL; }
done < fpga/scope/verify/probes/expect.tsv
echo "VERDICT probes $R $(tr '\n' ';' < $O/probes.txt)"
[ $R = PASS ]
