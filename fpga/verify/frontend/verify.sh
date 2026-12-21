#!/bin/bash
# frontend block verification (build host, cwd = hds307s/; spec docs/32 §4): tb on the emitted frontend.v, damages
# that must FAIL (group a saturation removed, CH2 gain LSB, source-level damages incl. the hi-res rounding / window /
# PEAK priority, S4-7 D6), quick synth.
# Last line: VERDICT frontend PASS|FAIL ... (format: fpga/verify/README.md).
#   toolchain/gf.sh run -j -n NAME -i fpga -- bash fpga/verify/frontend/verify.sh
# The tb drives the block's settings record; field offsets come from fpga/verify/native/mk_fields_vh.py -> fields.vh.
set -e
. fpga/verify/ivl.sh   # iverilog -> ivl: a port-width mismatch fails the compile (TB-PORTW)
B=frontend; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full; ABS=$PWD
. fpga/verify/lib.sh   # PY, run_tb, synth, verdict
(cd fpga && $PY -m hds307s.emit $B $ABS/$O/full && $PY verify/native/mk_fields_vh.py $B > $ABS/$O/fields.vh)
NV=$O/full/$B.v
run() { run_tb $V/tb_$B.v tb "$1"; }  # $1 = verilog of the native frontend -> "ok bad"
read OK BAD <<< "$(run $NV)"; echo "sim: ok=$OK bad=$BAD"
cp $O/tb.log $O/tb_good.log
VVP_ARGS=+short   # damage runs: the tb skips its long hi-res rows (k >= 11, 1-2-5 >= 1000; every damage FAILs before)
. fpga/verify/damage.sh   # one damage per contract row class (docs/31 §9: W setting, R read, S strobe; streams; §10 invariants)
dmg stream "no saturation a" 's/= scaled_a\[8\] != scaled_a\[7\];/= 1'"'"'b0;/' $NV
# W: gain_b = settings[166:155] (offsets: fields.vh F_GAIN_B; +4 since 0x23 is 5 bits, S4-7 D2, +3 since 8 bits, NI10
# D5); its LSB dropped
dmg W "CH2 gain LSB dropped" 's/settings\[166:155\]/{settings[166:156], 1'"'"'h0}/' $NV
# Source-level damages (the netlist names of the reload stage are not stable text): exact text $3 in a copy of
# frontend.py replaced by $4, emitted, tb run. A dual-PEAK doubling of the reload interval must FAIL the interval rows
# (peak + div 4/7 sweeps).
srcdmg W "dual-PEAK doubling of the 0x20/0x21 reload interval" 'reload_next.eq(reload_s1),' \
  'reload_next.eq(Mux(peak_s1 & ~single_s1, Cat(Const(1, 1), reload_s1), reload_s1)),'
srcdmg W "over-threshold compare off by one" 'over.eq(pad > over_thr),' 'over.eq(pad >= over_thr),'
# power-up: a 0 zero flag with reload 0 starts a 2^33-clock first element (element former stalls, raw.single rows FAIL)
srcdmg W "reload_next_zero power-up 0" 'reload_next_zero = Signal(init=1)' 'reload_next_zero = Signal(init=0)'
# packed SINGLE (deep-depth D19): lane 0 = interval n + 1 instead of n -> the packed rows FAIL
srcdmg stream "packed SINGLE lane 0 = interval n + 1" 'self.rec.elem.lane[0].eq(Mux(emit_packed, pair_a, mean["a"])),' \
  'self.rec.elem.lane[0].eq(Mux(emit_packed, mean["a"], mean["a"])),'
# hi-res (S4-7 D6): rounding (floor instead of + 2^(k-1)), window length (2^(k-1) beats at the 2^k scale), peak
# priority (PEAK with k != 0 stores means) -> the H rows FAIL; k = 0 rows unaffected by each
srcdmg stream "hi-res rounding dropped" 'HIRES_ROUND = 1 << 14' 'HIRES_ROUND = 0'
srcdmg stream "hi-res window 2^(k-1)" 'win_mask_next.eq((Const(1, 16) << hires_s1) - 1)' \
  'win_mask_next.eq(((Const(1, 16) << hires_s1) - 1) >> 1)'
srcdmg stream "hi-res wins over PEAK" 'emit_peak.eq(peak),' 'emit_peak.eq(peak & (hires == 0)),'
# acquisition low-pass (NI10 D5): SINGLE taps per lane (the fs/2 image of a per-group filter), rounding dropped, the
# 2^k-sample stage never adding (k 1..3 = k - 1 boxcars) -> the L rows FAIL; k = 0 rows unaffected by each
srcdmg stream "acq_lp SINGLE per-lane tap" 'tap_single = hist[other][0] if g == "a" else cur[other]' 'tap_single = hist[g][0]'
srcdmg stream "acq_lp rounding dropped" 'half = lambda v: Cat(Const(1, 1), v).as_signed()' 'half = lambda v: Cat(Const(0, 1), v).as_signed()'
srcdmg stream "acq_lp widest stage off" 'adds.eq(Cat(k_s1 > j for j in range(4)))' 'adds.eq(Cat(k_s1 > j for j in range(3)))'
dmg_done
synth $O/full $B
simok "$OK" "$BAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$OK/$BAD dmg=$DMG"
