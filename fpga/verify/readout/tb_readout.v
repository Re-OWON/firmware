// readout block tb (docs/35 §4; PROCESS-CUT D9): ONE build of the emitted `recorder` + `store` + `readout`, wired as
// in hds307s/top.py (recorder.slot_host <-> readout.slot, store.rd_host <-> readout.rd, recorder.store_wr -> store.wr;
// the xy slot / read port idle). No block models another: the take / ack / none / info / seg_* answers are the real
// recorder's, the store holds what the recorder wrote. The tb is the front end (rec stream: lanes = h(idx)), the
// trigger (one event per arm rise, 20 elements after it unless evblk), the facade (one settings row feeds both blocks:
// RUN, SCAN, DEPTH, ZIP; cmd.record_start as tb_recorder) and the firmware (0x58 take, 0x59 release, 0x5B re-window,
// 0x4B / 0x4C FIFO reads one per 16 clocks, data taken before the pop; status reads).
// Expected data: `mem` = a byte mirror of the recorder -> store write bus (store.py: narrow = 2 bytes at addr & ~1,
// wide = 4 bytes); the window placement is the tb's own arithmetic on the info the recorder answered on the slot bus
// (latched in the clock after the ack = the iface.py SlotPort contract): first = end - depth + win_start, end = start +
// length + short (elements; SINGLE / PEAK in samples, 2 per element), ring = slot (32 KB at slot x 0x8000), deep (the
// store) or segment (65536 >> seg_log2 bytes at seg_idx x that). One line per failure ("BAD ..."), counts at the end.
// Row groups (+rows=<hex mask>, default all): 1 N / A / A2 (first take before any DONE: none + retries; run takes per
// fmt: NEWER_THAN + mark, take_len, window, release drops 0x3B); 2 B (hold takes, ZIP DUAL / SINGLE / PEAK); 4 E / E1 /
// E3 / SH (scan FILLING take with the stream paused at the take, a young FILLING record, nones without a trigger, a
// held SINGLE sweep -> hold take); 8 F / FS / G (deep DUAL record, windows across store byte 0x8000 and the store wrap
// by re-window; deep record cut by a stop request: take_short = info short, the window placed from the nominal end;
// SINGLE depth 0 = 65536 samples); 16 RW / RC / RR (re-window on the claimed record, every claim clear term, a
// re-window / release in the ack clock and in the info_due clock of a real take); 32 Z (segmented memory, DUAL /
// SINGLE / PEAK, n = 1..4, every segment overfilled (record = the ring), depth = the ring: run take = newest segment,
// hold take at seg_sel k = segment k, window across the ring end by re-window, seg_time = the recorder's, seg_sel
// = 2^n -> none until seg_sel is valid again); 64 L (SINGLE trigger lane, NEXT-IMAGE D3b: full-depth windows of slot
// 4K, deep 64K and segment records triggered on pair sample 0 / 1: only record samples, the trigger at one window index).
// 128 LR (READOUT-LOAD-RACE: a release / re-window / take in every clock of LOAD, the LOAD -> READY clock included).
// 256 AR (READOUT-ARM-STOP: an arm / a run/hold in every read-out state and every clock of LOAD ends the read-out).
// 512 CL (command sweep: a release / re-window / take in every clock from a take, and from a re-window, to past
// take_ready; the take also in run mode).
// SINGLE window model (readout.py first_cin): one sample before the pair-aligned start unless the record's trigger lane
// (info [100]) is 1 or the depth reaches the ring (ring full).
`timescale 1ns/1ps
`include "fields.vh"       // readout: F_* on settings, S_* on status, C_* (fpga/verify/native/mk_fields_vh.py readout)
`include "fields_rec.vh"   // recorder: RF_* on rset, RS_* on rstatus (readout/verify.sh renames them)
// Checks. `CHECK(good, (message)) counts one check: ok only when `good` is 1; 0 and unknown (X) are bad and print the
// message, the argument list of a $display. `MUST(good, (message)) reports a failure in the same way but counts no ok (rules
// watched in every clock, setup conditions). _FEW: the message is printed only while `show` is true, the failure always
// counts. No semicolon after a use: each is a complete statement, `MUST may be followed by an else.
`define MUST_FEW(good, show, message) if ((good) !== 1'b1) begin bad = bad + 1; if (show) $display message; end
`define MUST(good, message) `MUST_FEW(good, 1, message)
`define CHECK_FEW(good, show, message) `MUST_FEW(good, show, message) else ok = ok + 1;
`define CHECK(good, message) `CHECK_FEW(good, 1, message)
module tb_readout;
  reg clk = 0, rst = 0;
  reg [`SETTINGS_W-1:0] settings = 0; reg [`RSETTINGS_W-1:0] rset = 0; reg [`CMD_W-1:0] cmd = 0;
  // ---- the bus between the blocks (observed, never driven by the tb) ----
  wire rtake, rrel, rmark, rack, rnone, rslot, rdone, rdslot, rsh; wire [1:0] rkind; wire [100:0] rinfo;
  wire [15:0] rdno; wire [3:0] rssel, rsidx; wire [2:0] rslog; wire [39:0] rstime;
  wire hvalid, hready, hrvalid; wire [15:0] haddr; wire [31:0] hrdata;
  wire swe, swide; wire [15:0] saddr; wire [31:0] sdata;
  wire arm; wire [`RSTATUS_W-1:0] rstatus; wire record_done;
  wire xa, xn, xs, xd, xds, xsh; wire [100:0] xinfo; wire [15:0] xdno; wire [2:0] xlog; wire [3:0] xidx; wire [39:0] xtime;
  wire xrdy, xrvl; wire [31:0] xrdata;
  // ---- front end / trigger ----
  reg rvalid_in = 0, freeze = 0, freeze_on_take = 0; reg [16:0] ridx = 0; reg [1:0] fmt = 0;
  // elane: the event's pair sample (TriggerPort lane, row L)
  reg ev = 0, elane = 0; reg [16:0] eidx = 0; reg [16:0] hist [0:5]; reg fired = 0, arm_q = 0, evblk = 0; integer armcnt = 0;
  function [7:0] h(input [16:0] x, input integer l); h = x[7:0] * 8'd7 + l * 61 + x[15:8] + x[16] * 8'd99; endfunction
  wire [31:0] lanes = {h(ridx, 3), h(ridx, 2), h(ridx, 1), h(ridx, 0)};
  // ---- firmware side ----
  reg [1:0] pop = 0;
  wire [15:0] d1, d2; wire v1, v2; wire [`STATUS_W-1:0] status;
  wire [15:0] take_len = status[`S_TAKE_LEN_LSB +: 16], take_short = status[`S_TAKE_SHORT_LSB +: 16];   // 0x5A / 0x5C
  wire [39:0] seg_time = status[`S_SEG_TIME_LSB +: 40];                                                 // 0x54-0x56
  wire ready = status[`S_TAKE_READY_LSB];                                                               // 0x0E [4]
  wire stopped = rstatus[`RS_STOPPED_LSB]; wire [4:0] seg_count = rstatus[`RS_SEG_COUNT_LSB +: 5];

  recorder rec(.clk(clk), .rst(rst),
    .rec__valid(rvalid_in), .rec__elem({fmt, lanes, ridx}),
    .trig__event(ev), .trig__idx(eidx), .trig__lane(elane), .trig__forced(1'b0), .trig__arm(arm),
    .store_wr__we(swe), .store_wr__addr(saddr), .store_wr__data(sdata), .store_wr__wide(swide),
    .slot_xy__take(1'b0), .slot_xy__kind(2'd0), .slot_xy__release(1'b0), .slot_xy__mark(1'b0),
    .slot_xy__ack(xa), .slot_xy__none(xn), .slot_xy__slot(xs), .slot_xy__info(xinfo),
    .slot_xy__done(xd), .slot_xy__done_slot(xds), .slot_xy__done_record_no(xdno), .slot_xy__single_hold(xsh),
    .slot_xy__seg_sel(4'd0), .slot_xy__seg_log2(xlog), .slot_xy__seg_idx(xidx), .slot_xy__seg_time(xtime),
    .slot_host__take(rtake), .slot_host__kind(rkind), .slot_host__release(rrel), .slot_host__mark(rmark),
    .slot_host__ack(rack), .slot_host__none(rnone), .slot_host__slot(rslot), .slot_host__info(rinfo),
    .slot_host__done(rdone), .slot_host__done_slot(rdslot), .slot_host__done_record_no(rdno), .slot_host__single_hold(rsh),
    .slot_host__seg_sel(rssel), .slot_host__seg_log2(rslog), .slot_host__seg_idx(rsidx), .slot_host__seg_time(rstime),
    .settings(rset), .cmd(cmd), .status(rstatus), .record_done(record_done));
  store sto(.clk(clk), .rst(rst),
    .wr__we(swe), .wr__addr(saddr), .wr__data(sdata), .wr__wide(swide),
    .rd_xy__valid(1'b0), .rd_xy__addr(16'd0), .rd_xy__ready(xrdy), .rd_xy__rvalid(xrvl), .rd_xy__rdata(xrdata),
    .rd_host__valid(hvalid), .rd_host__addr(haddr), .rd_host__ready(hready), .rd_host__rvalid(hrvalid), .rd_host__rdata(hrdata));
  readout dut(.clk(clk), .rst(rst), .slot__take(rtake), .slot__kind(rkind), .slot__release(rrel), .slot__mark(rmark),
    .slot__ack(rack), .slot__none(rnone), .slot__slot(rslot), .slot__info(rinfo), .slot__done(rdone), .slot__done_slot(rdslot),
    .slot__done_record_no(rdno), .slot__single_hold(rsh), .slot__seg_sel(rssel), .slot__seg_log2(rslog),
    .slot__seg_idx(rsidx), .slot__seg_time(rstime), .rd__valid(hvalid), .rd__addr(haddr), .rd__ready(hready),
    .rd__rvalid(hrvalid), .rd__rdata(hrdata), .fifo_ch1__data(d1), .fifo_ch1__valid(v1), .fifo_ch1__pop(pop[0]),
    .fifo_ch2__data(d2), .fifo_ch2__valid(v2), .fifo_ch2__pop(pop[1]), .settings(settings), .cmd(cmd), .status(status));
  always #4 clk = ~clk;

  // facade: one register row feeds every block that reads it; cmd.record_start (facade.py apply_ev) as tb_recorder
  always @* begin `RF_RUN = `F_RUN; `RF_SCAN = `F_SCAN; `RF_DEPTH = `F_DEPTH; end
  reg run_m = 0, stop_m = 0;
  always @(posedge clk) begin run_m <= `RF_RUN; stop_m <= `RF_STOP_REQ; end
  always @* cmd[`C_RECORD_START] = cmd[`C_CMD_ARM] | (`RF_RUN & ~run_m) | (stop_m & ~`RF_STOP_REQ);

  // store mirror (store.py write lanes) and bus taps
  reg [7:0] mem [0:65535];
  integer ok = 0, bad = 0, i, ntake = 0, nrel = 0, nnone = 0, nk2 = 0, ndone = 0, nev = 0, nack = 0;   // nack = takes answered with a record
  reg [1:0] last_kind = 0; reg got_mark = 0, due_q = 0;
  reg [100:0] tinfo = 0; reg tslot = 0; reg [2:0] tlog = 0; reg [3:0] tidx = 0;   // the last answered take (info_due)
  always @(posedge clk) begin
    if (swe) begin
      if (swide) begin mem[{saddr[15:2], 2'd0}] <= sdata[7:0]; mem[{saddr[15:2], 2'd1}] <= sdata[15:8];
                       mem[{saddr[15:2], 2'd2}] <= sdata[23:16]; mem[{saddr[15:2], 2'd3}] <= sdata[31:24]; end
      else begin mem[{saddr[15:1], 1'b0}] <= sdata[7:0]; mem[{saddr[15:1], 1'b1}] <= sdata[15:8]; end
    end
    rvalid_in <= !freeze;
    if (rvalid_in) ridx <= ridx + 1;
    hist[0] <= rvalid_in ? ridx + 1 : ridx; hist[1] <= hist[0]; hist[2] <= hist[1]; hist[3] <= hist[2]; hist[4] <= hist[3]; hist[5] <= hist[4];
    arm_q <= arm; ev <= 0;
    if (arm && !arm_q) begin fired <= 0; armcnt <= 0; end else if (arm) armcnt <= armcnt + 1;
    if (arm && arm_q && !fired && !evblk && armcnt >= 20) begin ev <= 1; eidx <= hist[5]; fired <= 1; end
    if (ev) nev = nev + 1;
    if (rdone) ndone = ndone + 1;
    if (rtake) begin ntake = ntake + 1; last_kind <= rkind; if (rkind == 2) nk2 = nk2 + 1; if (freeze_on_take) freeze <= 1; end
    if (rrel) nrel = nrel + 1;
    if (rmark) got_mark = 1;
    if (rack && rnone) nnone = nnone + 1;
    if (rack && !rnone) nack = nack + 1;
    due_q <= rack && !rnone;
    if (due_q) begin tinfo <= rinfo; tslot <= rslot; tlog <= rslog; tidx <= rsidx; end
  end

  // may_print(row): 1 for the first PRINT_MAX failures of each row name, so that a row that fails often hides no other row
  localparam PRINT_MAX = 8;
  reg [8*24-1:0] print_name [0:63]; integer print_count [0:63]; integer print_rows = 0;
  function may_print(input [8*24-1:0] row);
    integer p;
    begin
      p = 0; while (p < print_rows && print_name[p] !== row) p = p + 1;
      if (p == print_rows && p < 64) begin print_name[p] = row; print_count[p] = 0; print_rows = print_rows + 1; end
      may_print = 1;
      if (p < 64) begin print_count[p] = print_count[p] + 1; may_print = print_count[p] <= PRINT_MAX; end
    end
  endfunction

  // Rules that hold in every clock, whatever row runs (values before the clock edge):
  //   ready    docs/35 "ready" / "release": take_ready is 0 in the clock after a take, a release, an arm or a run/hold
  //   prefill  docs/35 "ready": take_ready rises only with a word in both FIFOs
  //   head     docs/35 "FIFOs": while take_ready is 1, the word at a FIFO's head stays until it is popped
  //   known    no handshake signal is ever unknown
  reg rule_end = 0, rule_ready = 0; reg [1:0] rule_held = 0; reg [15:0] rule_d1 = 0, rule_d2 = 0;
  wire rule_cmd = cmd[`C_CMD_TAKE] | cmd[`C_CMD_RELEASE] | cmd[`C_CMD_ARM] | cmd[`C_CMD_RUN_HOLD] | cmd[`C_CMD_REWINDOW];
  always @(posedge clk) begin
    if (rule_end) begin `MUST_FEW(!ready, may_print("RULE ready"), ("BAD RULE ready: take_ready %b in the clock after a take, release, arm or run/hold", ready)) end
    if (ready && !rule_ready) begin `MUST_FEW(v1 && v2, may_print("RULE prefill"), ("BAD RULE prefill: take_ready rises with FIFO valid %b %b", v1, v2)) end
    if (rule_held[0]) begin `MUST_FEW(v1 && d1 == rule_d1, may_print("RULE head 1"), ("BAD RULE head ch 1: valid %b data %h without a pop, before %h", v1, d1, rule_d1)) end
    if (rule_held[1]) begin `MUST_FEW(v2 && d2 == rule_d2, may_print("RULE head 2"), ("BAD RULE head ch 2: valid %b data %h without a pop, before %h", v2, d2, rule_d2)) end
    `MUST_FEW((^{ready, v1, v2, rtake, rrel, rmark, rack, rdone, arm, swe, hvalid, hready, hrvalid}) !== 1'bx,
              may_print("RULE known"), ("BAD RULE known: a handshake signal is unknown: ready %b fifo valid %b %b slot take %b release %b mark %b ack %b done %b arm %b store write %b read %b %b %b",
              ready, v1, v2, rtake, rrel, rmark, rack, rdone, arm, swe, hvalid, hready, hrvalid))
    rule_end <= cmd[`C_CMD_TAKE] | cmd[`C_CMD_RELEASE] | cmd[`C_CMD_ARM] | cmd[`C_CMD_RUN_HOLD];
    rule_ready <= ready; rule_held <= {v2 & ~pop[1], v1 & ~pop[0]} & {2{ready & ~rule_cmd}}; rule_d1 <= d1; rule_d2 <= d2;
  end

  // ---- geometry of the taken record and expected samples ----
  function integer rbytes(input integer dummy);   // ring bytes of the taken record
    rbytes = tlog != 0 ? (65536 >> tlog) : (tinfo[83] ? 65536 : 32768);
  endfunction
  function integer rbase(input integer dummy);
    rbase = tlog != 0 ? tidx * (65536 >> tlog) : (tinfo[83] ? 0 : tslot * 32768);
  endfunction
  function integer scap(input integer f);         // ring size in the window's domain (DUAL elements, else samples)
    scap = f == 1 ? rbytes(0) : rbytes(0) / 2;
  endfunction
  function integer first(input integer f, input integer ws);   // first window element / sample
    integer e, d;
    begin
      e = tinfo[47:32]; e = e + tinfo[64:48]; e = e + tinfo[99:84]; d = `F_DEPTH;
      if (f != 0) e = 2 * e;
      if (f == 1 && !tinfo[100] && (d == 0 ? 65536 : d) < scap(1)) e = e - 1;   // SINGLE lane 0, ring not full (row L)
      first = ((e - d + ws) % scap(f) + scap(f)) % scap(f);
    end
  endfunction
  function [7:0] smp(input integer f, input integer c, input integer e0, input integer n);
    integer rb, b, p;
    begin
      rb = rbytes(0); b = rbase(0); p = e0 + n;
      if (f == 2) smp = mem[b + ((p / 2) % (rb / 4)) * 4 + 2 * c + p % 2];
      else if (f == 1) smp = mem[b + p % rb];
      else smp = mem[b + (p % (rb / 2)) * 2 + c];
    end
  endfunction
  function integer sx(input [7:0] v); sx = v[7] ? v - 256 : v; endfunction
  function integer tlen(input integer dummy); tlen = tinfo[64:48] > 65535 ? 65535 : tinfo[64:48]; endfunction

  // ---- firmware helpers ----
  reg [15:0] got;
  task rdfifo(input integer c);                   // one firmware read: data before the pop, then 16 clocks
    begin
      `MUST_FEW(!(!(c == 0 ? v1 : v2)), may_print(c == 0 ? "fifo 0" : "fifo 1"), ("BAD fifo %0d not valid", c))
      got = c == 0 ? d1 : d2;
      @(posedge clk) #1 pop[c] = 1; @(posedge clk) #1 pop[c] = 0; repeat (14) @(posedge clk); #1;
    end
  endtask
  task rdq(input integer c);                      // fast firmware read (row L full-depth windows): wait valid, data, pop
    integer t; begin t = 0;
      while ((c == 0 ? v1 : v2) !== 1'b1 && t < 4000) begin @(posedge clk) #1; t = t + 1; end
      `MUST_FEW(!(!(c == 0 ? v1 : v2)), may_print(c == 0 ? "fifo 0" : "fifo 1"), ("BAD fifo %0d not valid", c))
      got = c == 0 ? d1 : d2;
      @(posedge clk) #1 pop[c] = 1; @(posedge clk) #1 pop[c] = 0; @(posedge clk) #1;
    end
  endtask
  task req; begin @(posedge clk) #1 got_mark = 0; cmd[`C_CMD_TAKE] = 1; @(posedge clk) #1 cmd[`C_CMD_TAKE] = 0; end endtask
  task rel; begin @(posedge clk) #1 cmd[`C_CMD_RELEASE] = 1; @(posedge clk) #1 cmd[`C_CMD_RELEASE] = 0; end endtask
  task rewin; begin @(posedge clk) #1 got_mark = 0; cmd[`C_CMD_REWINDOW] = 1; @(posedge clk) #1 cmd[`C_CMD_REWINDOW] = 0; end endtask
  task arm_cmd; begin @(posedge clk) #1 cmd[`C_CMD_ARM] = 1; @(posedge clk) #1 cmd[`C_CMD_ARM] = 0; end endtask
  task wait_ready; integer t; begin t = 0; while (ready !== 1'b1 && t < 600000) begin @(posedge clk) #1; t = t + 1; end
    `MUST(ready, ("BAD 0x3B never 1")) end endtask
  task wait_done(input integer k); integer d0, t; begin d0 = ndone; t = 0;
    while (ndone < d0 + k && t < 600000) begin @(posedge clk) #1; t = t + 1; end
    `MUST(ndone >= d0 + k, ("BAD no DONE")) end endtask
  task set_fmt(input integer f);                  // stream fmt + the recorder's mode rows (fmt change -> new record)
    begin #1 fmt = f; `RF_INTERLEAVE = f == 1; `RF_PEAK = f == 2; end
  endtask
  task check(input [8*64-1:0] row, input good); `CHECK(good, ("BAD %0s", row)) endtask   // row = the name printed when it fails
  task chkr(input [8*4-1:0] row, input integer c, input integer exp, input integer n);
    begin `CHECK_FEW(got == {{8{exp[7]}}, exp[7:0]},
      may_print(row), ("BAD %0s ch %0d n %0d got %h exp %h (slot %0d deep %0d log %0d idx %0d start %0d len %0d short %0d)", row, c, n, got, exp & 255, tslot, tinfo[83], tlog, tidx, tinfo[47:32], tinfo[64:48], tinfo[99:84])) end
  endtask
  task chk_len(input [8*4-1:0] row);              // take_len (0x5A) = the answered record's length (saturated)
    begin `CHECK(take_len == tlen(0), ("BAD %0s take_len %0d exp %0d", row, take_len, tlen(0))) end
  endtask
  integer e0;
  task win(input [8*4-1:0] row, input integer f, input integer zp, input integer np);   // np points per channel
    integer c2, q, z2, s2, mx2, mn2;
    begin
      e0 = first(f, `F_WIN_START);
      for (c2 = 0; c2 < 2; c2 = c2 + 1)
        if (zp == 1) for (q = 0; q < np; q = q + 1) begin rdfifo(c2); chkr(row, c2, smp(f, c2, e0, q), q); end
        else for (q = 0; q < np / 2; q = q + 1) begin
          mx2 = -999; mn2 = 999;
          for (z2 = 0; z2 < zp; z2 = z2 + 1) begin s2 = sx(smp(f, c2, e0, zp * q + z2)); if (s2 > mx2) mx2 = s2; if (s2 < mn2) mn2 = s2; end
          rdfifo(c2); chkr(row, c2, mx2, 2 * q); rdfifo(c2); chkr(row, c2, mn2, 2 * q + 1);
        end
    end
  endtask
  task defaults;   // run, DUAL, 3000-element slot records, window 10 / 600 of depth 1000, ZIP 1
    begin #1 `F_RUN = 1; `F_SCAN = 0; `RF_STOP_REQ = 0; `RF_TRIG_SWEEP = 0; `RF_SEG_LOG2 = 0; `F_SEG_SEL = 0;
      `F_DEPTH = 1000; `F_WIN_START = 10; `F_WIN_LEN = 600; `F_ZIP = 1; `RF_PRE_LEN = 1500; `RF_POST_LEN = 1500;
      evblk = 0; freeze = 0; freeze_on_take = 0; set_fmt(0); arm_cmd; wait_done(1); end
  endtask
  function integer xstart(input integer f, input integer t, input integer np);   // win_start that puts sample np/2 on ring position t
    xstart = ((t - np / 2 - first(f, 0)) % scap(f) + scap(f)) % scap(f);
  endfunction
  function xfits(input integer f, input integer t, input integer np);   // that window lies inside the depth
    xfits = xstart(f, t, np) <= (`F_DEPTH == 0 ? 65536 : `F_DEPTH) - `F_WIN_LEN;
  endfunction
  task xwin(input [8*4-1:0] row, input integer f, input integer t, input integer np);   // re-window so sample np/2 crosses ring position t
    integer ws;
    begin
      ws = xstart(f, t, np);
      `MUST(xfits(f, t, np), ("BAD %0s target %0d out of the window range (win_start %0d)", row, t, ws))
      else begin #1 `F_WIN_START = ws; rewin; wait_ready; win(row, f, 1, np); end
    end
  endtask

  integer rows, f, k, r, v, nd, zq, zn, zc, zk, zcross = 0; reg [39:0] zt;
  integer lrc, lrk, lrpast, lrin, lrtrans, lrup; reg lrlast;
  integer arc, ark, arpast, artrans, arup; integer arhit [0:7]; reg [2:0] ars, ara; reg arr;
  task ar_shot;                                   // cmd_arm (arc 0) / cmd_run_hold (arc 1) in this clock; notes state before / after, ready after
    begin ars = dut.dut.state; arhit[ars] = arhit[ars] + 1; if (ars == 3'd6 && dut.dut.prefilled) artrans = artrans + 1;
      if (arc == 0) cmd[`C_CMD_ARM] = 1; else cmd[`C_CMD_RUN_HOLD] = 1;
      @(posedge clk) #1 cmd[`C_CMD_ARM] = 0; cmd[`C_CMD_RUN_HOLD] = 0; ara = dut.dut.state; arr = ready; arup = 0; end
  endtask
  task ar_quiet(input integer n);                 // arup counts the clocks with take_ready or a FIFO word
    repeat (n) begin @(posedge clk) #1; if ((ready || v1 || v2) !== 1'b0) arup = arup + 1; end
  endtask
  task ar_check;                                  // the visible outcome of the shot
    `CHECK(!arr && arup == 0 && ntake == k,
      ("BAD AR %0s in state %0d (shot clock %0d): state %0d take_ready %0d right after it, take_ready / FIFO valid in %0d clocks, %0d takes", arc == 0 ? "arm" : "run/hold", ars, ark, ara, arr, arup, ntake - k))
  endtask
  // row CL: clb = the sweep starts at a take (0) or at a re-window (1); clc = the command (0 release, 1 re-window, 2 take);
  // cld = clocks from the start to the command; cln = clocks from the start to take_ready (measured)
  localparam CL_SHOTS = 176, CL_RUN_SHOTS = 56;
  integer clb, clc, cld, cln, cln2, clt, clup, cltakes, clacks; reg clnew, clready;
  task cl_wait;                                   // clt = clocks until take_ready
    begin clt = 0; while (ready !== 1'b1 && clt < 4000) begin @(posedge clk) #1; clt = clt + 1; end
      `MUST(ready, ("BAD CL no take_ready within 4000 clocks: start %0d command %0d clock %0d", clb, clc, cld)) end
  endtask
  // the store serves its readers in turn, so the load length depends on the turn at the start: start at the same one
  task cl_turn; while (hready !== 1'b1) begin @(posedge clk) #1; end endtask
  task cl_start;                                  // window A (33 outputs before take_ready), then the start command
    begin
      #1 `F_WIN_START = 10; `F_ZIP = 1; `F_WIN_LEN = 32; cltakes = ntake; clacks = nack; cl_turn; req;
      if (clb == 1) begin cl_wait; cl_turn; rewin; end
    end
  endtask
  task cl_shot;                                   // window B and command clc in this clock; the counts just before it
    begin
      k = ntake; r = nrel; nd = ndone; clready = ready; clnew = nack != clacks;
      `F_WIN_START = 500; `F_ZIP = 3; `F_WIN_LEN = 7; got_mark = 0;
      if (clc == 0) cmd[`C_CMD_RELEASE] = 1; else if (clc == 1) cmd[`C_CMD_REWINDOW] = 1; else cmd[`C_CMD_TAKE] = 1;
      @(posedge clk) #1 cmd[`C_CMD_RELEASE] = 0; cmd[`C_CMD_REWINDOW] = 0; cmd[`C_CMD_TAKE] = 0;
    end
  endtask
  task cl_run_check;                              // run mode: the outcome of the second take (19 checks)
    begin
      `MUST(!ready, ("BAD CL take in run mode %0d clocks after the ack: take_ready %b right after it", cld, ready))
      else begin
        ok = ok + 1; wait_ready;
        `CHECK(nack == clacks + 2 && ndone != nd && got_mark && last_kind == 1,
          ("BAD CL take in run mode %0d clocks after the ack: %0d records answered, %0d DONE, mark %b kind %0d", cld, nack - clacks, ndone - nd, got_mark, last_kind))
        chk_len("CLr"); win("CLr", 0, 3, 8);
      end
      rel; repeat (20) @(posedge clk);
    end
  endtask
  integer lw, lr, lofs, lq, lc; integer lt [0:4];
  task stop_on_bad; begin if (bad != 0) begin $display("RESULT ok=%0d bad=%0d", ok, bad); $finish; end end endtask   // a failing run (damage) ends at its row group
  initial begin
    if (!$value$plusargs("rows=%h", rows)) rows = 'hffff;
    for (i = 0; i < 6; i = i + 1) hist[i] = 0;
    for (i = 0; i < 65536; i = i + 1) mem[i] = 0;
    repeat (20) @(posedge clk);
    // N: the first run take after the start, before any DONE: NEWER_THAN answered none, the readout retries, READY at the first DONE
    #1 `F_RUN = 1; `F_DEPTH = 1000; `F_WIN_START = 10; `F_WIN_LEN = 600; `F_ZIP = 1; `RF_PRE_LEN = 1500; `RF_POST_LEN = 1500;
    arm_cmd; req; wait_ready;
    check("N no none before the first DONE", nnone != 0); check("N kind / mark", last_kind == 1 && got_mark);
    if (rows & 1) begin chk_len("N"); win("N", 0, 1, 100); end
    rel; repeat (3) @(posedge clk);
    if (rows & 1) begin
      // A: run takes per fmt (NEWER_THAN + mark), take_len, 300 points per channel; release -> 0x3B 0
      for (f = 0; f < 3; f = f + 1) begin
        set_fmt(f); arm_cmd; wait_done(2); r = nrel;
        req; wait_ready;
        check("A kind (NEWER_THAN while running)", last_kind == 1); check("A no mark at a run-mode 0x58", got_mark);
        check("A fmt of the record", tinfo[66:65] == f);
        chk_len("A"); win("A", f, 1, 300);
        rel; repeat (3) @(posedge clk);
        check("A 0x3B after the release", !ready); check("A releases", nrel == r + 1);
        $display("INFO A fmt %0d ok %0d bad %0d", f, ok, bad);
      end
      // A2: SINGLE, odd start: the first sample sits mid-word
      set_fmt(1); arm_cmd; wait_done(2); #1 `F_WIN_START = 11; req; wait_ready; win("A2", 1, 1, 200); rel; #1 `F_WIN_START = 10;
      $display("INFO A2 ok %0d bad %0d", ok, bad);
    end
    stop_on_bad;
    if (rows & 2) begin
      // B: hold (RUN 0, no record ends): DONE_ELSE_FILLING, no mark; ZIP 3 / 5 DUAL, ZIP 10 SINGLE, ZIP 5 PEAK
      for (f = 0; f < 3; f = f + 1) begin
        defaults; set_fmt(f); arm_cmd; wait_done(2); #1 `F_RUN = 0; repeat (10) @(posedge clk);
        for (k = 0; k < (f == 0 ? 2 : 1); k = k + 1) begin
          #1 `F_ZIP = f == 1 ? 10 : (k ? 5 : 3);
          req; wait_ready;
          check("B kind (DONE_ELSE_FILLING in hold)", last_kind == 3); check("B mark in hold", !got_mark);
          win("B", f, `F_ZIP, 200); rel;
        end
        $display("INFO B fmt %0d ok %0d bad %0d", f, ok, bad);
      end
    end
    stop_on_bad;
    if (rows & 4) begin
      // E: scan (scan applied at the next start): FILLING take, no mark, take_len = the length so far; the stream
      // pauses at the take (the window of a filling record must not move under the reads); E1: a young FILLING record
      defaults; #1 `F_SCAN = 1; arm_cmd; repeat (6000) @(posedge clk);
      for (k = 0; k < 2; k = k + 1) begin
        if (k) begin arm_cmd; repeat (200) @(posedge clk); end
        #1 freeze_on_take = 1; req; wait_ready;
        check("E kind (FILLING in scan)", last_kind == 2); check("E mark in scan", !got_mark);
        chk_len("E"); win("E", 0, 1, 100);
        rel; repeat (3) @(posedge clk); chk_len("E held");
        #1 freeze = 0; freeze_on_take = 0;
        $display("INFO E%0d length %0d ok %0d bad %0d", k, tinfo[64:48], ok, bad);
      end
      // E3: run take without trigger events: nones and retries, never FILLING, mark; READY once events resume
      defaults; #1 evblk = 1; repeat (4000) @(posedge clk); arm_cmd; nk2 = 0; k = nnone;
      req; repeat (20000) @(posedge clk); #1;
      check("E3 READY without a DONE", !ready); check("E3 no retry", nnone >= k + 2);
      #1 evblk = 0; wait_ready;
      check("E3 kind", nk2 == 0 && last_kind == 1); check("E3 no mark", got_mark);
      win("E3", 0, 1, 100); rel;
      // SH: run + a held SINGLE sweep (0x31 sweep 2, the recorder's single_hold): hold take DONE_ELSE_FILLING, no mark;
      // the sweep back to AUTO + ARM: NEWER_THAN + mark again
      defaults; #1 `RF_TRIG_SWEEP = 2; arm_cmd; k = 0;
      while (rsh !== 1'b1 && k < 100000) begin @(posedge clk) #1; k = k + 1; end
      check("SH no single_hold", rsh);
      req; wait_ready;
      check("SH kind (run + single_hold)", last_kind == 3); check("SH mark with single_hold", !got_mark);
      win("SH", 0, 1, 100); rel; repeat (3) @(posedge clk);
      #1 `RF_TRIG_SWEEP = 0; arm_cmd; wait_done(1); req; wait_ready;
      check("SH after: NEWER_THAN + mark", last_kind == 1 && got_mark); rel;
      $display("INFO E / SH ok %0d bad %0d", ok, bad);
    end
    stop_on_bad;
    if (rows & 8) begin
      // F: deep DUAL record (depth 32000 > a slot: one record over the store); windows across store byte 0x8000 and the wrap
      defaults; #1 `F_DEPTH = 32000; `RF_PRE_LEN = 30000; `RF_POST_LEN = 10000; arm_cmd; wait_done(1);
      req; wait_ready; check("F not a deep record", tinfo[83]); chk_len("F"); win("F", 0, 1, 100);
      xwin("F8K", 0, 16384, 100); xwin("Fwr", 0, 32768, 100); rel; repeat (3) @(posedge clk);
      $display("INFO F deep start %0d len %0d ok %0d bad %0d", tinfo[47:32], tinfo[64:48], ok, bad);
      // FS: the deep record cut mid-post by a stop request (0x2D 1, then RUN 0): short != 0, take_short = short, the
      // window placed from the nominal end start + length + short; release 0x2D 0 with RUN 1
      arm_cmd; k = nev; i = 0; while (nev == k && i < 600000) begin @(posedge clk); i = i + 1; end
      `MUST(nev != k, ("BAD FS no trigger event after the arm"))
      repeat (3000) @(posedge clk);
      #1 `RF_STOP_REQ = 1; @(posedge clk) #1 `F_RUN = 0; k = 0;
      while (stopped !== 1'b1 && k < 4000) begin @(posedge clk) #1; k = k + 1; end
      repeat (100) @(posedge clk);
      req; wait_ready;
      check("FS not a deep record", tinfo[83]); check("FS no short (record not cut)", tinfo[99:84] != 0);
      chk_len("FS"); check("FS take_short != info short", take_short == tinfo[99:84]);
      win("FS", 0, 1, 100); rel; repeat (3) @(posedge clk);
      $display("INFO FS short %0d ok %0d bad %0d", tinfo[99:84], ok, bad);
      #1 `RF_STOP_REQ = 0; `F_RUN = 1;
      // G: SINGLE depth 0 = 65536 samples: a deep record over the whole store (32768 elements), windows across
      // sample 32768 (byte 0x8000) and the store wrap 65535 -> 0
      defaults; set_fmt(1); #1 `F_DEPTH = 0; `RF_PRE_LEN = 66000; `RF_POST_LEN = 4000; arm_cmd; wait_done(1);
      req; wait_ready; check("G not a deep record", tinfo[83]); check("G length", tinfo[64:48] == 32768);
      chk_len("G"); win("G", 1, 1, 100); xwin("G32K", 1, 32768, 100); xwin("Gwr", 1, 65536, 100); rel;
      $display("INFO F / FS / G ok %0d bad %0d", ok, bad);
    end
    stop_on_bad;
    if (rows & 16) begin
      // RW: a run take READY; new window rows (start 500, ZIP 3, 400 points) + 0x5B: READY drops at once and returns
      // with that window on the SAME record (no take, no mark, take_len kept); 0x5B back; release; 0x5B unclaimed: nothing
      defaults; req; wait_ready; check("RW no mark", got_mark); win("RW", 0, 1, 100);
      k = ntake; r = nrel;
      #1 `F_WIN_START = 500; `F_ZIP = 3; `F_WIN_LEN = 400;
      rewin; #1; check("RW 0x3B still 1 after 0x5B", !ready);
      wait_ready; check("RW 0x5B took or marked", ntake == k && !got_mark); chk_len("RW"); win("RW3", 0, 3, 200);
      #1 `F_WIN_START = 10; `F_ZIP = 1; `F_WIN_LEN = 600; rewin; wait_ready; win("RW1", 0, 1, 100);
      check("RW second 0x5B took", ntake == k);
      rel; repeat (3) @(posedge clk); #1; check("RW release", !ready && nrel == r + 1);
      rewin; repeat (20000) @(posedge clk); #1; check("RW 0x5B without a claim acted", !ready && ntake == k);
      $display("INFO RW ok %0d bad %0d", ok, bad);
      // RC: each claim clear term ends the re-window (hold: the take is answered at once). 0x5B in the clock after
      // cmd_arm / cmd_run_hold, and after an arm in the clock before the ack: no READY, no take
      #1 `F_RUN = 0; repeat (10) @(posedge clk);
      for (f = 0; f < 2; f = f + 1) begin
        req; wait_ready; k = ntake;
        @(posedge clk) #1 if (f == 0) cmd[`C_CMD_ARM] = 1; else cmd[`C_CMD_RUN_HOLD] = 1;
        @(posedge clk) #1 cmd[`C_CMD_ARM] = 0; cmd[`C_CMD_RUN_HOLD] = 0; cmd[`C_CMD_REWINDOW] = 1;
        @(posedge clk) #1 cmd[`C_CMD_REWINDOW] = 0;
        repeat (20000) @(posedge clk); #1;
        `CHECK(!ready && ntake == k, ("BAD RC 0x5B right after cmd %0d acted: 0x3B %0d, %0d takes", f, ready, ntake - k))
        rel; repeat (3) @(posedge clk);
      end
      req; @(posedge clk) #1 cmd[`C_CMD_ARM] = 1;
      @(posedge clk) #1 cmd[`C_CMD_ARM] = 0;
      k = ntake; repeat (20000) @(posedge clk); #1; check("RC READY after an arm in the clock before the ack", !ready);
      rewin; repeat (20000) @(posedge clk); #1;
      `CHECK(!ready && ntake == k,
        ("BAD RC 0x5B after an arm in the clock before the ack acted: 0x3B %0d, %0d takes", ready, ntake - k))
      rel; repeat (3) @(posedge clk);
      // RC: 0x5B while a second 0x58 retries on none (run, no trigger events: no newer DONE) does nothing
      #1 `F_RUN = 1; arm_cmd; req; wait_ready; #1 evblk = 1; repeat (8000) @(posedge clk);
      nd = ndone; k = nnone; req; repeat (10) @(posedge clk);
      rewin; repeat (20000) @(posedge clk); #1;
      `CHECK(!ready && nnone != k && ndone == nd,
        ("BAD RC 0x5B during a second 0x58 acted: 0x3B %0d, nones %0d, DONE %0d", ready, nnone - k, ndone - nd))
      #1 evblk = 0; wait_ready; rel; repeat (3) @(posedge clk);
      $display("INFO RC ok %0d bad %0d", ok, bad);
      // RR: a re-window / a release in the ack clock (T2) and in the info_due clock (T3) of a real run take of record B
      // (record A taken before: r_* = A). v 0: re-window in T3 -> the new window of B; v 1: in T2 (no claim yet) ->
      // dropped, the take's window of B; v 2 / 3: release in T3 / T2 -> no READY, one release, a later 0x5B does
      // nothing, a plain take works
      for (v = 0; v < 4; v = v + 1) begin
        defaults; req; wait_ready; win("RRa", 0, 1, 20); rel; repeat (3) @(posedge clk);
        r = nrel; req;
        i = 0; while ((rack && !rnone) !== 1'b1 && i < 600000) begin @(posedge clk) #1; i = i + 1; end   // T2
        `MUST(!(!(rack && !rnone)), ("BAD RR v %0d no take answered with a record", v))
        if (v == 0 || v == 2) @(posedge clk) #1;                   // T3
        `F_WIN_START = 500; `F_ZIP = 3; `F_WIN_LEN = 400;
        if (v < 2) cmd[`C_CMD_REWINDOW] = 1; else cmd[`C_CMD_RELEASE] = 1;
        @(posedge clk) #1 cmd[`C_CMD_REWINDOW] = 0; cmd[`C_CMD_RELEASE] = 0;
        if (v < 2) begin
          wait_ready;
          if (v == 0) win("RR0", 0, 3, 100);
          else begin #1 `F_WIN_START = 10; `F_ZIP = 1; win("RR1", 0, 1, 100); end
          rel; repeat (3) @(posedge clk);
        end else begin
          repeat (3000) @(posedge clk); #1;
          `CHECK(!ready && nrel == r + 1, ("BAD RR v %0d release: 0x3B %0d, %0d releases", v, ready, nrel - r))
          k = ntake; rewin; repeat (3000) @(posedge clk); #1;
          `CHECK(!ready && ntake == k, ("BAD RR v %0d 0x5B after the release acted", v))
          req; wait_ready; win("RRp", 0, 3, 100); rel; repeat (3) @(posedge clk);
        end
        $display("INFO RR v %0d ok %0d bad %0d", v, ok, bad);
      end
    end
    stop_on_bad;
    if (rows & 128) begin
      // LR: hold takes of one DONE record with the stream frozen; window A = 4 outputs (a short LOAD). Command lrc
      // (0 release, 1 re-window, 2 take) is sampled lrk clocks after the first clock of LOAD, together with the rows of
      // window B; lrk runs from 0 until 4 shots in a row found LOAD already left. The command decides the next state in
      // every clock, also in the one that leaves LOAD (dut.dut.prefilled 1; at least one shot per command must hit it):
      // take_ready stays 0, release -> IDLE, no READY, a re-window without the claim does nothing, a new take works;
      // re-window / take -> READY again with window B (no slot take / one slot take). The dut's state and prefilled
      // only place the shot and name the state after it (0 IDLE, 1 TAKE, 4 CALC, 6 LOAD).
      defaults; #1 `F_RUN = 0; repeat (100) @(posedge clk); #1 freeze = 1; repeat (100) @(posedge clk);
      for (lrc = 0; lrc < 3; lrc = lrc + 1) begin
        lrpast = 0; lrin = 0; lrtrans = 0;
        for (lrk = 0; lrpast < 4 && lrk < 400; lrk = lrk + 1) begin
          #1 `F_WIN_START = 10; `F_ZIP = 1; `F_WIN_LEN = 3; req;
          i = 0; while (dut.dut.state !== 3'd6 && i < 4000) begin @(posedge clk) #1; i = i + 1; end
          `MUST(i != 4000, ("BAD LR cmd %0d clock %0d: no LOAD after the take", lrc, lrk))
          repeat (lrk) @(posedge clk); #1;
          if (dut.dut.state !== 3'd6) lrpast = lrpast + 1;
          else begin
            lrpast = 0; lrin = lrin + 1; lrlast = dut.dut.prefilled; if (lrlast) lrtrans = lrtrans + 1;
            k = ntake; r = nrel; `F_WIN_START = 500; `F_ZIP = 3; `F_WIN_LEN = 7;
            if (lrc == 0) cmd[`C_CMD_RELEASE] = 1; else if (lrc == 1) cmd[`C_CMD_REWINDOW] = 1; else cmd[`C_CMD_TAKE] = 1;
            @(posedge clk) #1 cmd[`C_CMD_RELEASE] = 0; cmd[`C_CMD_REWINDOW] = 0; cmd[`C_CMD_TAKE] = 0;
            `MUST(!ready && dut.dut.state == (lrc == 0 ? 3'd0 : lrc == 1 ? 3'd4 : 3'd1),
              ("BAD LR %0s in LOAD clock %0d (LOAD -> READY clock %0d): state %0d take_ready %0d right after it", lrc == 0 ? "release" : lrc == 1 ? "re-window" : "take", lrk, lrlast, dut.dut.state, ready))
            else begin   // (a lost command: the one BAD line above, no follow-up checks)
              ok = ok + 1;
              if (lrc == 0) begin
                lrup = 0; repeat (200) begin @(posedge clk) #1; if ((ready || v1 || v2) !== 1'b0) lrup = lrup + 1; end
                rewin; repeat (200) begin @(posedge clk) #1; if ((ready || v1 || v2) !== 1'b0) lrup = lrup + 1; end
                `CHECK(lrup == 0 && nrel == r + 1 && ntake == k,
                  ("BAD LR release in LOAD clock %0d: take_ready / FIFO valid in %0d clocks, %0d releases, %0d takes", lrk, lrup, nrel - r, ntake - k))
                req;
              end
              wait_ready; repeat (3) @(posedge clk); #1;
              `CHECK(ntake == k + (lrc != 1), ("BAD LR cmd %0d in LOAD clock %0d: %0d slot takes", lrc, lrk, ntake - k))
              chk_len("LR"); win("LR", 0, 3, 8);
            end
          end
          rel; repeat (20) @(posedge clk);
        end
        check("LR no shot in the LOAD -> READY clock", lrtrans != 0); check("LR sweep did not end", lrpast >= 4);
        check("LR LOAD shorter than 4 clocks", lrin >= 4);
        $display("INFO LR cmd %0d: %0d LOAD clocks hit, %0d of them the LOAD -> READY clock, ok %0d bad %0d", lrc, lrin, lrtrans, ok, bad);
      end
    end
    stop_on_bad;
    if (rows & 256) begin
      // AR: cmd_arm / cmd_run_hold end the read-out in every state: take_ready 0 in the next clock, no FIFO word and no
      // slot take after it, a 0x5B after it does nothing, the next take delivers window B. Hold takes of one DONE
      // record, window A = 4 outputs (a short LOAD); shot ark = clocks after the take command (-1 = IDLE, no take), up to
      // the 4th shot in READY (the n-th one after n - 1 FIFO reads). Then RETRYW (run, no trigger events) mid-wait and in its
      // last clock: no READY when the next record is DONE. dut state / retry only place and name the shot (0 IDLE,
      // 1 TAKE, 2 WAITACK, 3 RETRYW, 4 CALC, 5 PLACE, 6 LOAD, 7 READY).
      for (arc = 0; arc < 2; arc = arc + 1) begin
        for (i = 0; i < 8; i = i + 1) arhit[i] = 0;
        artrans = 0; arpast = 0;
        defaults; #1 `F_RUN = 0; repeat (100) @(posedge clk);
        for (ark = -1; arpast < 4 && ark < 400; ark = ark + 1) begin
          #1 `F_WIN_START = 10; `F_ZIP = 1; `F_WIN_LEN = 3;
          if (ark < 0) begin @(posedge clk) #1; end else begin req; repeat (ark) @(posedge clk); #1; end
          if (dut.dut.state === 3'd7) begin arpast = arpast + 1; repeat (arpast - 1) rdfifo(0); end
          `F_WIN_START = 500; `F_ZIP = 3; `F_WIN_LEN = 7;
          ar_shot; k = ntake; ar_quiet(400); rewin; ar_quiet(400); ar_check;
          req; wait_ready; repeat (3) @(posedge clk); #1;
          check("AR next take: not one slot take", ntake == k + 1); chk_len("AR"); win("AR", 0, 3, 8);
          rel; repeat (20) @(posedge clk);
        end
        check("AR sweep did not reach READY", arpast >= 4);
        for (i = 0; i < 2; i = i + 1) begin
          defaults; req; wait_ready; #1 evblk = 1; repeat (8000) @(posedge clk);
          req; lrk = 0;
          while (!(dut.dut.state === 3'd3 && dut.dut.retry == (i ? 0 : 30)) && lrk < 4000) begin @(posedge clk) #1; lrk = lrk + 1; end
          check("AR no RETRYW shot", lrk != 4000);
          ark = lrk; ar_shot; k = ntake; ar_quiet(200); #1 evblk = 0; nd = ndone;
          ar_quiet(20000); check("AR no DONE after the RETRYW shot", ndone != nd); ar_check;
          rel; req; wait_ready; win("ARr", 0, 1, 100); rel; repeat (3) @(posedge clk);
        end
        for (i = 0; i < 8; i = i + 1) check("AR a state without a shot", arhit[i] != 0);
        check("AR no shot in the LOAD -> READY clock", artrans != 0);
        $display("INFO AR cmd %0d: shots per state %0d %0d %0d %0d %0d %0d %0d %0d, LOAD -> READY clock %0d, ok %0d bad %0d", arc, arhit[0],
                 arhit[1], arhit[2], arhit[3], arhit[4], arhit[5], arhit[6], arhit[7], artrans, ok, bad);
      end
    end
    stop_on_bad;
    if (rows & 32) begin
      // Z: segmented memory per fmt and n = 1..4; NORMAL sweep, every segment overfilled (record = the ring), depth = the ring
      for (zq = 0; zq < 3; zq = zq + 1)
        for (zn = 1; zn <= 4; zn = zn + 1) begin
          zc = 1 << zn;
          defaults; set_fmt(zq); #1 `RF_TRIG_SWEEP = 1; `RF_SEG_LOG2 = zn; `RF_POST_LEN = 100;
          `RF_PRE_LEN = zq == 1 ? (65536 >> zn) + 400 : (32768 >> zn) + 200;   // > the ring's elements (SINGLE: samples, 2 per element)
          `F_DEPTH = zq == 1 ? (65536 >> zn) : (32768 >> zn); `F_WIN_START = 0; `F_WIN_LEN = 64;
          // run take mid-sequence (seg_count = 2^n / 2, RUN 1, not held): NEWER_THAN = the newest segment, idx seg_count - 1 = 2^n / 2 - 1
          // (the readout's take is a hold take once the sequence ends held: single_hold, rows Zh)
          arm_cmd; k = 0;
          while (seg_count != zc / 2 && k < 2000000) begin @(posedge clk) #1; k = k + 1; end
          req; wait_ready;
          `CHECK(last_kind == 1 && got_mark && tlog == zn && tidx == zc / 2 - 1,
            ("BAD Zr fmt %0d n %0d run take kind %0d mark %0d log %0d idx %0d", zq, zn, last_kind, got_mark, tlog, tidx))
          win("Zr", zq, 1, 32); rel; k = 0;
          while ((seg_count != zc || stopped !== 1'b1) && k < 2000000) begin @(posedge clk) #1; k = k + 1; end
          check("Z sequence did not end held", seg_count == zc && stopped == 1'b1);
          #1 `F_RUN = 0; zt = 0;
          for (zk = 0; zk < zc; zk = zk + 1) begin
            #1 `F_WIN_START = 0; `F_SEG_SEL = zk; req; wait_ready;
            `CHECK(last_kind == 3 && tlog == zn && tidx == zk,
              ("BAD Zh fmt %0d n %0d seg %0d hold take kind %0d log %0d idx %0d", zq, zn, zk, last_kind, tlog, tidx))
            `CHECK(seg_time == rstime && !(zk == 0 ? rstime != 0 : rstime <= zt),
              ("BAD Zt fmt %0d n %0d seg %0d seg_time %0d recorder %0d previous %0d", zq, zn, zk, seg_time, rstime, zt))
            zt = rstime;
            win("Zh", zq, 1, 16);
            // a record that starts within 32 samples of the ring end has no such window; zcross counts the others
            if (xfits(zq, scap(zq), 64)) begin xwin("Zx", zq, scap(zq), 64); if (`F_WIN_START != 0) zcross = zcross + 1; end
            rel; repeat (3) @(posedge clk);
          end
          if (zn < 4) begin
            #1 `F_SEG_SEL = zc; k = nnone; req; repeat (3000) @(posedge clk); #1;
            check("Z seg_sel = 2^n answered", !ready && nnone != k);
            #1 `F_SEG_SEL = 0; wait_ready; check("Z seg_sel back to 0", tidx == 0); rel; repeat (3) @(posedge clk);
          end
          $display("INFO Z fmt %0d n %0d crossed %0d ok %0d bad %0d", zq, zn, zcross, ok, bad);
        end
      check("Z windows across the ring end", zcross >= 30);
    end
    stop_on_bad;
    if (rows & 64) begin
      // L (NEXT-IMAGE D3b): SINGLE records triggered on pair sample elane, full-depth window (win_start 0, win_len =
      // depth), pre / post as the MCU's centred record (N/2 + 15, N/2 + 17): v 0 / 1 slot record depth 4096 (ring 32768
      // samples) lane 0 / 1; v 2 / 3 deep record depth 0 = 65536 samples = the ring (ring full) lane 0 / 1; v 4 segment 1
      // of n = 2 (ring 16384 samples, hold take: the segment table's lane) depth 4096 lane 1. Checks: the record answers
      // the lane; every window sample = the mirror at the model's position (chkr); the window lies inside the written
      // record (start offset from the record start + depth <= 2 x length: no sample before its start, none after its
      // end); the trigger sample 2 x trig_elem + lane sits at ONE window index: v 1 = v 4 = v 0 = 2017 (MCU
      // Acq::trig_sample 4096 - 2 x (1032 + POST_ADD + 1) = 2016, + 1: NEXT-IMAGE D5), v 3 = v 2 + 1 (ring full: the
      // lane-blind pair-aligned window, the record-end case)
      for (v = 0; v < 5; v = v + 1) begin
        defaults; set_fmt(1); elane = v == 4 ? 1 : v % 2;
        #1 `F_DEPTH = (v == 2 || v == 3) ? 0 : 4096; `F_WIN_START = 0; `F_WIN_LEN = (v == 2 || v == 3) ? 65535 : 4096;
        `RF_PRE_LEN = (v == 2 || v == 3) ? 32783 : 2063; `RF_POST_LEN = (v == 2 || v == 3) ? 32785 : 2065;
        if (v == 4) begin
          `RF_TRIG_SWEEP = 1; `RF_SEG_LOG2 = 2; arm_cmd; k = 0;
          while ((seg_count != 4 || stopped !== 1'b1) && k < 2000000) begin @(posedge clk) #1; k = k + 1; end
          check("L v 4 sequence did not end held", seg_count == 4 && stopped == 1'b1);
          #1 `F_RUN = 0; `F_SEG_SEL = 1;
        end else begin arm_cmd; wait_done(1); end
        req; wait_ready;
        lw = `F_DEPTH == 0 ? 65536 : `F_DEPTH; lr = scap(1);
        `CHECK(tinfo[100] == elane, ("BAD L v %0d record lane %0d exp %0d", v, tinfo[100], elane))
        check("L record geometry (slot / deep / segment 1 of n 2)", !((v == 2 || v == 3) ? !tinfo[83] : (v == 4 ? (tlog != 2 || tidx != 1) : (tinfo[83] || tlog != 0))));
        e0 = first(1, 0);
        lofs = ((e0 - 2 * tinfo[47:32]) % lr + lr) % lr;
        `CHECK(lofs + lw <= 2 * tinfo[64:48],
          ("BAD L v %0d window outside the record: start offset %0d + depth %0d > %0d record samples", v, lofs, lw, 2 * tinfo[64:48]))
        lt[v] = ((2 * tinfo[31:16] + elane - e0) % lr + lr) % lr;
        for (lq = 0; lq < lw; lq = lq + 1)
          for (lc = 0; lc < 2; lc = lc + 1) begin rdq(lc); chkr("L", lc, smp(1, lc, e0, lq), lq); end
        rel; repeat (3) @(posedge clk);
        $display("INFO L v %0d lane %0d trigger index %0d window offset %0d of %0d ok %0d bad %0d", v, elane, lt[v], lofs,
                 2 * tinfo[64:48], ok, bad);
      end
      #1 elane = 0;
      `CHECK(lt[0] == 2017 && lt[1] == lt[0] && lt[4] == lt[0] && lt[3] == lt[2] + 1,
        ("BAD L trigger index: slot lane 0 %0d (exp 2017) lane 1 %0d, segment lane 1 %0d, deep lane 0 %0d lane 1 %0d (exp + 1)", lt[0], lt[1], lt[4], lt[2], lt[3]))
    end
    stop_on_bad;
    if (rows & 512) begin
      // CL: hold takes of one DONE record with the stream frozen and every start at the same turn of the store,
      // so every load of window A takes the same cln clocks (measured twice; also checked at every shot). The command comes cld clocks after the start, together with the
      // rows of window B; the command sampled at cld = cln - 1 meets the step LOAD -> READY, cln and cln + 1 meet READY.
      // CL_SHOTS is fixed so that the number of checks does not depend on cln; it must reach cln + 1. Only the ports
      // of the design are used. Expected, for every cld:
      //   release    take_ready 0 in the next clock and for cln + 100 clocks, one slot release, no slot take; then a plain
      //              take delivers window B
      //   re-window  no second slot take; window B if the take was answered before the command's clock, else the
      //              command is dropped (nothing is claimed yet) and window A comes
      //   take       take_ready 0 in the next clock, one more slot take, window B. This includes a second take between a
      //              take and its answer (the first clocks of the sweep from a take): the later take replaces the
      //              earlier one, whose answer is not used
      defaults; arm_cmd; wait_done(2); #1 `F_RUN = 0; repeat (100) @(posedge clk); #1 freeze = 1; repeat (100) @(posedge clk);
      for (clb = 0; clb < 2; clb = clb + 1) begin
        clc = 0; cld = 0;
        cl_start; cl_wait; cln2 = clt; rel; repeat (20) @(posedge clk);
        cl_start; cl_wait; cln = clt; rel; repeat (20) @(posedge clk);
        `CHECK(cln == cln2 && cln + 2 <= CL_SHOTS,
          ("BAD CL load length: %0d and %0d clocks from start %0d, the sweep has %0d", cln2, cln, clb, CL_SHOTS))
        for (clc = 0; clc < 3; clc = clc + 1) begin
          for (cld = 0; cld < CL_SHOTS; cld = cld + 1) begin
            cl_start; if (cld != 0) begin repeat (cld) @(posedge clk); #1; end
            cl_shot;
            `MUST(clready === (cld >= cln), ("BAD CL load length: take_ready %b at clock %0d, measured %0d", clready, cld, cln))
            `MUST(!ready, ("BAD CL %0s in clock %0d of %0d after start %0d: take_ready %b right after it", clc == 0 ? "release" : clc == 1 ? "re-window" : "take", cld, cln, clb, ready))
            else begin   // (a lost command: the one BAD line above, no follow-up checks)
              ok = ok + 1;
              if (clc == 0) begin
                clup = 0; repeat (cln + 100) begin @(posedge clk) #1; if ((ready || v1 || v2) !== 1'b0) clup = clup + 1; end
                `CHECK(clup == 0 && nrel == r + 1 && ntake == k,
                  ("BAD CL release in clock %0d of %0d after start %0d: take_ready / FIFO valid in %0d clocks, %0d releases, %0d takes", cld, cln, clb, clup, nrel - r, ntake - k))
                req;
              end
              cl_wait;
              if (clc == 1) begin
                `CHECK(ntake == cltakes + 1, ("BAD CL re-window in clock %0d of %0d after start %0d: %0d slot takes", cld, cln, clb, ntake - cltakes))
              end else begin
                `CHECK(ntake == k + 1, ("BAD CL %0s in clock %0d of %0d after start %0d: %0d slot takes after it", clc == 0 ? "release" : "take", cld, cln, clb, ntake - k))
              end
              chk_len("CL");
              if (clc == 1 && !clnew) begin #1 `F_WIN_START = 10; `F_ZIP = 1; `F_WIN_LEN = 32; win("CL", 0, 1, 8); end
              else win("CL", 0, 3, 8);
            end
            rel; repeat (20) @(posedge clk);
          end
          $display("INFO CL start %0d command %0d: load length %0d clocks, ok %0d bad %0d", clb, clc, cln, ok, bad);
        end
      end
      // CL in run mode: only there a take also marks the newest record as seen, so it must be answered with a record that
      // is DONE after it. The take's answer comes at no fixed time, so the second take comes cld clocks after the answer
      // was seen. Window A is short (4 outputs), CL_RUN_SHOTS reaches past its take_ready (clt = shots in a row that found
      // take_ready 1). The load length depends on the store's turn at the answer, so the sweep alone could miss the step
      // LOAD -> READY: one more shot is placed on it by the design's state (as in row LR)
      defaults; clc = 2; clt = 0;
      for (cld = 0; cld <= CL_RUN_SHOTS; cld = cld + 1) begin
        #1 `F_WIN_START = 10; `F_ZIP = 1; `F_WIN_LEN = 3; clacks = nack; req;
        i = 0; while (nack == clacks && i < 600000) begin @(posedge clk) #1; i = i + 1; end
        `MUST(nack != clacks, ("BAD CL run mode: no take answered with a record"))
        if (cld == CL_RUN_SHOTS) begin
          i = 0; while (!(dut.dut.state === 3'd6 && dut.dut.prefilled === 1'b1) && i < 4000) begin @(posedge clk) #1; i = i + 1; end
          `MUST(i != 4000, ("BAD CL run mode: no LOAD -> READY clock"))
        end else if (cld != 0) begin repeat (cld) @(posedge clk); #1; end
        cl_shot;
        if (cld < CL_RUN_SHOTS) clt = clready === 1'b1 ? clt + 1 : 0;
        cl_run_check;
      end
      `CHECK(clt >= 2, ("BAD CL run mode: the sweep ends before take_ready (%0d shots after it)", clt))
      $display("INFO CL run mode: %0d shots after take_ready, ok %0d bad %0d", clt, ok, bad);
    end
    stop_on_bad;
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
endmodule
