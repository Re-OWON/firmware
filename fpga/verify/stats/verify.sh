#!/bin/bash
# stats block verification (build host, cwd = hds307s/; spec docs/37 §4): tb on the emitted stats, damages that must
# FAIL (CH1 ticks count 2 per clock; snapshot follows live; edge levels from one tick; Schmitt state not held high without levels), quick synth (through-top rows: v3stim STATS, PROCESS-CUT D6). Last line: VERDICT (format: fpga/verify/README.md).
#   toolchain/gf.sh run -j -n NAME -i fpga -- bash fpga/verify/stats/verify.sh
# The tb drives the block's settings record; field offsets come from fpga/verify/native/mk_fields_vh.py -> fields.vh.
set -e
. fpga/verify/ivl.sh   # iverilog -> ivl: a port-width mismatch fails the compile (TB-PORTW)
B=stats; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full; ABS=$PWD
. fpga/verify/lib.sh   # PY, run_tb, synth, verdict
(cd fpga && $PY -m hds307s.emit $B $ABS/$O/full && $PY verify/native/mk_fields_vh.py $B > $ABS/$O/fields.vh)
NV=$O/full/$B.v
run() { run_tb $V/tb_$B.v tb "$1"; }  # $1 = verilog of the native stats -> "ok bad"
read OK BAD <<< "$(run $NV)"; echo "sim: ok=$OK bad=$BAD"
cp $O/tb.log $O/tb_good.log
. fpga/verify/damage.sh   # one damage per contract row class (docs/31 §9: W setting, R read, S strobe; streams; §10 invariants)
dmg R "CH1 ticks + 2 per clock" 's/^\( *assign .* = ch1_ticks\) + 1'"'"'h1;$/\1 + 2'"'"'h2;/' $NV
srcdmg S "snapshot follows live (cmd_stats_snap enable forced 1; tb row (c) must fail)" 'with m.If(snap_q):' 'with m.If(1):'
srcdmg inv "edge levels from the previous tick only (level block of 1 tick; tb rows (f) below 14.9 Hz and the sine must fail)" 'LEVEL_TICKS = 8' 'LEVEL_TICKS = 1'
srcdmg inv "first event at the level load instead of at a rising edge (Schmitt state not held high without levels; first strobe after the boot must fail)" 'sch.eq(s | ~edges_ok)' 'sch.eq(s)'
dmg_done
synth $O/full stats
simok "$OK" "$BAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$OK/$BAD dmg=$DMG"
