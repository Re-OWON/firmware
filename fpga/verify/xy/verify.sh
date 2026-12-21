#!/bin/bash
# xy block verification (build host, cwd = hds307s/): tb on the emitted xy with the recorder's sample store (the
# plane is compared row by row against a full-plane model), one damage per row class that must FAIL, quick synth.
# Last line: VERDICT (format: fpga/verify/README.md).
#   toolchain/gf.sh run -j -n NAME -i fpga -- bash fpga/verify/xy/verify.sh
set -e
. fpga/verify/ivl.sh   # iverilog -> ivl: a port-width mismatch fails the compile (TB-PORTW)
B=xy; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full; ABS=$PWD
. fpga/verify/lib.sh   # PY, run_tb, synth, verdict
for b in xy store; do (cd fpga && $PY -m hds307s.emit $b $ABS/$O/full); done
NV=$O/full/$B.v
run() { run_tb $V/tb_$B.v tb "$1 $O/full/store.v"; }  # $1 = verilog of the xy block -> "ok bad"
read OK BAD <<< "$(run $NV)"; echo "sim: ok=$OK bad=$BAD"; grep -E '^(INFO|RESULT)' $O/tb.log | head -40
cp $O/tb.log $O/tb_good.log
. fpga/verify/damage.sh   # one damage per contract row class (W settings, stream = plane writes, slot protocol)
dmg W "CH2 y position + 1" 's/= settings\[96:81\];$/= settings[96:81] + 16'"'"'h0001;/' $NV
dmg W "scan ignored (kind NEWEST_DONE)" 's/= settings\[97\];$/= 1'"'"'h0;/' $NV
dmg stream "XY_COL0 101" "s/\$signed(8'h64) + \$signed(y)/\$signed(8'h65) + \$signed(y)/" $NV
dmg stream "top clip 100" "s/\$signed(y_sum_q) > \$signed(8'h63)/\$signed(y_sum_q) > \$signed(8'h64)/" $NV
dmg stream "odd start: first element kept" "s/first_q \& r_start\[0\];/1'h0;/" $NV
dmg stream "clear writes 1" "s/plane__xy_bit = 1'h0;/plane__xy_bit = 1'h1;/" $NV
dmg slot "no release" "s/slot__release = 1'h1;/slot__release = 1'h0;/" $NV
SRC=iface.py srcdmg slot "segment base off by one slot (row Z: segment k read at k + 1)" 'Cat(Const(0, bits - n), seg_idx[:n])' 'Cat(Const(0, bits - n), (seg_idx + 1)[:n])'
dmg_done
synth $O/full xy
simok "$OK" "$BAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$OK/$BAD dmg=$DMG"
