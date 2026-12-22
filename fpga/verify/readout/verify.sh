#!/bin/bash
# readout block verification (build host, cwd = hds307s/; spec docs/35 §4; PROCESS-CUT D9): tb on ONE build of the emitted
# readout + recorder + store (wired as top.py: no block modelled), damages that must FAIL (e.g. window end one element late),
# quick synth. Last line: VERDICT (format: fpga/verify/README.md).
#   toolchain/gf.sh run -j -n NAME -i fpga -- bash fpga/verify/readout/verify.sh
# The tb drives the block's settings record; field offsets come from fpga/verify/native/mk_fields_vh.py -> fields.vh.
# FIFO read k returns element k (no dummy first read).
set -e
. fpga/verify/ivl.sh   # iverilog -> ivl: a port-width mismatch fails the compile (TB-PORTW)
B=readout; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full; ABS=$PWD
. fpga/verify/lib.sh   # PY, run_tb, synth, verdict
(cd fpga && $PY -m hds307s.emit readout $ABS/$O/full && $PY verify/native/mk_fields_vh.py $B > $ABS/$O/fields.vh)
(cd fpga && $PY -m hds307s.emit store $ABS/$O/full && $PY -m hds307s.emit recorder $ABS/$O/full)
# the recorder's fields with the prefix R (RF_* on rset, RS_*); C_* / CMD_W / WS_* are the readout's (one Commands record)
(cd fpga && $PY verify/native/mk_fields_vh.py recorder --prefix R --vec rset > $ABS/$O/fields_rec.vh)
mkdir -p $O/syn; (cd fpga && $PY -m hds307s.emit readout $ABS/$O/syn)   # quick synth: default params
NV=$O/full/$B.v
run() { run_tb $V/tb_$B.v tb "$1 $O/full/store.v ${REC_V:-$O/full/recorder.v}"; }  # $1 = verilog of the native readout (REC_V = the recorder's, default the undamaged one) -> "ok bad"
read OK BAD <<< "$(run $NV)"; echo "sim: ok=$OK bad=$BAD"; grep -E '^(INFO|RESULT)' $O/tb.log | head
cp $O/tb.log $O/tb_good.log
. fpga/verify/damage.sh   # one damage per contract row class (docs/31 §9: W setting, R read, S strobe; streams; §10 invariants)
srcdmg inv "window + 1 (end one element late)" '"end_elem_next", r_start + r_span, 18' '"end_elem_next", r_start + r_span + 1, 18'   # source term: emitted sum is \$N after STOP-DEEP widths
srcdmg R "cut record placed from the written end (row FS: short ignored, STOP-DEEP D3)" 'i.length + i.short, ELEM_BITS + 2' 'i.length + 0, ELEM_BITS + 2'

dmg W "zip + 1" 's/= settings\[31:16\];/= settings[31:16] + 16'"'"'h0001;/' $NV
dmg S "0x4C CH2 pop dead" 's/= fifo_ch2__pop & fifo_ch2__valid;/= 1'"'"'h0;/' $NV
srcdmg R "take_ready (status [4]) stuck 1" 'self.status.take_ready.eq(state == READY)' 'self.status.take_ready.eq(1)'
dmg S "single_hold ignored: hold = ~run only" 's/= ~ slot__single_hold;/= 1'"'"'h1;/' $NV   # ~single_hold terms = 1
srcdmg S "0x5B re-window without the claim gate (row RW: a re-window after the release must do nothing)" 'cmd.cmd_rewindow & claimed' 'cmd.cmd_rewindow'
srcdmg S "0x5B re-window keeps the old window (row RW: the new window rows ignored)" 'w_start.eq(st.win_start),
                         w_depth.eq(st.depth), w_len.eq(st.win_len), zip_r.eq(st.zip)]' 'w_depth.eq(st.depth)]'
dmg stream "FIFO CH1 data = CH2 data" 's/^\(  assign fifo_ch1__data = \).*;$/\1fifo_ch2__data;/' $NV
# B27-FOLLOWUP D19: one damage per clear term of the claim mirror (rows RW last check, RC)
srcdmg S "claim kept at 0x59 release (row RW: 0x5B after the release re-windows)" 'cmd.cmd_release | cmd.cmd_take | cmd.cmd_arm | cmd.cmd_run_hold | host_drop_q):' 'cmd.cmd_take | cmd.cmd_arm | cmd.cmd_run_hold | host_drop_q):'
srcdmg S "claim kept at a second 0x58 (row RC: 0x5B while it retries re-windows the dropped record)" 'cmd.cmd_release | cmd.cmd_take | cmd.cmd_arm | cmd.cmd_run_hold | host_drop_q):' 'cmd.cmd_release | cmd.cmd_arm | cmd.cmd_run_hold | host_drop_q):'
srcdmg S "claim kept one clock after cmd_arm (row RC: 0x5B in the next clock acts)" 'cmd.cmd_release | cmd.cmd_take | cmd.cmd_arm | cmd.cmd_run_hold | host_drop_q):' 'cmd.cmd_release | cmd.cmd_take | cmd.cmd_run_hold | host_drop_q):'
srcdmg S "claim kept one clock after cmd_run_hold (row RC: 0x5B in the next clock acts)" 'cmd.cmd_release | cmd.cmd_take | cmd.cmd_arm | cmd.cmd_run_hold | host_drop_q):' 'cmd.cmd_release | cmd.cmd_take | cmd.cmd_arm | host_drop_q):'
srcdmg S "host_drop_q term dropped (row RC: an arm in the take clock, the ack's claim survives)" 'cmd.cmd_release | cmd.cmd_take | cmd.cmd_arm | cmd.cmd_run_hold | host_drop_q):' 'cmd.cmd_release | cmd.cmd_take | cmd.cmd_arm | cmd.cmd_run_hold):'
# READOUT-LOAD-RACE: the LOAD -> READY step as a later assignment outside the state switch (the design before the fix)
srcdmg S "LOAD -> READY overrides a command of the same clock (row LR: release / re-window / take lost)" 'm.d.sync += prefilled.eq((state == LOAD) & ~below[0] & ~below[1])' 'm.d.sync += prefilled.eq((state == LOAD) & ~below[0] & ~below[1])
        with m.If((state == LOAD) & prefilled):
            m.d.sync += state.eq(READY)'
# S4-6 D5 (segmented memory, row Z): segment base off by one slot; segment ring mask stuck to slot; seg_sel / seg_time dead
SRC=iface.py srcdmg inv "segment base off by one slot (row Z: segment k read at k + 1)" 'Cat(Const(0, bits - n), seg_idx[:n])' 'Cat(Const(0, bits - n), (seg_idx + 1)[:n])'
SRC=iface.py srcdmg inv "segment ring mask stuck to slot size (row Z: cap_mask ignores seg_log2)" 'mask = Mux(sel, (1 << (bits - n)) - 1, mask)' 'mask = Mux(sel, mask, mask)'
# S4-6-RING D4: the ring mask of n = 2 only one bit too wide: the wptr runs past the segment's end into
# the neighbour (OR with the base bit: an even segment reads its neighbour); rows Z (n = 2 windows cross the wrap) and ZM (S16K zero margin)
SRC=iface.py srcdmg inv "ring mask of n = 2 one bit too wide (rows Z n 2, ZM: the window past the ring end reads the next segment)" 'mask = Mux(sel, (1 << (bits - n)) - 1, mask)' 'mask = Mux(sel, (1 << (bits - n + (1 if n == 2 else 0))) - 1, mask)'
srcdmg W "0x53 seg_sel stuck 0 (row Z: hold take reads segment 0)" 'self.slot.seg_sel.eq(st.seg_sel)' 'self.slot.seg_sel.eq(0)'
srcdmg R "0x54-0x56 seg_time stuck 0 (row Z: timestamp reads 0)" 'self.status.seg_time.eq(self.slot.seg_time)' 'self.status.seg_time.eq(0)'
# S4-6 D6: info valid one clock after the ack (recorder answer stage): loaded at the ack it is the previous answer
SRC=reader.py EMIT=readout srcdmg inv "record info loaded at the ack (row Z: the previous take's segment geometry)" 'with m.If(self.info_due):' 'with m.If(self.slot.ack):'
# S4-6-PAIR-TESTS D4 (row RR): a re-window in the info_due clock must not lose the record load (r_* = the raced take's record B, not the previous take's A)
srcdmg inv "r_* load skipped when a re-window is fired in the info_due clock (row RR v 0: window of the previous record)" 'rec.load(m, lambda i:' 'with m.If(~cmd.cmd_rewindow): rec.load(m, lambda i:'
# NEXT-IMAGE D3b (row L): the SINGLE window start's carry-in = the record's trigger lane, 1 when the depth reaches the ring
srcdmg inv "SINGLE window lane-blind (row L: the lane 1 trigger one window index later)" '~r_single | ring_full | r_lane' '1'
srcdmg inv "ring-full case ignored (row L deep lane 0: the window starts one sample before the record)" '~r_single | ring_full | r_lane' '~r_single | r_lane'
srcdmg inv "ring_full misses depth 0 = 65536 (row L deep lane 0: one sample before the record)" '!= 0) | (w_depth == 0))' '!= 0))'
srcdmg inv "w_off_m1 without the -1 (rows A / L: every window one sample / element late)" 'Cat(~w_depth, Const(0b111, 3))' 'Const(0, 19) - w_depth'
# the recorder keeps the lane (recorder.py, run against this readout): latched at the event; the segment table entry
run_rec() { REC_V=$1 run $NV; }   # a damaged recorder.v ($1) against the undamaged readout
SRC=recorder.py EMIT=recorder RUNNER=run_rec srcdmg R "record lane not latched at the event (row L v 1: a lane 1 record answers 0)" 'trig_lane.eq(self.trig.lane)]' 'trig_lane.eq(0)]'
SRC=recorder.py EMIT=recorder RUNNER=run_rec srcdmg R "segment table entry without the lane (row L v 4: segment hold take answers 0)" 'sel_info.trig_lane.eq(rd_entry.trig_lane)]' 'sel_info.trig_lane.eq(0)]'
dmg_done
synth $O/syn readout
simok "$OK" "$BAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$OK/$BAD dmg=$DMG"
