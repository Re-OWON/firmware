#!/bin/bash
# trigger block verification (build host, cwd = hds307s/; spec docs/33 §4): tb on the emitted trigger (tb build with
# small counters, emit_tb.py), damages that must FAIL (e.g. low compare inclusive), quick synth of the full-size emit.
# Last line: VERDICT (format: fpga/verify/README.md).
#   toolchain/gf.sh run -j -n NAME -i fpga -- bash fpga/verify/trigger/verify.sh
# The tb drives the block's settings record; field offsets come from fpga/verify/native/mk_fields_vh.py -> fields.vh.
# S4-4 D6: tb_trigger_ref.v replays the seeded vectors of ref_model.py (types 0-5 x condition x DUAL / SINGLE, holdoff);
# its data file mcu/testdata/trig_s4_4_vectors.txt (the MCU model replay, D7) must equal the regenerated one when present;
# one source damage per type (srcdmg: tb build (emit_tb.py) of a damaged copy, the reference tb must FAIL).
# S4-4 runt-neg D3: ref_model.py appends directed runt depth vectors (+-1-code idle-threshold dither both polarities = 0
# runt events, 3- vs 4-code peaks, narrow band, saturated inner thresholds); srcdmg 'depth term removed' must FAIL.
# REVIEW-TARGETS item 3: timeout due as a level until consumed; directed tmo_late_arm / tmo_in_holdoff (one event at
# the first armed / holdoff-free clock); srcdmg 'pulse rule' must FAIL.
# item-4 D1 / D2: window inside state with depth hysteresis; directed +-1-code dither at hi / lo, both window modes,
# DUAL / SINGLE (exactly one event per true crossing, none of the other direction); srcdmg 'window hysteresis removed'
# must FAIL. D6: tb phase E checks relative sums 127 / 128 / -128 / -129 and one-sided saturation on timed types.
# TRIG-TIMER-STATE: a timed end / timeout counts only after a timer restart since the last type / condition / slope /
# limit change (qual_fresh); directed pairs cfg_lt / cfg_gt / cfg_tmo / cfg_ty (stale '<', '>', timeout, type-only
# write = no event); srcdmg 'fresh gate removed', 'limit change not detected', 'type change not detected' must FAIL.
# S4-8 D7: type 6 (serial pattern, fpga/hds307s/trigser.py) vectors after the LONG ones (one rst clock before them):
# mcu/testdata/trig_s4_8_serial.txt (Rust host test over decode_patterns::PATTERNS: UART / LIN / CAN + wrong values,
# DUAL / SINGLE, bit period +-2 %; required: gf job needs -i mcu/testdata/trig_s4_8_serial.txt) + directed I2C / SPI /
# mask / idle K / write-pair rows; srcdmg on trigser.py (SRC=trigser.py): sample at 0, mask ignored, idle ignored, N + 1,
# write reset removed must FAIL.
# NI10-F4 (engine v2, review 2026-12-20-ni10-fable D3): ref_model.py ser_directed_v2 rows (CAN 29-bit masked ID /
# 11-bit ID + data byte with destuff, stuff error, UART 2 bytes across a 3-bit gap with seg, I2C address + data, SPI
# N = 40 at the fastest edge rate); ref_set.hex 288 bit. F4-MCU-A: the TXT
# also carries MCU v2 rows (serial_rows_for: CAN std / ext ID + data, UART byte 2 at 7N1 / 8N1 / 8E1, I2C data, R/W
# masked; optional cfg2 field) and the v1 uart_* / lin_* rows again (ser_cfg2 = 0; no v1 CAN rows since F4-MCU-CAN).
# S4-8 D7: tb_trigger.v phase A (random absolute-level edge segments) deleted: the ref replay catches 'low compare inclusive'
# (dmg with RUNNER=runref, bad=93 at LONG=0) and 'trigger idx + 1' (ref bad=652; the block tb phase B still catches it too).
set -e
. fpga/verify/ivl.sh   # iverilog -> ivl: a port-width mismatch fails the compile (TB-PORTW)
B=trigger; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full; ABS=$PWD
. fpga/verify/lib.sh   # PY, run_tb, synth, verdict
(cd fpga && $PY verify/$B/emit_tb.py $ABS/$O && $PY -m hds307s.emit $B $ABS/$O/full && $PY verify/native/mk_fields_vh.py $B > $ABS/$O/fields.vh)
NV=$O/$B.v
run() { run_tb $V/tb_$B.v tb "$1" "$2"; }  # $1 = verilog of the native trigger, $2 = extra iverilog args -> "ok bad"
runref() { TB_CWD=$O run_tb $V/tb_${B}_ref.v tbr "$1"; }  # $1 = verilog of the native trigger (tb build) -> "ok bad" of the reference tb (vvp in $O: its vector file)
python3 -I $V/ref_model.py $O $O/trig_s4_4_vectors.txt
VEC=absent; [ -f mcu/testdata/trig_s4_4_vectors.txt ] && { cmp -s mcu/testdata/trig_s4_4_vectors.txt $O/trig_s4_4_vectors.txt && VEC=same || VEC=STALE; }
echo "vectors mcu/testdata/trig_s4_4_vectors.txt: $VEC"
read OK BAD <<< "$(run $NV)"; echo "sim: ok=$OK bad=$BAD"
cp $O/tb.log $O/tb_good.log
read ROK RBAD <<< "$(runref $NV)"; echo "ref sim: ok=$ROK bad=$RBAD"
[ -n "$ROK" ] && [ "$ROK" -gt 0 ] && [ "$RBAD" = 0 ] && [ "$VEC" = same ] || BAD=$((BAD + ${RBAD:-1} + 1))
OK=$((OK + ${ROK:-0}))
. fpga/verify/damage.sh   # one damage per contract row class (docs/31 §9: W setting, R read, S strobe; streams; §10 invariants)
# the ref replay catches it (S4-8 D7: tb_trigger.v phase A, the absolute-level edge segments, is gone; measured
# bad=93 at LONG=0)
RUNNER=runref dmg W "low compare inclusive" 's/> \$signed(thr_lo)/>= $signed(thr_lo)/g' $NV
dmg R "0x3E mean ch2 reads mean ch1 (16-bit status word)" 's/assign status = { \\status\$21 \[33:2\]/assign status = { \\status$21 [17:2], \\status$21 [17:2]/' $NV -Ptb_trigger.LONG=0
dmg stream "trigger idx + 1" 's/  = idx3;$/  = idx3 + 17'"'"'h00001;/' $NV -Ptb_trigger.LONG=0
# source damages: a tb build (emit_tb.py, small counters) of the damaged copy, judged by the reference tb (RUNNER
# runref; RUNNER=run = the block tb tb_trigger.v on the same build); SRC=trigser.py = the serial engine
EMIT=$V/emit_tb.py RUNNER=runref
# band_sat on the Python source (the emitted 'assign band_sat' is a dead name wire: Amaranth inlines ~t_edge at the
# Mux); tb build (emit_tb.py) + the block tb phase E rows k 2/3
RUNNER=run srcdmg W "relative thresholds wrap (band_sat forced 0; tb phase E k 2/3)" "band_sat.eq(~t_edge)" "band_sat.eq(0)" -Ptb_trigger.LONG=0
srcdmg W "pulse width: '<' compares <= (limit T - 1)" "t_sub.eq(1 + timed_lt)" "t_sub.eq(1 + (tt.cond & (ty == 4)))"
srcdmg W "timeout: fires again in the same idle stay" "to_pend & ~(to_consumed | (t_fire & ~t_timeout))" "to_pend"
srcdmg W "timeout: pulse rule (expiry lost while unarmed / in holdoff)" "to_pend & ~(to_consumed | (t_fire & ~t_timeout))" "to_pend & ~t_fire"
srcdmg W "runt: minimum mid time 3 clocks" "lim_next = Mux(t_runt, 0, lim_raw)" "lim_next = Mux(t_runt, 1, lim_raw)"
srcdmg W "runt: depth term removed (idle-threshold dither fires)" "rd0, rd1 = deep, deep_s0" "rd0, rd1 = 1, 1"
srcdmg W "slope: a jump idle -> active timed by the counter" "z0 = t_slope & idl_p0 " "z0 = t_slope & idl_p0 & 0 "
srcdmg W "window: rising fires on leaving through the top only" "win0 = Mux(falling, ins0 & ~inside, inside & ~ins0)" "win0 = Mux(falling, ins0 & ~inside, inside & ~ins0 & hi0)"
srcdmg W "window: hysteresis removed (any mid sample sets inside; +-1 dither fires)" "win_set0, win_set1 = inner0, inner1" "win_set0, win_set1 = mid0, mid1"
srcdmg W "holdoff: a forced event reloads the holdoff" "h_cnt, fire & real, h_lim))" "h_cnt, fire, h_lim))"
# item-4 D5 (boundary vectors bnd_* in ref_model.py, item-4 D3 / D4): limit off by one, elapsed-0 rules, inner sat
srcdmg W "'>' / timeout limit off by one (T - 2 loaded: '>' fires at e = T)" "t_sub.eq(1 + timed_lt)" "t_sub.eq(2)"
srcdmg W "'<' T = 0: zero_ok without the T != 0 term (elapsed 0 fires)" "zero_ok.eq(q_lt & (t_nz_lo | t_nz_hi))" "zero_ok.eq(q_lt)"
srcdmg W "SINGLE: start in slot 0 of the ending clock timed by the counter (z1 term removed)" "z1 = Mux(q_ldz, zc0, ec0) | " "z1 = "
srcdmg W "inner thresholds wrap (sat() replaced by the 8-bit sum)" "thr_in_lo.eq(sat(thr_lo + self.RUNT_DEPTH)), thr_in_hi.eq(sat(thr_hi - self.RUNT_DEPTH))" "thr_in_lo.eq((thr_lo + self.RUNT_DEPTH)[0:8]), thr_in_hi.eq((thr_hi - self.RUNT_DEPTH)[0:8])"
# TRIG-TIMER-STATE (ref_model.py cfg_change_vectors: B's stale event at clock 13 / 3 instead of none)
srcdmg W "fresh-start gate removed (stale '<' / '>' / timeout after a write)" "fresh_ok = fresh & ~cfg_chg" "fresh_ok = Const(1)"
srcdmg W "limit change not detected (stale '>' / timeout after a time write)" "cfg_chg = ty_chg | lim_chg.any()" "cfg_chg = ty_chg"
srcdmg W "type change not detected (stale end after a type-only write)" "cfg_chg = ty_chg | lim_chg.any()" "cfg_chg = lim_chg.any()"
# S4-8 D7: the serial engine (trigser.py), caught by the type 6 vectors
SRC=trigser.py srcdmg W "serial: sample at 0 instead of 0.5 bit (half step -1)" "h_ext - 2, w)" "t_ext - t_ext - 1, w)"
SRC=trigser.py srcdmg W "serial: mask ignored (pattern bits 63:1)" "return (v ^ pattern_q[1:nf]) & mask_q[1:nf]" "return (v ^ pattern_q[1:nf])"
SRC=trigser.py srcdmg W "serial: idle count ignored" "Mux(line_chg, k_next == 0, Mux(idle_inc, (idle + 1) >= k_next, idle >= k_next))" "1"
SRC=trigser.py srcdmg W "serial: N off by one (N + 1 samples: ser_left loads N / N - 1)" "n_m1.eq(n_last_next), n_m2.eq(n_last_next - 1)]" "n_m1.eq(n_last_next + 1), n_m2.eq(n_last_next)]"
# NI10-F4 (engine v2): the v2 directed rows (can29_* / can11_* destuff, uart2_gap* seg, spi_fast40_hi_wrong high chunks)
SRC=trigser.py srcdmg W "serial v2: destuff ignored (stuff samples taken)" "stuff_next = Cat(" "stuff_next = Const(0, 2) & Cat("
SRC=trigser.py srcdmg W "serial v2: stuff error does not drop the frame" "stuff_bad = d_lvl_r == run_bit" "stuff_bad = Const(0)"
SRC=trigser.py srcdmg W "serial v2: async seg pause ignored" "seg_end = seg_on & seg_zero" "seg_end = Const(0)"
SRC=trigser.py srcdmg W "serial v2: high chunk mismatch (bits 15..62) ignored" "n_ok = at_last & ~hi_bad.any() & " "n_ok = at_last & "
SRC=trigser.py srcdmg W "serial: write reset removed (a frame started before a write fires)" "self.cfg_chg | rows_chg.any() | " ""
dmg_done; EMIT= RUNNER=
synth $O/full $B
simok "$OK" "$BAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$OK/$BAD dmg=$DMG"
