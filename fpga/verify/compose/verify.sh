#!/bin/bash
# compose (compositor) block verification (build host, cwd = hds307s/; spec docs/39 §4): tb on the emitted compose,
# damages that must FAIL, quick synth. Last line: VERDICT (format: fpga/verify/README.md).
#   toolchain/gf.sh run -j -n NAME -i fpga -- bash fpga/verify/compose/verify.sh
# The tb drives the block's settings record; field offsets come from fpga/verify/native/mk_fields_vh.py -> fields.vh.
set -e
. fpga/verify/ivl.sh   # iverilog -> ivl: a port-width mismatch fails the compile (TB-PORTW)
B=compose; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full; ABS=$PWD
. fpga/verify/lib.sh   # PY, run_tb, synth, verdict
(cd fpga && $PY -m hds307s.emit $B $ABS/$O/full && $PY verify/native/mk_fields_vh.py $B > $ABS/$O/fields.vh)
NV=$O/full/$B.v
run() { run_tb $V/tb_$B.v tb "$1"; }  # $1 = verilog of the native compose -> "ok bad"
read OK BAD <<< "$(run $NV)"; echo "sim: ok=$OK bad=$BAD"
cp $O/tb.log $O/tb_good.log
. fpga/verify/damage.sh   # one damage per contract row class (docs/31 §9: W setting, R read, S strobe; streams; §10 invariants)
dmg W "REF colour" "s/16'hb9f7/16'hb9f6/" $NV
dmg W "XY dot colour" "s/16'ha3df/16'ha3de/" $NV
srcdmg W "screenshot start + 1" 'shot_start.eq(st.shot_start[:17])' 'shot_start.eq(st.shot_start[:17] + 1)'
CA0=$(sed -n 's/^`define C_SHOT_STROBE //p' $O/fields.vh)   # Commands bit of shot_strobe (fields.vh, no literal index)
dmg S "0xA0 strobe dead" 's/= cmd\['$CA0'\] & settings\[[0-9]*\];/= 1'"'"'h0;/' $NV   # any settings bit (the record offset is not hard-coded)
srcdmg R "0xA4 ready stuck 1" 'self.status.shot_ready.eq(shot_ready)' 'self.status.shot_ready.eq(1)'
# overlay words (write-stream row 0x01 overlay_data) arrive in stock nibble-pair order: swapped pairs must FAIL
dmg stream "overlay nibble pairs swapped" 's/(wstream__data)/((wstream__addr == 8'"'"'h01) ? {wstream__data[11:8], wstream__data[15:12], wstream__data[3:0], wstream__data[7:4]} : wstream__data)/' $NV
# overlay / REF write pointers (write-stream rows 0x03 / 0x70 in docs/46, regmap_v3 WSTREAM), damaged on the
# Python source
srcdmg stream "overlay_ptr ignored" 'ovl_addr.eq(Cat(C(0, 2), self.wstream.data[:15]))' 'ovl_addr.eq(ovl_addr)'
srcdmg stream "overlay wrap 19199 -> 0 lost" 'Mux(ovl_addr == PIXELS - 1, 0, ovl_next)' 'ovl_next'
srcdmg stream "ref_ptr slot 3 base wrong (1199 -> slot 3 column 300)" 'Mux(ref_ge[2], 900,' 'Mux(ref_ge[2], 899,'
srcdmg stream "REF column 299 does not advance the slot" 'ref_col == REF_COLS - 1' 'ref_col == REF_COLS'
# live spans (docs/46 rows 0x68 / 0x69 write stream, 0x6A command span_swap), damaged on the Python source
srcdmg stream "span column 299 does not advance the lane" 'span_col_last.eq(span_col == PLOT_COLS - 1)' 'span_col_last.eq(span_col == PLOT_COLS)'
srcdmg stream "span lane 1 wraps to lane 0 (lane 2 skipped)" 'Mux(span_lane[1], 0, span_lane + 1)' 'Mux(span_lane[0], 0, span_lane + 1)'
srcdmg stream "span lane 2 not drawn in the palette_10 colour" 'under.eq(span3_colour)' 'under.eq(ch2_colour)'
srcdmg S "span swap strobe ignored" 'self.cmd.cmd_span_swap & ~self.status.span_pending' 'self.cmd.cmd_span_swap & C(0, 1)'
srcdmg S "span swap strobe while pending not ignored" 'self.cmd.cmd_span_swap & ~self.status.span_pending' 'self.cmd.cmd_span_swap'
dmg_done
synth $O/full compose
simok "$OK" "$BAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$OK/$BAD dmg=$DMG"
