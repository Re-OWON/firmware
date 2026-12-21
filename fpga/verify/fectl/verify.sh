#!/bin/bash
# fectl (front-end control + board outputs) block verification (build host, cwd = hds307s/; spec docs/40 §4): tb on
# the emitted fectl, one damage that must FAIL (offset-DAC PWM period end 29999 -> 29998), quick synth.
# Last line: VERDICT (format: fpga/verify/README.md).
#   toolchain/gf.sh run -j -n NAME -i fpga -- bash fpga/verify/fectl/verify.sh
# The tb drives the block's settings record; field offsets come from fpga/verify/native/mk_fields_vh.py -> fields.vh.
set -e
. fpga/verify/ivl.sh   # iverilog -> ivl: a port-width mismatch fails the compile (TB-PORTW)
B=fectl; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full; ABS=$PWD
. fpga/verify/lib.sh   # PY, run_tb, synth, verdict
(cd fpga && $PY -m hds307s.emit $B $ABS/$O/full && $PY verify/native/mk_fields_vh.py $B > $ABS/$O/fields.vh)
NV=$O/full/$B.v
run() { run_tb $V/tb_$B.v tb "$1"; }  # $1 = verilog of the native fectl -> "ok bad"
read OK BAD <<< "$(run $NV)"; echo "sim: ok=$OK bad=$BAD"
cp $O/tb.log $O/tb_good.log
. fpga/verify/damage.sh   # one damage per contract row class (docs/31 §9: W setting, R read, S strobe; streams; §10 invariants)
dmg W "PWM period" "s/15'h752f/15'h752e/" $NV
dmg_done
synth $O/full $B
simok "$OK" "$BAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$OK/$BAD dmg=$DMG"
