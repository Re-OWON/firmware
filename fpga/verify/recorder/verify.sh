#!/bin/bash
# recorder block verification (build host, cwd = hds307s/; spec docs/34 §4): tb on the emitted recorder + sample store,
# damages that must FAIL (e.g. post length 0x17 + 6 instead of + 7), quick synth of both. The tb also runs in deep
# mode (Recorder(slots=1)) and with a runtime deep-mode switch; both results join the verdict. Segmented memory (S4-6,
# rows Z) runs in the default parameter set.
# Last line: VERDICT recorder ... sim= deep= deeprt= dmg= ... (format: fpga/verify/README.md).
#   toolchain/gf.sh run -j -n NAME -i fpga -- bash fpga/verify/recorder/verify.sh
# The tb drives the block's settings record; field offsets come from fpga/verify/native/mk_fields_vh.py -> fields.vh.
set -e
. fpga/verify/ivl.sh   # iverilog -> ivl: a port-width mismatch fails the compile (TB-PORTW)
B=recorder; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full $O/deep; ABS=$PWD
. fpga/verify/lib.sh   # PY, run_tb, synth, verdict
for b in recorder store; do (cd fpga && $PY -m hds307s.emit $b $ABS/$O/full); done
(cd fpga && $PY -m hds307s.emit $B $ABS/$O/deep slots=1 && $PY verify/native/mk_fields_vh.py $B > $ABS/$O/fields.vh)
run() { run_tb $V/tb_$B.v tb "$1 $O/full/store.v" "$2"; }  # $1 = verilog of the native recorder (+ $2 extra iverilog args) -> "ok bad"
read OK BAD <<< "$(run $O/full/$B.v)"; echo "sim: ok=$OK bad=$BAD"; grep -E '^(INFO|RESULT)' $O/tb.log | head
cp $O/tb.log $O/tb_good.log
. fpga/verify/damage.sh   # one damage per contract row class (docs/31 §9: W setting, R read, S strobe; streams; §10 invariants)
NV=$O/full/$B.v
dmg inv "post + 6" "s/post_elems + 3'h7;/post_elems + 3'h6;/" $NV
dmg W "pretrigger length - 1 (arms early)" 's/: settings\[19:3\];/: settings[19:3] - 17'"'"'h00001;/' $NV
srcdmg S "hold does not block a start (records in hold; a 0x10 arm in hold must start nothing; rows R2b + HLD: no FILLING answer at 4 take offsets, the DONE record kept)" 'with m.If(run & rs.can_start' 'with m.If(rs.can_start'
srcdmg R "0x10 in roll keeps the record (stock behaviour; here every 0x10 restarts it)" 'restart.eq(rs.deep_changed | cmd.record_start)' 'restart.eq(rs.deep_changed | (cmd.record_start & ~st.scan))'
srcdmg S "start gate dead (record starts in the restart / deep-change clock)" ' & ~restart & ~deep_changed):' '):'
dmg S "slot host single_hold stuck 0" 's/^\(  assign slot_host__single_hold = \).*;$/\11'"'"'h0;/' $NV
dmg S "deep take race: DONE kept for a pending mark dead" 's/keep_done_0 <= .*;/keep_done_0 <= 1'"'"'h0;/' $NV -Ptb_recorder.DEEPRT=1
srcdmg W "0x1A = 0 in SINGLE is not 65536 (no deep record; row I3)" 'single_over = (depth > SB) | depth_65536' 'single_over = (depth > SB)'
srcdmg W "STOPDEEP-FFT16 D1 term: DUAL exact fit (0x1A = 16384) deep (rows X: a 16384 DUAL record must stay a slot record)" 'dual_over = depth > (SB >> 1)' 'dual_over = depth >= (SB >> 1)'
srcdmg S "STOP-DEEP D1 term dead: a stopped deep record keeps filling (rows SDa-SDc: no DONE <= 16 clocks)" 'with m.Elif(deep_stop):' 'with m.Elif(0):' -Ptb_recorder.DEEPRT=1
# deep-only (slots=1 build, tb SLOTS=1; rows Hg/Hh expect the one cut DONE of an untriggered stopped deep record, the slots / DEEPRT runs expect none):
# on the deep emit a stopped record with an element written is abandoned (the ~fmt_set term of the abandon rule stuck 1) instead of cut to DONE
dmg S "deep emit: stopped deep record with an element written abandoned instead of cut (Hf-Hh: no DONE)" 's/^\(  assign \\\$[0-9]* *= \)~ fmt_set;$/\11'"'"'h1;/' $O/deep/$B.v -Ptb_recorder.SLOTS=1
# S4-6 D5 (segmented memory, rows Z): segment k written one segment late; the trigger timestamp taken at FINISH
srcdmg inv "segment base off by one slot (rows Zd/Ze/Zs: segment k at byte (k + 1) x (65536 >> n))" 'segment_ring(rec_seg, seg_count, 4,' 'segment_ring(rec_seg, seg_count + 1, 4,'
srcdmg inv "timestamp latched at FINISH instead of the trigger (rows Zd/Zs: ts = event spacing, ts[0] = 0)" 'm.d.comb += ts_latch.eq(trig_rise & seq_active)' 'm.d.comb += ts_latch.eq((rs.phase == FINISH) & seq_active)'
# S4-6 D6 answer stage: the take clock's hold-take choice (ans_seg) dropped in the info stage (row Zd: seg_idx = newest)
srcdmg S "answer stage ignores the hold-take choice (row Zd: hold take answers the newest segment)" 'p.seg_idx.eq(Mux(ans_seg, rs.sel_idx,' 'p.seg_idx.eq(Mux(0, rs.sel_idx,'
# rows ZA (take alignment sweep, review 2026-12-14-item1-s4-6-d6-fable.md D3): the live answer from the live info of the answer clock
# instead of the take clock's snapshot (a FINISH in the take clock: next record_no with the old seg_idx), and the sel_* hold dropped
# (seg_sel written in the take clock: seg_idx of the new selection with the old ok)
srcdmg S "live answer reads live (answer clock) instead of live_q (take clock) (ZA: FINISH in t1 -> record_no of the next record)" 'Mux(ans_live, rs.live_q, Array(rs.info_raw)[ans_slot])' 'Mux(ans_live, rs.live.as_value(), Array(rs.info_raw)[ans_slot])'
srcdmg S "sel_hold tied 0 (sel_* load in the take clock; ZAh: seg_sel written in the take clock answers the new selection)" 'rs.sel_hold.eq(rs.any_take)' 'rs.sel_hold.eq(0)'
# row Zm (S4-6-RING D6, 0x1B 3 -> 4 mid-sequence): the sequence length (fin_t) follows the live 0x1B (seg_req) instead of the layout
# latched at the start (rec_seg), and the seg_log2 answer too (no damage moves the segment base)
srcdmg S "last segment (fin_t, sequence length) follows the live 0x1B instead of rec_seg (Zm: 8 segments, held, at byte k x 8192)" 'fin_t = Mux(rec_seg == n, seg_count' 'fin_t = Mux(rs.seg_req == n, seg_count'
srcdmg S "seg_log2 answer = the live 0x1B instead of the sequence's layout (Zm: seg_log2 3 after 0x1B = 4)" 'p.seg_log2.eq(Mux(rs.seg_on, rs.rec_seg, 0))' 'p.seg_log2.eq(Mux(rs.seg_on, rs.seg_req, 0))'
dmg_done
synth $O/full recorder store
simok "$OK" "$BAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
# non-default parameter set = deep mode (Recorder(slots=1), tb SLOTS=1); its result joins the verdict
read DEOK DEBAD <<< "$(run $O/deep/$B.v -Ptb_recorder.SLOTS=1)"; cp $O/tb.log $O/tb_deep.log; echo "deep (slots=1): ok=$DEOK bad=$DEBAD"
[ -n "$DEOK" ] && [ "$DEOK" -gt 0 ] && [ "$DEBAD" = 0 ] || R=FAIL
# runtime deep mode on the slots emit (tb DEEPRT=1: depth 32000 -> one record over the store, then 3000 -> slots)
read RTOK RTBAD <<< "$(run $O/full/$B.v -Ptb_recorder.DEEPRT=1)"; cp $O/tb.log $O/tb_deeprt.log; echo "deep runtime (slots=2): ok=$RTOK bad=$RTBAD"
[ -n "$RTOK" ] && [ "$RTOK" -gt 0 ] && [ "$RTBAD" = 0 ] || R=FAIL
verdict $R "sim=$OK/$BAD deep=$DEOK/$DEBAD deeprt=$RTOK/$RTBAD dmg=$DMG"
