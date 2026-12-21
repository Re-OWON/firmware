#!/bin/bash
# gen (signal generator) block verification (build host, cwd = hds307s/; spec docs/42 §3): tb on the emitted gen,
# a DAC-clock phase sweep, damages that must FAIL (e.g. band PWM period end 12499 -> 12498), quick synth.
# Last line: VERDICT (format: fpga/verify/README.md).
#   toolchain/gf.sh run -j -n NAME -i fpga -- bash fpga/verify/gen/verify.sh
# The tb drives the block's settings record; field offsets come from fpga/verify/native/mk_fields_vh.py -> fields.vh.
set -e
. fpga/verify/ivl.sh   # iverilog -> ivl: a port-width mismatch fails the compile (TB-PORTW)
B=gen; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full; ABS=$PWD
. fpga/verify/lib.sh   # PY, run_tb, synth, verdict
(cd fpga && $PY -m hds307s.emit $B $ABS/$O/full && $PY verify/native/mk_fields_vh.py $B > $ABS/$O/fields.vh)
NV=$O/full/$B.v
run() { run_tb $V/tb_$B.v tb "$1"; }  # $1 = verilog of the native gen -> "ok bad"
read OK BAD <<< "$(run $NV)"; echo "sim: ok=$OK bad=$BAD"
cp $O/tb.log $O/tb_good.log
# upload path: DAC clock at the core rate, its phase swept over one core period; every phase must pass (bad 0)
# (+QUICK: the S4-5 burst rows at 4 samples/cycle only, no N = 65535 row: ~11 s per phase instead of ~32 s)
for ph in 0 0.5 1 1.5 2 2.5 3 3.5 4 4.5 5 5.5 6 6.5 7 7.5; do
  stdbuf -oL vvp -n $O/tb.vvp +QUICK +DAC_HALF=4 +DAC_PHASE=$ph > $O/tb_ph.log
  r=$(sed -n 's/^RESULT ok=\([0-9]*\) bad=\([0-9]*\)$/\1 \2/p' $O/tb_ph.log); echo "phase $ph: $r"
  set -- $r; [ "$2" = 0 ] && [ "$1" -gt 0 ] || { grep BAD $O/tb_ph.log | head -5; BAD=$((BAD + 1)); }
done
. fpga/verify/damage.sh   # one damage per contract row class (docs/31 §9: W setting, R read, S strobe; streams; §10 invariants)
dmg W "PWM period" "s/14'h30d3/14'h30d2/" $NV
srcdmg stream "gen_ptr upload restart dead" 'restart_ev = stream_word(self.wstream, "gen_ptr")' 'restart_ev = C(0, 1)'
dmg stream "gen_jump ignored" 's/^\(    jump_s3 <= \).*;$/\11'"'"'h0;/' $NV
# S4-5 (gen_mode / burst, review 2026-12-13-s4-5-gen D4); the damage runs use +QUICK (every S4-5 damage below is
# caught by a QUICK row)
VVP_ARGS=+QUICK
SRC=gen_core.py srcdmg W "burst count off by one (N + 1 cycles)" 'last.eq(remaining == 2)' 'last.eq(remaining == 1)'
srcdmg W "keep phase ignored (every change restarts the phase)" 'phase_clear.eq(settings_change & ~s_keep)' 'phase_clear.eq(settings_change)'
srcdmg W "phase step not atomic (live step loaded at every word)" 'phase_load = taps["wrote"] & (taps["wrote_index"] == index_of["word2"])' 'phase_load = taps["wrote"]'
SRC=gen_core.py srcdmg W "burst period one clock long (reload = period)" 'carry(m, "burst_reload_next", self.period - 1, 32)' 'carry(m, "burst_reload_next", self.period, 32)'
SRC=gen_core.py srcdmg W "a start while running restarts the count" 'start.eq(self.burst & ~running & count_nz' 'start.eq(self.burst & count_nz'
srcdmg W "trigger toggle counts as a settings change (no manual burst)" 'change_mask={index_of["word2"]: 0xFFFF & ~(1 << toggle_bit)}' 'change_mask={index_of["word2"]: 0xFFFF}'
VVP_ARGS=
dmg_done
synth $O/full gen
simok "$OK" "$BAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$OK/$BAD dmg=$DMG"
