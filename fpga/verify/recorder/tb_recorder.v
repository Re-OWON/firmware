// recorder block tb (docs/34 §4): emitted `recorder` + `store` wired as in the top; the tb is the front
// end (rec stream, lanes = hash(idx), random gaps), the trigger (event once per arm rise, idx = element being formed
// 4 clocks earlier) and one reader on port 0 (xy; take kinds 0-3, release, store port rd_xy). PROCESS-CUT D9: the
// readout's takes on the host port run on the joint build (fpga/verify/readout/tb_readout.v); here the host port only
// carries seg_sel (the recorder's one segment-table read port) and rows B4 / R1 (logic only the host port has:
// mark / mark_pending keep_done, the 0x10 host claim drop). Each checked record: info vs the tb's trigger,
// contents element by element through the store read port (READ_LAT counted). One line per failure ("BAD ..."), counts at the end.
// Row letters (P0, A..I, N1, R1, S, SD, V, X) name the test sections below; BAD / INFO lines start with them. Info bits:
// [83] deep, [99:84] short (STOP-DEEP D2: elements missing to the nominal end of a cut deep record; 0 for every record
// chk() checks). SD (STOP-DEEP D4, deep geometry only: deep emit and DEEPRT): a stop request ends the deep record in
// flight as far as written (rows SDa-SDe below). V (interface v3
// status / events, docs/46 §3): done_any = 0 from power-up until the first done, 1 one clock after it, 0 again once the
// G start (depth 3000, scan) empties the DONE slots where it does (one-slot geometry: deep emit or the runtime deep
// change back to slots), else still 1; record_done = one clock per record (= done; count = records done). X (STOPDEEP-FFT16 D4, slots emit
// only): exact-fit slot records (0x1A = the samples one slot holds: DUAL 16384, SINGLE 32768, PEAK 16384) stay slot
// records (rows Xa-Xc). Z (S4-6 D5, segmented memory, slots emit without DEEPRT): 0x1B seg_log2 = n 1..4 in DUAL, SINGLE
// and PEAK (rows Za-Zr below): every segment element by element at byte k x (65536 >> n), the trigger timestamps
// (0x54-0x56, seg_time) = the tb's event spacing in clocks, NEWEST_DONE takes = the newest segment,
// seg_sel >= seg_count = none, a stop at segment 3 keeps seg_count 3, a (re)start only with every slot unclaimed.
// ZA (S4-6 D6): take alignment sweep, the take clock at -2..+2 clocks around FINISH, kinds 0-3, slot and segment layout: one record.
// Zo / ZM / Zm (S4-6-RING D2, D3, D6; task z_seq): Zo = DUAL and PEAK at n = 1, 2, 3 with need + post = cap + 131 elements (every segment
// overfills and wraps, length = the ring), segments taken 0, 1, last, 2 .. last - 1, then 0 and 1 again, each by chk_seg (a segment that
// wrote into a neighbour fails the later checks); ZM = the product geometry at zero margin, S8K SINGLE n = 3 and S16K SINGLE n = 2 (pre N / 2
// + 15, post N / 2 + 17, depth = ring, the whole ring element by element, mirror of tb_readout row ZM); Zm = 0x1B written 3 -> 4 mid-sequence:
// the running sequence keeps the 3-layout (seg_log2 answer 3, 8 segments at byte k x 8192), only the next ARM starts the 4-layout.
`timescale 1ns/1ps
`include "fields.vh"   // settings record fields (fpga/verify/native/mk_fields_vh.py recorder)
module tb_recorder #(parameter SLOTS = 2,    // SLOTS = the emitted Recorder(slots); 1 = deep mode
                     parameter DEEPRT = 0);  // runtime deep mode on the slots emit: depth 32000 (A-F), then 3000 (G)
  localparam GEOM = DEEPRT ? 1 : SLOTS;       // slot geometry of the deep-depth sections
  localparam SB = 65536 / GEOM;               // bytes per slot
  reg clk = 0, rst = 0;
  reg [`SETTINGS_W-1:0] settings = 0; reg [`CMD_W-1:0] cmd = 0;
  reg rvalid_in = 0; reg [16:0] ridx = 0; reg [1:0] fmt = 0; reg gaps = 0;
  reg ev = 0; reg [16:0] eidx = 0;
  reg [1:0] take = 0, rel = 0, mk = 0; reg [3:0] kind = 0;
  reg [1:0] rv = 0; reg [31:0] ra = 0;
  wire [1:0] shold;   // slot single_hold (docs/46 §4 row 0x12-0x15): SINGLE sweep held after its record
  integer sh_bad = 0, sh_seen = 0, rq0 = 0;   // rq0: clocks since 0x2D was last nonzero
  reg sh_q = 0;
  wire arm, swe, swide; wire [15:0] saddr; wire [31:0] sdata; wire [`STATUS_W-1:0] status; wire record_done;
  wire stopped = status[`S_STOPPED_LSB], done_any = status[`S_DONE_ANY_LSB];   // packed read row 0x0E (mk_fields_vh S_*_LSB)
  wire [1:0] ack, none, sl, done, dslot, rdy, rvl; wire [100:0] info0, info1; wire [15:0] dno0, dno1;
  wire [31:0] rd0, rd1;
  reg [3:0] ssel = 0;                              // host port seg_sel (v3 0x53)
  wire [2:0] slog0, slog1; wire [3:0] sidx0, sidx1; wire [39:0] stime0, stime1;
  wire [4:0] seg_count = status[`S_SEG_COUNT_LSB +: 5];   // v3 0x1C
  function [7:0] h(input [16:0] x, input integer l); h = x[7:0] * 8'd7 + l * 61 + x[15:8] + x[16] * 8'd99; endfunction
  wire [31:0] lanes = {h(ridx, 3), h(ridx, 2), h(ridx, 1), h(ridx, 0)};

  recorder dut(.clk(clk), .rst(rst),
    .rec__valid(rvalid_in), .rec__elem({fmt, lanes, ridx}),
    .trig__event(ev), .trig__idx(eidx), .trig__lane(1'b0), .trig__forced(1'b0), .trig__arm(arm),
    .store_wr__we(swe), .store_wr__addr(saddr), .store_wr__data(sdata), .store_wr__wide(swide),
    .slot_xy__take(take[0]), .slot_xy__kind(kind[1:0]), .slot_xy__release(rel[0]), .slot_xy__mark(mk[0]),
    .slot_xy__ack(ack[0]), .slot_xy__none(none[0]), .slot_xy__slot(sl[0]), .slot_xy__info(info0),
    .slot_xy__done(done[0]), .slot_xy__done_slot(dslot[0]), .slot_xy__done_record_no(dno0), .slot_xy__single_hold(shold[0]),
    .slot_xy__seg_sel(4'd0), .slot_xy__seg_log2(slog0), .slot_xy__seg_idx(sidx0), .slot_xy__seg_time(stime0),
    .slot_host__take(take[1]), .slot_host__kind(kind[3:2]), .slot_host__release(rel[1]), .slot_host__mark(mk[1]),
    .slot_host__ack(ack[1]), .slot_host__none(none[1]), .slot_host__slot(sl[1]), .slot_host__info(info1),
    .slot_host__done(done[1]), .slot_host__done_slot(dslot[1]), .slot_host__done_record_no(dno1), .slot_host__single_hold(shold[1]),
    .slot_host__seg_sel(ssel), .slot_host__seg_log2(slog1), .slot_host__seg_idx(sidx1), .slot_host__seg_time(stime1),
    .settings(settings), .cmd(cmd), .status(status), .record_done(record_done));
  // facade model of cmd.record_start (facade.py `self.cmd.record_start.eq(apply_ev)`, apply_ev = rm.APPLY_EVENTS hit:
  // any 0x10 write = cmd_arm, run 0 -> 1, stop release 1 -> 0): one clock per such change of the tb's settings / ARM
  // (the facade raises it one clock before the run / stop row; here in the same clock: the restart and the new run
  // value meet as with the recorder's former run / stop edge terms)
  reg run_m = 0, stop_m = 0;
  always @(posedge clk) begin run_m <= `F_RUN; stop_m <= `F_STOP_REQ; end
  always @* cmd[`C_RECORD_START] = cmd[`C_CMD_ARM] | (`F_RUN & ~run_m) | (stop_m & ~`F_STOP_REQ);
  store sto(.clk(clk), .rst(rst),
    .wr__we(swe), .wr__addr(saddr), .wr__data(sdata), .wr__wide(swide),
    .rd_xy__valid(rv[0]), .rd_xy__addr(ra[15:0]), .rd_xy__ready(rdy[0]), .rd_xy__rvalid(rvl[0]), .rd_xy__rdata(rd0),
    .rd_host__valid(rv[1]), .rd_host__addr(ra[31:16]), .rd_host__ready(rdy[1]), .rd_host__rvalid(rvl[1]), .rd_host__rdata(rd1));
  always #4 clk = ~clk;


  integer ok = 0, bad = 0, T = 0, ndone = 0, nrec = 0, wait_arm = 0, i;
  reg done_seen = 0, done_next = 0; integer rd_bad = 0, n_rd = 0;   // V rows
  reg [16:0] hist [0:3]; reg fired = 0, arm_q = 0, evblk = 0; integer delay = 0, armcnt = 0;   // evblk: no trigger event (rows Hg/Hh)
  reg [16:0] last_ev = 0; reg [16:0] ev_of [0:255]; reg [15:0] last_dno = 0;
  reg [16:0] arm_at = 0, ev_arm = 0; reg [16:0] arm_of [0:255]; integer pa;
  // Z: T of the last event pulse (as the recorder takes it); per finished segment k (seg_count = k + 1 at its done):
  // its record_no and event T
  integer last_evt = 0; reg [15:0] seg_dno [0:15]; integer seg_evt [0:15];
  integer armk_min = 1 << 30;   // INFO: earliest arm over the uncapped records
  integer armk_ng = 1 << 30;    // the same over the no-gap records (A 0-3: constant need_reached lag)

  // ---- front end: rec stream; trigger: one event per arm rise, idx = the element being formed 4 clocks earlier --------
  always @(posedge clk) begin
    T <= T + 1;
    rvalid_in <= gaps ? ($random & 1) : 1;
    if (rvalid_in) ridx <= ridx + 1;
    hist[0] <= rvalid_in ? ridx + 1 : ridx; hist[1] <= hist[0]; hist[2] <= hist[1]; hist[3] <= hist[2];
    // SH: one single_hold on every slot port; without a stop request 0x3E (registered one clock later) = single_hold
    rq0 <= `F_STOP_REQ ? 0 : rq0 + 1; sh_q <= shold[1];
    if (shold[0] !== shold[1] || (rq0 > 4 && stopped !== sh_q)) sh_bad <= sh_bad + 1;
    if (shold[1]) sh_seen <= sh_seen + 1;
    arm_q <= arm; ev <= 0;
    if (arm && !arm_q) begin fired <= 0; armcnt <= 0; delay <= {$random} % 40; arm_at <= ridx; end
    else if (arm) armcnt <= armcnt + 1;
    if (arm && arm_q && !fired && !evblk && armcnt >= delay) begin
      ev <= 1; eidx <= hist[3]; last_ev <= hist[3]; ev_arm <= arm_at; fired <= 1; end
    if (ev) last_evt <= T;
    if (done[0] && seg_count != 0) begin seg_dno[seg_count - 1] <= dno0; seg_evt[seg_count - 1] <= last_evt; end
    // V: done_any / record_done (values before this edge)
    if (!done_seen && done_any) begin bad = bad + 1; $display("BAD V done_any before the first done T %0d", T); end
    if (done_next) begin if (done_any === 1'b1) ok = ok + 1; else begin bad = bad + 1; $display("BAD V done_any not 1 one clock after the first done"); end end
    done_next <= done[0] && !done_seen;
    if (done[0]) done_seen <= 1;
    if (record_done !== done[0]) rd_bad <= rd_bad + 1;
    if (record_done) n_rd <= n_rd + 1;
    if (done[0]) begin
      ndone <= ndone + 1; last_dno <= dno0; ev_of[dno0[7:0]] <= last_ev; arm_of[dno0[7:0]] <= ev_arm;   // the arm of this record's event (deep: the next arm can rise before DONE)
      if (done != 2'b11 || dno1 != dno0) begin bad = bad + 1; $display("BAD done broadcast T %0d", T); end
    end
  end

  // ---- reader helpers --------------------------------------------------------------------------------------------
  reg [100:0] ti; reg tnone, tslot; reg [31:0] rword; reg [2:0] tlog; reg [3:0] tidx;
  task tk(input integer n, input integer k);        // take kind k on port n -> ti / tnone / tslot
    begin
      @(posedge clk) #1; take[n] = 1; kind[2*n +: 2] = k;
      @(posedge clk) #1; take[n] = 0;
      while (!ack[n]) @(posedge clk) #1;
      tnone = none[n]; tslot = sl[n];
      // info / seg_log2 / seg_idx one clock after ack (iface.py SlotPort; recorder.py answer stage ans_*, S4-6 D6)
      @(posedge clk) #1;
      ti = n == 0 ? info0 : info1; tlog = n == 0 ? slog0 : slog1; tidx = n == 0 ? sidx0 : sidx1;
    end
  endtask
  task rl(input integer n); begin @(posedge clk) #1; rel[n] = 1; @(posedge clk) #1; rel[n] = 0; end endtask
  task rd(input integer n, input [15:0] a);         // one store word -> rword; checks READ_LAT = 4
    integer c;
    begin
      rv[n] = 1; ra[16*n +: 16] = a;
      while (!rdy[n]) @(posedge clk) #1;
      @(posedge clk) #1; rv[n] = 0; c = 1;
      while (!rvl[n]) begin @(posedge clk) #1; c = c + 1; end
      rword = n == 0 ? rd0 : rd1;
      if (c != 4) begin bad = bad + 1; $display("BAD read latency %0d", c); end
    end
  endtask
  integer f3t, hc, hc2, since_rel = 0, nack0 = 0;
  integer nwr = 0, wn0, hrec, hlen;   // store writes since power-up (scan rows G / H: the record fills or is frozen)
  always @(posedge clk) if (swe) nwr <= nwr + 1;
  // start gate: no record starts (IDLE -> FILL) in the restart clock nor while a deep change is pending
  reg f1_risk = 0; integer f1_bad = 0, f1_seen = 0;
  always @(posedge clk) begin #1
    if (f1_risk && dut.dut.phase == 2'd1) f1_bad = f1_bad + 1;
    f1_risk = (dut.dut.phase == 2'd0) && (dut.dut.restart_q || dut.dut.deep_changed); f1_seen = f1_seen + f1_risk;
  end
  // row He: 0x3E is 1 only after a 0x2D stop request (8 clocks after a release: the register path)
  always @(posedge clk) begin
    since_rel <= `F_STOP_REQ != 0 ? 0 : since_rel + 1;
    if (`F_STOP_REQ == 0 && since_rel > 8 && stopped && `F_TRIG_SWEEP != 2) nack0 <= nack0 + 1;   // SINGLE hold: S rows
  end
  task wait_done(input integer k); integer d0; begin d0 = ndone; while (ndone < d0 + k) @(posedge clk) #1; end endtask

  // record check: info against the tb trigger, then the last pre+post part element by element + every 61st before it
  task chk(input integer n, input [100:0] inf, input s, input [1:0] efmt);
    integer nb, cap, len, st, tp, post, need, k, p, a, l, sb, lwa; reg [16:0] e, last, x; reg [7:0] got; reg dp;
    begin
      // expected deep bit = the record does not fit one slot (recorder.py deep_next, byte rule): DUAL 0x1A > slot bytes / 2
      // elements, SINGLE > slot bytes samples, PEAK > slot bytes / 2 samples; 0 in the sample domain (SINGLE / PEAK) =
      // 65536 samples; a slots emit only (deep emit: always deep)
      dp = SLOTS == 1 || (`F_PEAK ? (`F_DEPTH > 65536 / SLOTS / 2 || `F_DEPTH == 0) :
                          `F_INTERLEAVE ? (`F_DEPTH > 65536 / SLOTS || `F_DEPTH == 0) : `F_DEPTH > 65536 / SLOTS / 2);
      sb = dp ? 65536 : 65536 / SLOTS; lwa = -1;
      if (inf[83] !== dp) begin bad = bad + 1; $display("BAD rec %0d deep %0d exp %0d", inf[15:0], inf[83], dp); end
      nb = efmt == 2 ? 4 : 2; cap = sb / nb;
      len = inf[64:48]; st = inf[47:32]; tp = inf[31:16]; post = `F_POST_LEN + 7; need = `F_PRE_LEN + 16 + 8;
      if (`F_INTERLEAVE || `F_PEAK) begin post = `F_POST_LEN / 2 + 7; need = `F_PRE_LEN / 2 + 16 + 8; end   // SINGLE / PEAK: 2 samples / element
      e = ev_of[inf[7:0]]; last = e + post;
      if (inf[66:65] != efmt) begin bad = bad + 1; $display("BAD rec %0d fmt %0d exp %0d", inf[15:0], inf[66:65], efmt); end
      if (inf[99:84] != 0) begin bad = bad + 1; $display("BAD rec %0d short %0d exp 0 (complete record)", inf[15:0], inf[99:84]); end
      if (len > cap || len < ((need + post + 1 < cap) ? need + post + 1 : cap)) begin
        bad = bad + 1; $display("BAD rec %0d len %0d (need %0d post %0d cap %0d)", inf[15:0], len, need, post, cap); end
      pa = (e - arm_of[inf[7:0]]) & 17'h1ffff; if (pa >= 65536) pa = pa - 131072;   // signed: the event idx lags 4 clocks
      pa = len - 1 - post - pa;                                                    // record elements before the arm rise
      // pre-trigger (docs/31 §10, recorder.py need_reached): the ring trails the rec stream by the 32-element delay line
      // and the arm may come later, never with fewer than need -> lower bound need + 32 per record
      if (len < cap && pa - need < armk_min) armk_min = pa - need;
      if (len < cap && !gaps && pa - need < armk_ng) armk_ng = pa - need;
      if (len < cap && pa - need < 32) begin bad = bad + 1; $display("BAD rec %0d armed with need + %0d < + 32", inf[15:0], pa - need); end
      if (tp != (st + len - 1 - post) % cap) begin
        bad = bad + 1; $display("BAD rec %0d trig_elem %0d exp %0d", inf[15:0], tp, (st + len - 1 - post) % cap); end
      for (k = 0; k < len; k = k + 1)
        if (k >= len - (need + post + 1) || k % 61 == 0) begin
          p = (st + k) % cap; x = last - (len - 1 - k); a = s * sb + p * nb;
          if ((a & 16'hfffc) != lwa) begin rd(n, a & 16'hfffc); lwa = a & 16'hfffc; end
          for (l = 0; l < nb; l = l + 1) begin
            got = rword[8 * ((a & 3) + l) +: 8];
            if (got !== h(x, l)) begin bad = bad + 1;
              if (bad < 40) $display("BAD rec %0d k %0d pos %0d lane %0d got %h exp %h (idx %0d)", inf[15:0], k, p, l, got, h(x, l), x);
            end else ok = ok + 1;
          end
        end
      nrec = nrec + 1;
    end
  endtask

  // ---- SD rows (STOP-DEEP D1/D4): stop request on a deep record in flight ----------------------------------------------
  // SD_LAG: with no gaps (1 element / clock) the element written in the clock the recorder still sees 0x2D = 0 is the
  // rec idx the tb drove one clock before minus 34 = the 32-element delay line + d_elem + e_elem (recorder.py), i.e.
  // last written idx = sd_ridx - SD_LAG, sd_ridx = ridx right after the 0x2D write's clock edge
  localparam SD_LAG = 34;
  integer sd_t, sd_hno, sd_w, sd_k, sd_sw, sd_post; reg [16:0] sd_ridx, sd_e;
  // 0x2D = 1 now, RUN 0 one clock later (the firmware's order); sd_t = clocks until status [0] (stopped) = 1 (<= 400),
  // sd_w = store writes from the second clock after the write on (none may follow: the stop clock writes nothing,
  // the clock before may still write one element), counted over 2000 clocks; sd_hno = DONE count before
  task sd_stop;
    integer w0;
    begin
      #1 `F_STOP_REQ = 1; sd_ridx = ridx; sd_hno = ndone; sd_t = 0;
      @(posedge clk) #1 `F_RUN = 0; sd_t = 1;
      @(posedge clk) #1 sd_t = 2; w0 = nwr;
      while (stopped !== 1'b1 && sd_t < 400) begin @(posedge clk) #1; sd_t = sd_t + 1; end
      repeat (2000) @(posedge clk); #1;
      sd_w = nwr - w0;
    end
  endtask
  // release: 0x2D = 0 with RUN 1 (as the firmware's resume)
  task sd_release; begin #1 `F_STOP_REQ = 0; `F_RUN = 1; repeat (8) @(posedge clk); end endtask
  // the stop verdict: stopped <= 16 clocks after the 0x2D write, `nd` DONE (1 = the cut record), no store write after
  task sd_verdict(input [8*4-1:0] row, input integer nd);
    begin
      if (sd_t > 16 || stopped !== 1'b1 || ndone != sd_hno + nd || sd_w != 0) begin bad = bad + 1;
        $display("BAD %0s stop: stopped after %0d clocks (<= 16), 0x3E %0d, %0d DONE (want %0d), %0d store writes after the stop",
                 row, sd_t, stopped, ndone - sd_hno, nd, sd_w); end
      else ok = ok + 1;
    end
  endtask
  // cut record check: deep, DUAL, not wrapped (start 0), short = sexp, the last written element (position len - 1) =
  // idx lexp and every checked element k = lexp - (len - 1 - k) (the last 64, the first 4 and every 61st); tpos >= 0:
  // trig_elem = tpos (the trigger element written)
  task chk_cut(input [8*4-1:0] row, input [100:0] inf, input [16:0] lexp, input integer sexp, input integer tpos);
    integer len, st, sh, k, a, l, b0; reg [16:0] x; reg [7:0] got;
    begin
      len = inf[64:48]; st = inf[47:32]; sh = inf[99:84]; b0 = bad;
      if (inf[83] !== 1'b1 || inf[66:65] != 0 || st != 0 || len == 0 || len >= 32768 || sh != sexp) begin bad = bad + 1;
        $display("BAD %0s rec %0d deep %0d fmt %0d start %0d length %0d short %0d (exp deep 1, DUAL, start 0, short %0d)",
                 row, inf[15:0], inf[83], inf[66:65], st, len, sh, sexp); end
      if (tpos >= 0 && inf[31:16] != tpos) begin bad = bad + 1; $display("BAD %0s rec %0d trig_elem %0d exp %0d", row, inf[15:0], inf[31:16], tpos); end
      for (k = 0; k < len && k < 32768; k = k + 1)
        if (k >= len - 64 || k < 4 || k % 61 == 0) begin
          x = lexp - (len - 1 - k); a = k * 2;
          rd(0, a & 16'hfffc);
          for (l = 0; l < 2; l = l + 1) begin
            got = rword[8 * ((a & 3) + l) +: 8];
            if (got !== h(x, l)) begin bad = bad + 1;
              if (bad - b0 < 8) $display("BAD %0s rec %0d k %0d lane %0d got %h exp %h (idx %0d, last %0d)", row, inf[15:0], k, l, got, h(x, l), x, lexp);
            end else ok = ok + 1;
          end
        end
      $display("INFO %0s rec %0d length %0d short %0d last idx %0d", row, inf[15:0], len, sh, lexp);
    end
  endtask

  // ---- Z rows (S4-6 D5): segment k of layout n ------------------------------------------------------------------
  // info (fmt, deep 0, short 0, length within [min(need + post + 1, cap), cap], trig_elem = start + length - 1 - post
  // in the ring), then EVERY element through the store at byte k x (65536 >> n) + position x element bytes (the ring
  // = 65536 >> n bytes); e = the segment's trigger idx (ev_of of its record)
  integer zbad = 0;
  task chk_seg(input [8*4-1:0] row, input integer n, input [100:0] inf, input integer k, input [1:0] efmt);
    integer nb, cap, len, st, tp, post, need, j, p, a, l, sz, b0, lwa; reg [16:0] e, x, last; reg [7:0] got;
    begin
      sz = 65536 >> n; nb = efmt == 2 ? 4 : 2; cap = sz / nb; b0 = bad; lwa = -1;
      len = inf[64:48]; st = inf[47:32]; tp = inf[31:16]; post = `F_POST_LEN + 7; need = `F_PRE_LEN + 16 + 8;
      if (`F_INTERLEAVE || `F_PEAK) begin post = `F_POST_LEN / 2 + 7; need = `F_PRE_LEN / 2 + 16 + 8; end
      e = ev_of[seg_dno[k] & 255]; last = e + post;
      if (inf[83] !== 1'b0 || inf[99:84] != 0 || inf[66:65] != efmt) begin bad = bad + 1;
        $display("BAD %0s n %0d seg %0d deep %0d short %0d fmt %0d (exp 0, 0, %0d)", row, n, k, inf[83], inf[99:84], inf[66:65], efmt); end
      if (len > cap || len < ((need + post + 1 < cap) ? need + post + 1 : cap)) begin bad = bad + 1;
        $display("BAD %0s n %0d seg %0d len %0d (need %0d post %0d cap %0d)", row, n, k, len, need, post, cap); end
      if (tp != (st + len - 1 - post) % cap) begin bad = bad + 1;
        $display("BAD %0s n %0d seg %0d trig_elem %0d exp %0d", row, n, k, tp, (st + len - 1 - post) % cap); end
      for (j = 0; j < len; j = j + 1) begin
        p = (st + j) % cap; x = last - (len - 1 - j); a = k * sz + p * nb;
        if ((a & 16'hfffc) != lwa) begin rd(0, a & 16'hfffc); lwa = a & 16'hfffc; end
        for (l = 0; l < nb; l = l + 1) begin
          got = rword[8 * ((a & 3) + l) +: 8];
          if (got !== h(x, l)) begin bad = bad + 1;
            if (bad - b0 < 6) $display("BAD %0s n %0d seg %0d k %0d pos %0d lane %0d got %h exp %h (idx %0d)", row, n, k, j, p, l, got, h(x, l), x);
          end else ok = ok + 1;
        end
      end
      nrec = nrec + 1;
    end
  endtask
  // timestamp of segment k (seg_sel = k, 0x54-0x56) = event T of k - event T of 0 (k = 0: 0); seg_sel = k with
  // k >= seg_count: 0. seg_sel is the recorder input on the host port bundle (the one table read port, recorder.py
  // seg_sel_q); seg_time and the hold take's sel_* answer are the same for both ports (read here on port 0)
  task chk_ts(input [8*4-1:0] row, input integer n, input integer k, input integer valid);
    integer exp;
    begin
      ssel = k; repeat (4) @(posedge clk); #1;
      exp = valid ? seg_evt[k] - seg_evt[0] : 0;
      if (stime0 !== exp || stime1 !== stime0) begin bad = bad + 1; $display("BAD %0s n %0d seg %0d seg_time %0d (host %0d) exp %0d", row, n, k, stime0, stime1, exp); end
      else ok = ok + 1;
    end
  endtask
  task arm_cmd; begin @(posedge clk) #1 cmd[`C_CMD_ARM] = 1; @(posedge clk) #1 cmd[`C_CMD_ARM] = 0; end endtask
  // wait for a whole sequence of 2^n segments (seg_count, stopped = held)
  task wait_seq(input [8*4-1:0] row, input integer n, input integer cnt);
    integer t;
    begin
      t = 0; while (!(seg_count == cnt && stopped) && t < 3000000) begin @(posedge clk) #1; t = t + 1; end
      if (seg_count != cnt || !stopped) begin bad = bad + 1; $display("BAD %0s n %0d sequence: seg_count %0d stopped %0d (exp %0d, 1)", row, n, seg_count, stopped, cnt); end
      else ok = ok + 1;
    end
  endtask

  // ---- ZA: take alignment sweep (S4-6 D6 two-stage take answer, review 2026-12-14-item1-s4-6-d6-fable.md (a)) ------------
  // Clocks (sampled 1 ns after the edge, T = the clock just begun): t1 = the take clock (take_q 1), t2 = ack / answer
  // clock, t3 = info visible. Cf = the clock with phase FINISH (info_raw / seg_last / seg_count / state change at its end,
  // visible in Cf + 1). The take strobe is set so that t1 = Cf + o, o = -2..+2, from the event -> FINISH lag of the
  // previous record (constant: gaps 0); the sweep checks the t1 it got (tq - za_tfin == o).
  integer za_tev = 0, za_tfin = 0, za_lag = 0, za_len = 0, za_base = 0;
  // Length of a record = za_base + (its event idx - its arm idx): the event comes `delay` = $random % 40 clocks after the
  // arm (no gaps: one element per clock), the arm is a constant lag after the record start (docs/34 section 2: the ring
  // runs from the first kept element after the SKIP drop to `idx + post`). So the length differs per record (spread 0..39
  // elements) and is NOT one constant: za_base = reference length - (event - arm) of the reference record (set at the
  // reference take), the expectation is that of the record the answer must be (rn = its record_no low byte).
  // event - arm of record rn, signed (the 17-bit idx difference wraps; the event idx lags the arm by up to 4 clocks, so a
  // zero-delay record has a small negative difference, as at the pa line of the rec check: s54r expected 287 + 2^17)
  function integer za_dly(input [7:0] rn);
    begin za_dly = (ev_of[rn] - arm_of[rn]) & 17'h1ffff; if (za_dly >= 65536) za_dly = za_dly - 131072; end
  endfunction
  function integer za_elen(input [7:0] rn);
    za_elen = za_base + za_dly(rn);
  endfunction
  reg [1:0] za_ph_q = 0; reg [15:0] za_sno [0:1];      // za_sno[s] = record_no of the last DONE in slot s
  always @(posedge clk) begin #1
    if (ev) za_tev = T;
    if (dut.dut.phase == 2'd2 && za_ph_q != 2'd2) begin za_tfin = T; za_lag = T - za_tev; end
    za_ph_q = dut.dut.phase;
    if (done[0]) za_sno[dslot[0]] = dno0;
  end
  // one take of kind kd on port n at offset o around the FINISH of the record whose event comes next (seg = 0: slot
  // layout; seg = n: segment layout n, record = segment k = seg_count at the event). Expected (segment layout):
  //   kinds 0 / 1 (newest finished segment: ok = seg_any at t1, info_raw[0] + seg_last at t2): o <= -1 -> segment k - 1
  //     (none for k = 0); o = 0 (FINISH in t1) -> segment k (none for k = 0: ok saw seg_any 0); o >= 1 -> segment k
  //   kind 2 (FILLING, live_q / live_idx_q of t1): o <= 0 -> segment k live (record_no = its final one), o >= 1 none
  //   kind 3 (hold, seg_sel = k, sel_ok / sel_info of t1 - 1): o <= 1 none (seg_count not yet k + 1), o = 2 -> segment k
  // Slot layout: kind 2 o <= 0 live record, o >= 1 none; kind 0 / 3 always one DONE record (the previous one stays DONE
  // beside the filling one); kind 1 any (none allowed); every answer: info record_no = the record in slot p.slot.
  task za_take(input integer n, input integer kd, input integer o, input integer seg);
    integer te, k, tgt, nd0, tq, en, ei, bd, lenok; reg [15:0] rno;
    begin
      while (!ev) @(posedge clk) #1;
      te = T; k = seg_count; nd0 = ndone; tgt = te + za_lag + o;
      if (seg != 0 && kd == 3) ssel = k;
      while (T < tgt - 1) @(posedge clk) #1;
      take[n] = 1; kind[2*n +: 2] = kd;
      @(posedge clk) #1; take[n] = 0; tq = T;
      while (!ack[n]) @(posedge clk) #1;
      tnone = none[n]; tslot = sl[n];
      @(posedge clk) #1;
      ti = n == 0 ? info0 : info1; tlog = n == 0 ? slog0 : slog1; tidx = n == 0 ? sidx0 : sidx1;
      while (ndone == nd0) @(posedge clk) #1;
      @(posedge clk) #1;
      bd = 0; en = 0; ei = k;
      if (seg != 0) begin
        if (kd < 2) begin en = o <= 0 ? k == 0 : 0; ei = o < 0 ? k - 1 : k; end
        else if (kd == 2) en = o >= 1;
        else en = o < 2;
      end else begin
        if (kd == 2) en = o >= 1;
      end
      if (tq - za_tfin != o) begin bd = 1; $display("BAD ZA calibration kind %0d o %0d: take clock - FINISH = %0d", kd, o, tq - za_tfin); end
      else if (seg == 0 && kd == 1 && tnone) ;      // slot NEWER_THAN: none is allowed
      else if (tnone != en) begin bd = 1; $display("BAD ZA seg %0d kind %0d o %0d k %0d: none %0d (exp %0d)", seg, kd, o, k, tnone, en); end
      else if (!tnone) begin
        rno = seg != 0 ? seg_dno[ei] : za_sno[tslot];
        lenok = (kd == 2 && o < 0) ? ti[64:48] <= za_elen(rno[7:0]) : ti[64:48] == za_elen(rno[7:0]);
        if (seg != 0) begin
          if (tlog != seg || tidx != ei || !lenok || ti[15:0] != (kd == 3 ? ei : seg_dno[ei])) begin bd = 1;
            $display("BAD ZA seg kind %0d o %0d k %0d: seg_log2 %0d seg_idx %0d (exp %0d) record_no %0d (exp %0d) length %0d (exp %0d)",
                     kd, o, k, tlog, tidx, ei, ti[15:0], kd == 3 ? ei : seg_dno[ei], ti[64:48], za_elen(rno[7:0])); end
        end else begin
          if (tlog != 0 || !lenok || ti[15:0] != za_sno[tslot]) begin bd = 1;
            $display("BAD ZA slot kind %0d o %0d: seg_log2 %0d slot %0d record_no %0d (slot holds %0d) length %0d (exp %0d)",
                     kd, o, tlog, tslot, ti[15:0], za_sno[tslot], ti[64:48], za_elen(rno[7:0])); end
        end
      end
      if (bd) bad = bad + 1; else ok = ok + 1;
      rl(n);
    end
  endtask
  // a hold take with seg_sel written in the take's own strobe clock (seg_sel_q changes in t1): the answer is the selection
  // of t1 - 1 as one record (sel_hold keeps sel_ok / sel_idx / sel_info together), not the new one
  task za_flip(input integer from, input integer to, input integer lg);
    begin
      ssel = from; repeat (6) @(posedge clk); #1;
      take[0] = 1; kind[1:0] = 3; ssel = to;
      @(posedge clk) #1; take[0] = 0;
      while (!ack[0]) @(posedge clk) #1;
      tnone = none[0]; @(posedge clk) #1; ti = info0; tlog = slog0; tidx = sidx0;
      if (tnone || tlog != lg || tidx != from || ti[15:0] != from || ti[64:48] != za_elen(seg_dno[from])) begin bad = bad + 1;
        $display("BAD ZA flip seg_sel %0d -> %0d in the take clock: none %0d seg_log2 %0d seg_idx %0d record_no %0d length %0d", from, to, tnone, tlog, tidx, ti[15:0], ti[64:48]); end
      else ok = ok + 1;
      rl(0);
    end
  endtask

  // z_seq (rows Zo / ZM, S4-6-RING D2 / D3): one whole sequence of 2^n segments in format q (0 DUAL, 1 SINGLE, 2 PEAK) with
  // pre / post (0x15 / 0x17 samples) and 0x1A depth; every segment taken by seg_sel (hold take) in the order 0, 1, last, then
  // 2 .. last - 1 and checked by chk_seg (info, then every element at byte k x (65536 >> n)); the record must be seg_log2 n,
  // seg_idx k, timestamp = event spacing. ovf = 1: the row must overfill (need + post > cap) -> every record is the whole ring
  // (length = cap) and its start wrapped, so a segment that wrote into a neighbour (ring wrap, base) fails in the later checks
  // of the other segments; the first segments are re-checked at the end (segment 0 and 1 after all the others)
  task z_seq(input [8*4-1:0] row, input integer q, input integer n, input integer pre, input integer post, input integer dep, input integer ovf);
    integer cnt, o, k, cap;
    begin
      cnt = 1 << n; cap = ((65536 >> n) / (q == 2 ? 4 : 2));
      #1 fmt = q; `F_INTERLEAVE = q == 1; `F_PEAK = q == 2; `F_SEG_LOG2 = n; gaps = n & 1;
      `F_PRE_LEN = pre; `F_POST_LEN = post; `F_DEPTH = dep;
      arm_cmd; repeat (50) @(posedge clk); #1;                                      // the restart clears seg_count (the previous sequence's count must not satisfy wait_seq)
      wait_seq(row, n, cnt);
      for (o = 0; o < cnt + 2; o = o + 1) begin
        if (o >= cnt) k = o - cnt;                                                    // the re-check: 0, 1
        else k = o == 0 ? 0 : o == 1 ? 1 : o == 2 ? cnt - 1 : o - 1;                 // 0, 1, last, 2 .. last - 1
        chk_ts(row, n, k, 1);
        tk(0, 3);
        if (tnone || tlog != n || tidx != k) begin bad = bad + 1;
          $display("BAD %0s fmt %0d n %0d hold take seg_sel %0d: none %0d seg_log2 %0d seg_idx %0d", row, q, n, k, tnone, tlog, tidx); end
        else begin
          if (ovf && (ti[64:48] != cap || ti[83] !== 1'b0)) begin bad = bad + 1;
            $display("BAD %0s fmt %0d n %0d seg %0d not an overfilled ring: length %0d exp %0d", row, q, n, k, ti[64:48], cap); end
          chk_seg(row, n, ti, k, q);
        end
        rl(0);
      end
      $display("INFO %0s fmt %0d n %0d: %0d segments of %0d elements, pre %0d post %0d depth %0d, ok %0d bad %0d", row, q, n, cnt, cap, pre, post, dep, ok, bad);
    end
  endtask

  integer r, hs, hno, r1ok; reg [100:0] hinfo; reg [16:0] cidx; integer gd, gdn;
  // row groups (+rows=<hex>, default all; local short runs one group at a time): 1 = P0 .. X (the slot / deep rows and
  // the end checks that need them: pre-trigger arm point, single_hold), 2 = Za .. Zz (segments), 4 = ZA (take alignment)
  integer rows;
  integer zq, zn, zk, zc, zt, zw, zs;
  integer xq, xn, xe, xno, xprev;   // X rows: fmt, 0x1A samples, slot elements, held record_no, DONE before the stop
  initial begin
    if (!$value$plusargs("rows=%h", rows)) rows = 'hffff;
    for (i = 0; i < 4; i = i + 1) hist[i] = 0;
    if (rows & 1) begin   // ---- group 1: P0 .. X (not re-indented)
    // P0: power-up (settings 0 = facade shadows, 0x03 = 0 = hold), no command: no record starts (stock reads 0xE8 = 0
    // at its 18.3 ms boot read)
    repeat (40000) @(posedge clk); #1;
    if (ndone != 0) begin bad = bad + 1; $display("BAD P0 power-up: %0d records", ndone); end else ok = ok + 1;
    `F_RUN = 1; `F_PRE_LEN = 100; `F_POST_LEN = 200; `F_DEPTH = DEEPRT ? 32000 : 4000;
    repeat (20) @(posedge clk); #1 cmd[`C_CMD_ARM] = 1; @(posedge clk) #1 cmd[`C_CMD_ARM] = 0;
    // A0: DONE_ELSE_FILLING before the first done = the FILLING record with a moving live write_pos
    repeat (60) @(posedge clk); tk(0, 3); hno = ti[82:67];
    repeat (50) @(posedge clk); rl(0); tk(0, 3);
    if (ndone == 0 && (tnone || ti[82:67] == hno)) begin bad = bad + 1; $display("BAD A0 DONE_ELSE_FILLING none %0d wpos %0d", tnone, ti[82:67]); end
    else ok = ok + 1;
    rl(0);
    // A: DUAL, no gaps then gaps: the xy reader takes the newest at each done and checks it
    for (r = 0; r < 8; r = r + 1) begin
      if (r == 4) gaps = 1;
      wait_done(1); tk(0, 0);
      if (tnone || ti[15:0] != last_dno) begin bad = bad + 1; $display("BAD A take none %0d no %0d exp %0d", tnone, ti[15:0], last_dno); end
      else chk(0, ti, tslot, 0);
      rl(0);
    end
    $display("INFO A done: records %0d ok %0d bad %0d", nrec, ok, bad);
    // B: a reader holds a record while 3 more complete (each DONE in another slot); the held one stays intact.
    // (PROCESS-CUT D9: NEWER_THAN after a release and B2 (a mark, then NEWER_THAN waits for a DONE after it) are the
    // readout's run take: tb_readout RC (a second 0x58 with no events: nones, no READY, the record after the events
    // resume) and E3; B3 (the release of a live take) deleted: every run take marks first (tb_readout A / E3 got_mark),
    // the mark sets the newest DONE released)
    if (GEOM == 1) wait_done(1);                     // deep: the only slot is DONE just GRACE clocks after done
    tk(0, 0); hinfo = ti; hs = tslot; hno = ti[15:0];
    if (tnone) begin bad = bad + 1; $display("BAD B take none"); end
    if (GEOM > 1)
      for (r = 0; r < 3; r = r + 1) begin
        while (!done[0]) @(posedge clk) #1;
        if (dslot[0] == hs) begin bad = bad + 1; $display("BAD B record %0d DONE in the held slot", dno0); end else ok = ok + 1;
        @(posedge clk) #1;
      end
    else begin                                        // deep mode: the held only slot is never started into
      r = ndone; repeat (40000) @(posedge clk); #1;   // #1: no store request in the edge timestep (double accept)
      if (ndone != r || arm) begin bad = bad + 1; $display("BAD B deep: %0d records while held, arm %0d", ndone - r, arm); end
      else ok = ok + 1;
    end
    chk(0, hinfo, hs, 0);
    rl(0);
    // B4 (host port, kept by PROCESS-CUT D9: mark_pending / keep_done, no joint tb_readout row bounds the latency): a
    // mark, then NEWER_THAN retried every 64 clocks (readout RETRY) without a release: the take gets the first
    // record DONE after the mark, <= one record time + RETRY after the mark (deep: the only slot must stay takeable
    // after DONE until the take comes, else spaced retries miss it by chance)
    wait_done(1); r = T; wait_done(1); gd = T - r;     // gd = one record time (clocks)
    repeat (gd / 3) @(posedge clk); #1;               // mark in the middle of a record
    hno = last_dno; r1ok = T; mk[1] = 1; @(posedge clk) #1; mk[1] = 0; repeat (2) @(posedge clk); #1;
    tk(1, 1);
    while (tnone && T - r1ok < 4 * gd + 256) begin repeat (64) @(posedge clk); #1; tk(1, 1); end
    if (tnone || T - r1ok > gd + 64 + 16 || ti[15:0] != hno[15:0] + 16'd1) begin
      bad = bad + 1; $display("BAD B4 mark take none %0d after %0d clocks (record %0d) got %0d exp %0d", tnone, T - r1ok, gd, ti[15:0], hno + 1);
    end else ok = ok + 1;
    rl(1);
    // C: roll take (FILLING) gives a live write_pos that moves
    // past the record start's SKIP drop first (a fresh record has length / write_pos 0 for 50 clocks)
    tk(0, 2); r = 0;
    while (!tnone && ti[82:67] == 0 && r < 40) begin rl(0); repeat (10) @(posedge clk); tk(0, 2); r = r + 1; end
    hno = ti[82:67];
    repeat (50) @(posedge clk); rl(0); tk(0, 2);
    if (tnone || ti[82:67] == hno) begin bad = bad + 1; $display("BAD C FILLING take none %0d wpos %0d", tnone, ti[82:67]); end else ok = ok + 1;
    rl(0);
    // C2: DONE_ELSE_FILLING with DONE records = the NEWEST_DONE record (same record_no)
    // (records done between the two takes count; deep: the release restarts the only slot -> no DONE -> the FILLING record + 1)
    hs = ndone; tk(0, 0); hno = ti[15:0]; rl(0); tk(0, 3);
    if (tnone || ti[15:0] < hno || ti[15:0] - hno > ndone - hs + (GEOM == 1)) begin bad = bad + 1; $display("BAD C2 DONE_ELSE_FILLING none %0d rec %0d exp %0d", tnone, ti[15:0], hno); end
    else ok = ok + 1;
    rl(0);
    // E: PEAK (fmt change + 0x2B change -> new record), pre beyond the ring -> full-ring records
    #1 fmt = 2; `F_PEAK = 1; `F_PRE_LEN = SB / 2 + 1616;           // halved: beyond the PEAK ring (2 slots: 9000)
    for (r = 0; r < 3; r = r + 1) begin
      wait_done(1); tk(0, 0); chk(0, ti, tslot, 2);
      if (ti[64:48] != SB / 4) begin bad = bad + 1; $display("BAD E len %0d exp %0d", ti[64:48], SB / 4); end
      rl(0);
    end
    #1 fmt = 0; `F_PEAK = 0; `F_PRE_LEN = 300; `F_POST_LEN = 1000;
    wait_done(1); tk(0, 0); chk(0, ti, tslot, 0); rl(0);
    $display("INFO E done: records %0d ok %0d bad %0d", nrec, ok, bad);
    // F: hold (0x03 = 1): no record ends; run again: records resume
    #1 `F_RUN = 0; repeat (5) @(posedge clk); hno = ndone;
    repeat (40000) @(posedge clk);
    if (ndone != hno || arm) begin bad = bad + 1; $display("BAD F hold: %0d records, arm %0d", ndone - hno, arm); end else ok = ok + 1;
    // F2: 0x10 in hold starts no record (stock starts one record per 0x10 in hold; not kept)
    hno = ndone; #1 cmd[`C_CMD_ARM] = 1; @(posedge clk) #1 cmd[`C_CMD_ARM] = 0;
    repeat (40000) @(posedge clk);
    if (ndone != hno || arm) begin bad = bad + 1; $display("BAD F2 hold: 0x10 started %0d records, arm %0d", ndone - hno, arm); end else ok = ok + 1;
    tk(0, 2);                                        // R2b: FILLING while IDLE (hold, record done) -> none
    if (!tnone) begin bad = bad + 1; $display("BAD R2 FILLING ok while IDLE"); end else ok = ok + 1;
    rl(0);
    // HLD: the hold windows above (F, F2, R2b) start no record and run no FILL clock. A start in hold (damage: the start
    // rule without run) runs a start / abandon loop with a 2-clock period, so a FILLING take answers ok only in the FILL
    // clock: the take is repeated at 4 start offsets (both parities of the loop whatever the alignment of the take to the
    // loop), and the DONE record the hold keeps must still answer (a start frees the slot it picks: alignment-independent)
    for (r = 0; r < 4; r = r + 1) begin
      repeat (r) @(posedge clk); tk(0, 2); rl(0);
      if (!tnone) begin bad = bad + 1; $display("BAD HLD FILLING ok in hold, take offset %0d", r); end else ok = ok + 1;
    end
    tk(0, 0); rl(0);
    if (tnone) begin bad = bad + 1; $display("BAD HLD the DONE record is gone after the hold"); end else ok = ok + 1;
    #1 `F_RUN = 1; wait_done(1); tk(0, 0); chk(0, ti, tslot, 0); rl(0);
    // G: scan (scan = 1, applied at the next start = cmd_arm): never armed; stopped (status [0], packed status bit 0) = 0
    // while filling and after depth elements (no stop request; as stock); the record fills (store writes)
    #1 `F_SCAN = 1; `F_DEPTH = 3000; cmd[`C_CMD_ARM] = 1; @(posedge clk) #1 cmd[`C_CMD_ARM] = 0; hno = ndone; wn0 = nwr;
    repeat (2000) @(posedge clk);
    if (done_any !== (GEOM == 1 ? 1'b0 : 1'b1)) begin bad = bad + 1; $display("BAD V done_any %0d after the G start (exp %0d)", done_any, GEOM == 1 ? 0 : 1); end
    else ok = ok + 1;
    if (stopped != 0 || nwr == wn0) begin
      bad = bad + 1; $display("BAD G scan state %0d, %0d store writes", stopped, nwr - wn0); end else ok = ok + 1;
    // G2: cmd_arm while the run-mode roll record fills restarts it (a new record: not the same record grown; stock keeps
    // the roll record on a 0x10; not kept)
    tk(0, 2); hno = ti[15:0]; hs = ti[64:48]; rl(0);
    #1 cmd[`C_CMD_ARM] = 1; @(posedge clk) #1 cmd[`C_CMD_ARM] = 0; repeat (20) @(posedge clk);
    tk(0, 2); rl(0);
    if (tnone || (ti[15:0] == hno && ti[64:48] > hs)) begin bad = bad + 1;
      $display("BAD G2 roll 0x10 kept the record: none %0d rec %0d/%0d length %0d/%0d", tnone, ti[15:0], hno, ti[64:48], hs); end else ok = ok + 1;
    repeat (60000) @(posedge clk);
    if (stopped != 0 || ndone != hno || arm) begin
      bad = bad + 1; $display("BAD G state %0d done %0d arm %0d", stopped, ndone - hno, arm);
    end else ok = ok + 1;
    // H: stop_req = 1 stop request, stopped (status [0]) = acknowledge. a: scan record stopped mid-fill -> stopped 1,
    // no store write any more (the record frozen); b: release -> stopped 0, the scan record restarts (a new record, not
    // the frozen one grown); c: run, normal -> halted: stopped 1, no DONE, no arm, the last record readable; d: release
    // -> records again; e: monitor above
    #1 cmd[`C_CMD_ARM] = 1; @(posedge clk) #1 cmd[`C_CMD_ARM] = 0; wn0 = nwr;
    repeat (1500) @(posedge clk); tk(0, 2); hrec = ti[15:0]; hlen = ti[64:48]; rl(0);
    #1 `F_STOP_REQ = 1; repeat (100) @(posedge clk); hc = nwr;
    repeat (5000) @(posedge clk);
    if (stopped != 1 || nwr != hc || hc == wn0 || hlen == 0) begin
      bad = bad + 1; $display("BAD Ha scan stop: stopped %0d, %0d store writes before / %0d after the stop, length %0d",
                              stopped, hc - wn0, nwr - hc, hlen); end else ok = ok + 1;
    #1 `F_STOP_REQ = 0; repeat (8) @(posedge clk);
    if (stopped != 0) begin
      bad = bad + 1; $display("BAD Hb release: stopped %0d", stopped); end else ok = ok + 1;
    repeat (100) @(posedge clk); tk(0, 2); rl(0);
    if (tnone || (ti[15:0] == hrec && ti[64:48] >= hlen)) begin bad = bad + 1;
      $display("BAD Hb release kept the frozen record: none %0d rec %0d/%0d length %0d/%0d", tnone, ti[15:0], hrec, ti[64:48], hlen); end else ok = ok + 1;
    repeat (1400) @(posedge clk);
    if (nwr == hc) begin bad = bad + 1; $display("BAD Hb scan record did not restart (no store write)"); end else ok = ok + 1;
    #1 `F_SCAN = 0; cmd[`C_CMD_ARM] = 1; @(posedge clk) #1 cmd[`C_CMD_ARM] = 0; wait_done(1);
    #1 `F_STOP_REQ = 1; f3t = 0; while (stopped != 1 && f3t < 400000) begin @(posedge clk) #1; f3t = f3t + 1; end
    hno = ndone; f3t = 0; while (ndone == hno && !arm && f3t < 400000) begin @(posedge clk) #1; f3t = f3t + 1; end
    if (stopped != 1 || ndone != hno || arm) begin
      bad = bad + 1; $display("BAD Hc stopped: 0x3E %0d, %0d DONE, arm %0d", stopped, ndone - hno, arm); end else ok = ok + 1;
    tk(0, 0); chk(0, ti, tslot, 0); rl(0);
    #1 `F_STOP_REQ = 0; repeat (8) @(posedge clk);
    if (stopped != 0) begin bad = bad + 1; $display("BAD Hd release: 0x3E %0d", stopped); end else ok = ok + 1;
    wait_done(1); tk(0, 0); chk(0, ti, tslot, 0); rl(0);
    if (nack0 != 0) begin bad = bad + 1; $display("BAD He 0x3E = 1 without 0x2D for %0d clocks", nack0); end else ok = ok + 1;
    // Hf-Hh: the firmware stops with 0x2D = 1 THEN RUN 0 (hold); a one-slot hold must not lose the record. f: AUTO,
    // stop after the trigger -> the record finishes (one DONE), 0x3E 1, a hold take reads it; g: NORMAL, no trigger ->
    // abandoned, 0x3E 1, no DONE; h: AUTO, no trigger yet -> not abandoned (0x3E 0, AUTO ends by itself), the trigger
    // comes -> one DONE, 0x3E 1, takeable. Release: 0x2D = 0 with RUN 1. Runs in every SLOTS / DEEPRT variant. Deep
    // geometry here (SLOTS = 1; DEEPRT runs H at depth 3000 = slots): STOP-DEEP D1, g and h end the untriggered record
    // at the stop as DONE (one DONE, 0x3E 1); f is that cut too (still one DONE).
    wait_done(1); while (!ev) @(posedge clk) #1;
    repeat (3) @(posedge clk); #1 `F_STOP_REQ = 1; @(posedge clk) #1 `F_RUN = 0; hno = ndone;
    f3t = 0; while (stopped != 1 && f3t < 400000) begin @(posedge clk) #1; f3t = f3t + 1; end
    repeat (100) @(posedge clk); #1;
    if (stopped != 1 || ndone != hno + 1) begin
      bad = bad + 1; $display("BAD Hf stop after trigger: 0x3E %0d, %0d DONE (want 1)", stopped, ndone - hno); end
    else begin tk(0, 0); if (tnone) begin bad = bad + 1; $display("BAD Hf hold take none"); end else ok = ok + 1; rl(0); end
    #1 `F_STOP_REQ = 0; `F_RUN = 1; repeat (8) @(posedge clk);
    #1 `F_TRIG_SWEEP = 1; wait_done(1); #1 evblk = 1; while (!arm) @(posedge clk) #1;
    repeat (200) @(posedge clk); #1 `F_STOP_REQ = 1; @(posedge clk) #1 `F_RUN = 0; hno = ndone;
    repeat (2000) @(posedge clk); #1;
    if (stopped != 1 || ndone != hno + (SLOTS == 1)) begin
      bad = bad + 1; $display("BAD Hg normal untriggered stop: 0x3E %0d, %0d DONE (want %0d)", stopped, ndone - hno, SLOTS == 1); end else ok = ok + 1;
    #1 `F_STOP_REQ = 0; `F_RUN = 1; `F_TRIG_SWEEP = 0; evblk = 0; repeat (8) @(posedge clk);
    wait_done(1); #1 evblk = 1; while (!arm) @(posedge clk) #1;
    repeat (200) @(posedge clk); #1 `F_STOP_REQ = 1; @(posedge clk) #1 `F_RUN = 0; hno = ndone;
    repeat (2000) @(posedge clk); #1;
    if (stopped != (SLOTS == 1) || ndone != hno + (SLOTS == 1)) begin
      bad = bad + 1; $display("BAD Hh auto untriggered: 0x3E %0d, %0d DONE (want %0s)", stopped, ndone - hno, SLOTS == 1 ? "cut: 1" : "open"); end else ok = ok + 1;
    #1 evblk = 0; f3t = 0; while (stopped != 1 && f3t < 400000) begin @(posedge clk) #1; f3t = f3t + 1; end
    repeat (100) @(posedge clk); #1;
    if (stopped != 1 || ndone != hno + 1) begin
      bad = bad + 1; $display("BAD Hh auto end: 0x3E %0d, %0d DONE (want 1)", stopped, ndone - hno); end
    else begin tk(0, 0); if (tnone) begin bad = bad + 1; $display("BAD Hh hold take none"); end else ok = ok + 1; rl(0); end
    #1 `F_STOP_REQ = 0; `F_RUN = 1; repeat (8) @(posedge clk);
    // I: SINGLE (0x14 = 2, stream fmt 1): 0x15/0x17 count samples -> pre/post elements = value / 2 (odd values
    // floor); the trigger element sits 0x17 / 2 + 7 before the record end
    #1 fmt = 1; `F_INTERLEAVE = 1; `F_PRE_LEN = 601; `F_POST_LEN = 2001;
    for (r = 0; r < 2; r = r + 1) begin wait_done(1); tk(0, 0); chk(0, ti, tslot, 1); rl(0); end
    // I2: PEAK + SINGLE (0x2B = 1, 0x14 = 2, stream fmt 2): 0x15/0x17 halved as plain SINGLE (row E: dual PEAK)
    #1 fmt = 2; `F_PEAK = 1;
    for (r = 0; r < 2; r = r + 1) begin wait_done(1); tk(0, 0); chk(0, ti, tslot, 2); rl(0); end
    #1 fmt = 0; `F_INTERLEAVE = 0; `F_PEAK = 0;
    // (R1 / R2a at the end: earlier rows keep their record timing; the pre-trigger W damage catch depends on it)
    // R1 (host port, kept by PROCESS-CUT D9: host_drop at 0x10, no joint tb_readout row checks the recorder side):
    // run; host takes + releases the newest DONE, then 0x10 (the firmware's export epilogue after every run-mode
    // DEPMem?): NEWER_THAN none until a new DONE; FILLING ok = the restarted record (start 0, length = count > 0);
    // that record still reaches DONE while claimed; the next 0x10 drops the claim and restarts (deep: the only slot)
    r1ok = 0;
    for (i = 0; i < 3 && r1ok == 0; i = i + 1) begin
      wait_done(1); tk(1, 1); rl(1); hs = ndone;
      #1 cmd[`C_CMD_ARM] = 1; @(posedge clk) #1 cmd[`C_CMD_ARM] = 0; repeat (10) @(posedge clk); #1;
      if (ndone == hs) r1ok = 1;                           // no DONE slipped in between the release and the 0x10
    end
    if (r1ok == 0) begin bad = bad + 1; $display("BAD R1 setup: a DONE between release and 0x10 three times"); end
    tk(1, 1);
    if (!tnone) begin bad = bad + 1; $display("BAD R1 NEWER_THAN after 0x10 gave record %0d before a new DONE", ti[15:0]); end else ok = ok + 1;
    repeat (300) @(posedge clk);                     // elements of the restarted record written (length > 0)
    tk(1, 2); hno = tslot;
    if (tnone || ti[47:32] != 0 || ti[64:48] == 0) begin bad = bad + 1; $display("BAD R1 FILLING after 0x10 none %0d start %0d length %0d", tnone, ti[47:32], ti[64:48]); end else ok = ok + 1;
    while (!done[1]) @(posedge clk) #1;
    if (dslot[1] != hno) begin bad = bad + 1; $display("BAD R1 claimed FILLING record done in slot %0d exp %0d", dslot[1], hno); end else ok = ok + 1;
    repeat (200) @(posedge clk); #1 cmd[`C_CMD_ARM] = 1; @(posedge clk) #1 cmd[`C_CMD_ARM] = 0; repeat (300) @(posedge clk);
    tk(1, 2);
    if (tnone || ti[47:32] != 0 || ti[64:48] == 0) begin bad = bad + 1; $display("BAD R1 FILLING after the 2nd 0x10 none %0d start %0d length %0d (claim not dropped?)", tnone, ti[47:32], ti[64:48]); end else ok = ok + 1;
    rl(1);
    // R2a: FILLING during GRACE (the clocks after a DONE) -> none
    while (!done[0]) @(posedge clk) #1;
    tk(0, 2);
    if (!tnone) begin bad = bad + 1; $display("BAD R2 FILLING ok during GRACE"); end else ok = ok + 1;
    rl(0);
    // S: run, SINGLE sweep (0x31 W[13:12] = 2): a record finished in SINGLE holds = 0x3E 1, no
    // record starts (no DONE, no arm); 0x10 releases it (0x3E 0, records again); NORMAL again: no hold. (S3, the held
    // record taken, PROCESS-CUT D9: tb_readout SH, the readout's hold take of the held SINGLE sweep, window data)
    #1 `F_TRIG_SWEEP = 2; wait_done(1); hno = ndone; repeat (4) @(posedge clk); #1;
    if (stopped != 1) begin bad = bad + 1; $display("BAD S1 SINGLE record done: 0x3E %0d", stopped); end else ok = ok + 1;
    f3t = 0; while (ndone == hno && !arm && f3t < 400000) begin @(posedge clk) #1; f3t = f3t + 1; end
    if (stopped != 1 || ndone != hno || arm) begin
      bad = bad + 1; $display("BAD S2 SINGLE hold: 0x3E %0d, %0d DONE, arm %0d", stopped, ndone - hno, arm); end else ok = ok + 1;
    #1 cmd[`C_CMD_ARM] = 1; @(posedge clk) #1 cmd[`C_CMD_ARM] = 0; repeat (4) @(posedge clk); #1;
    if (stopped != 0) begin bad = bad + 1; $display("BAD S4 0x10 release: 0x3E %0d", stopped); end else ok = ok + 1;
    wait_done(1); #1 `F_TRIG_SWEEP = 1; repeat (4) @(posedge clk); hno = ndone; wait_done(1);
    if (stopped != 0) begin bad = bad + 1; $display("BAD S5 NORMAL after SINGLE: 0x3E %0d", stopped); end else ok = ok + 1;
    #1 `F_TRIG_SWEEP = 0;
    // (N1, a run take pending on none in NORMAL without edges gets the record of one event, PROCESS-CUT D9: tb_readout
    // E3 (no events: nones and retries, READY once events resume, the window data of that record) and RC (a second 0x58
    // while no event: nones, no DONE, no READY))
    // G (settings change): a post_len change alone (a field the recorder reads) while a record is armed restarts nothing
    // (the facade applies settings only at a record-start event): the armed record completes with elements before cidx
    #1 `F_PRE_LEN = 300; `F_POST_LEN = 1000; wait_done(1);
    while (!arm) @(posedge clk); #1 cidx = ridx; `F_POST_LEN = `F_POST_LEN + 3;
    // the armed record keeps its start-time post_len (1000): chk reads the field, so it goes back before chk
    wait_done(1); #1 `F_POST_LEN = `F_POST_LEN - 3; tk(0, 0); chk(0, ti, tslot, 0); rl(0);
    gd = (ev_of[ti[7:0]] - (`F_PRE_LEN + 16 + 8) - cidx) & 17'h1ffff; if (gd >= 65536) gd = gd - 131072;
    if (gd >= 0) begin bad = bad + 1; $display("BAD G record %0d restarted by a settings change alone (gd %0d)", ti[15:0], gd); end
    else ok = ok + 1;
    $display("INFO G settings change: first checked element - change index = %0d", gd);
    #1 `F_POST_LEN = 1000;
    // I3: SINGLE with 0x1A = 0 = 65536 samples (docs/46 §4 row 0x1A, deep-depth D18): one deep record over the whole store,
    // also on the slots emit; pre beyond the ring -> a full ring of 32768 elements. chk reads every element (need + post
    // + 1 > cap), so the record crosses element 16384 (store byte 0x8000 = sample 32768) and the ring wrap (sample 65535
    // -> 0) with consecutive idx, i.e. no jump or wrap inside the 65536 samples
    #1 fmt = 1; `F_INTERLEAVE = 1; `F_DEPTH = 0; `F_PRE_LEN = 66000; `F_POST_LEN = 1001;
    wait_done(1);                                     // a record started before the change may still finish
    wait_done(1); tk(0, 0); chk(0, ti, tslot, 1);
    if (ti[83] !== 1'b1 || ti[64:48] != 32768) begin bad = bad + 1; $display("BAD I3 depth 0 SINGLE: deep %0d length %0d (exp 1, 32768)", ti[83], ti[64:48]); end
    else ok = ok + 1;
    rl(0);
    $display("INFO I3 depth 0 SINGLE: record %0d deep %0d length %0d start %0d ok %0d bad %0d", ti[15:0], ti[83], ti[64:48], ti[47:32], ok, bad);
    #1 fmt = 0; `F_INTERLEAVE = 0; `F_DEPTH = 3000; `F_PRE_LEN = 300; `F_POST_LEN = 1000;
    // SD (STOP-DEEP D1/D4, deep geometry: deep emit, DEEPRT at depth 32000): no gaps (exact last written idx), pre 300,
    // post 5000 (5007 elements). a: NORMAL, triggered, stop mid-post -> DONE <= 16 clocks, short = trigger + post -
    // last written, length / content exact, no store write after; b: stop 3 clocks after the event, the trigger
    // element not yet written (delay line) -> short exact; c: untriggered NORMAL, AUTO, SINGLE (no events) -> DONE,
    // short 0, SINGLE sets single_hold; d: stop inside the start's SKIP (no element written) -> FREE (no DONE, no
    // write), stopped; e: release -> a new record with the settings written while stopped (post 2000), complete.
    if (GEOM == 1) begin
      #1 gaps = 0; evblk = 0; `F_DEPTH = DEEPRT ? 32000 : 3000; `F_PRE_LEN = 300; `F_POST_LEN = 5000; `F_TRIG_SWEEP = 1;
      sd_post = 5000 + 7;
      wait_done(1); wait_done(1);                       // records of these settings (DEEPRT: deep layout again)
      // SDa: triggered, mid-post (the trigger element written: trig_elem = its position)
      while (!ev) @(posedge clk) #1;
      repeat (1000) @(posedge clk);
      sd_stop; sd_verdict("SDa", 1);
      tk(0, 0); sd_e = ev_of[ti[7:0]];
      if (tnone) begin bad = bad + 1; $display("BAD SDa hold take none"); end
      else chk_cut("SDa", ti, sd_ridx - SD_LAG, sd_e + sd_post - (sd_ridx - SD_LAG),
                   ti[64:48] - 1 - (((sd_ridx - SD_LAG) - sd_e) & 17'h1ffff));
      rl(0); sd_release;
      // SDb: trigger got, its element not written yet
      while (!ev) @(posedge clk) #1;
      repeat (3) @(posedge clk);
      sd_stop; sd_verdict("SDb", 1);
      tk(0, 0); sd_e = ev_of[ti[7:0]];
      if (tnone) begin bad = bad + 1; $display("BAD SDb hold take none"); end
      else begin
        if (((sd_e - (sd_ridx - SD_LAG)) & 17'h1ffff) == 0 || ((sd_e - (sd_ridx - SD_LAG)) & 17'h1ffff) > 40) begin
          bad = bad + 1; $display("BAD SDb setup: trigger idx %0d, last written %0d (trigger must be unwritten)", sd_e, sd_ridx - SD_LAG); end
        chk_cut("SDb", ti, sd_ridx - SD_LAG, sd_e + sd_post - (sd_ridx - SD_LAG), -1);
      end
      // SDc: untriggered NORMAL (1), AUTO (0), SINGLE (2), each set before the release (the new record sees no event)
      for (sd_k = 0; sd_k < 3; sd_k = sd_k + 1) begin
        sd_sw = sd_k == 0 ? 1 : (sd_k == 1 ? 0 : 2);
        rl(0); #1 evblk = 1; `F_TRIG_SWEEP = sd_sw; sd_release;
        while (!arm) @(posedge clk) #1;
        repeat (200) @(posedge clk);
        sd_stop; sd_verdict("SDc", 1);
        if ((sd_sw == 2) !== shold[1]) begin bad = bad + 1; $display("BAD SDc sweep %0d single_hold %0d", sd_sw, shold[1]); end else ok = ok + 1;
        tk(0, 0);
        if (tnone) begin bad = bad + 1; $display("BAD SDc sweep %0d hold take none", sd_sw); end
        else chk_cut("SDc", ti, sd_ridx - SD_LAG, 0, -1);
      end
      rl(0);
      // SDd: stop inside the SKIP of the restarted record (no element written): FREE, stopped, no DONE, no write
      #1 evblk = 0; `F_TRIG_SWEEP = 0; hc = nwr; sd_release;
      while (dut.dut.phase != 2'd1) @(posedge clk) #1;
      repeat (5) @(posedge clk);
      sd_stop; sd_verdict("SDd", 0);
      if (nwr != hc || done_any !== 1'b0) begin bad = bad + 1; $display("BAD SDd skip stop: %0d writes, done_any %0d (exp 0, 0)", nwr - hc, done_any); end
      else ok = ok + 1;
      // SDe: settings written while stopped (post 2000) apply at the release: a new complete record (chk: post, short 0)
      #1 `F_POST_LEN = 2000; sd_release;
      wait_done(1); tk(0, 0);
      if (tnone) begin bad = bad + 1; $display("BAD SDe take none after the release"); end else chk(0, ti, tslot, 0);
      rl(0);
      $display("INFO SD stop-deep ok %0d bad %0d", ok, bad);
      #1 gaps = 1; `F_DEPTH = 3000; `F_POST_LEN = 1000; `F_TRIG_SWEEP = 0;
    end
    // X (STOPDEEP-FFT16 D1/D4, slots emit: default and DEEPRT): exact-fit slot records. 0x1A = the samples one slot holds,
    // pre / post = the firmware's N/2 + 15 / N/2 + 17 (acq.rs Acq::regs), NORMAL, no gaps, an ARM after the change:
    // DUAL 16384 (fmt 0), SINGLE 32768 (fmt 1), PEAK 16384 (fmt 2). need + post + 1 > the slot's elements, so the ring
    // holds exactly the slot's elements = 0x1A in elements.
    // Xa: the record is DONE as a slot record (deep 0, short 0), length = the slot's elements xe, so window sample 0
    //     (readout first = end - 0x1A) is the record's oldest element = trigger idx + post + 1 - xe; chk reads every
    //     element against the tb's idx (k = 0 included).
    // Xb: the reader holds it; the next record fills the other slot and is DONE; the held record is checked again
    //     (intact). One reader only: the other slot's DONE record is unclaimed and restarts FILLING at once (docs/31 §3 / docs/34 §2
    //     start rule: the oldest unclaimed DONE; takes never answer a slot that restarted FILLING), so the next take
    //     releases the claim and answers the held record again, the only DONE (same slot, same record_no, intact).
    // Xc: no trigger events (evblk), the next record armed and waiting; STOP request (0x2D = 1, RUN 0): stopped
    //     <= 16 clocks, no DONE, no store write after (the record in flight abandoned); the hold take
    //     (DONE_ELSE_FILLING) serves the previous DONE record, complete. Release.
    if (SLOTS > 1) begin
      for (xq = 0; xq < 3; xq = xq + 1) begin
        xn = xq == 1 ? 65536 / SLOTS : 65536 / SLOTS / 2;
        xe = xq == 0 ? xn : xn / 2;
        #1 gaps = 0; evblk = 0; fmt = xq; `F_INTERLEAVE = xq == 1; `F_PEAK = xq == 2; `F_DEPTH = xn;
        `F_PRE_LEN = xn / 2 + 15; `F_POST_LEN = xn / 2 + 17; `F_TRIG_SWEEP = 1;
        @(posedge clk) #1 cmd[`C_CMD_ARM] = 1; @(posedge clk) #1 cmd[`C_CMD_ARM] = 0;
        repeat (20) @(posedge clk);                      // a done of an old-settings record lands before the wait
        // Xa
        wait_done(1); tk(0, 0); hinfo = ti; hs = tslot; xno = ti[15:0];
        if (tnone || ti[83] !== 1'b0 || ti[64:48] != xe) begin bad = bad + 1;
          $display("BAD Xa fmt %0d 0x1A %0d: none %0d deep %0d length %0d (exp a slot record of %0d elements)", xq, xn, tnone, ti[83], ti[64:48], xe); end
        else ok = ok + 1;
        if (!tnone) chk(0, hinfo, hs, xq);
        // Xb
        while (!done[0]) @(posedge clk) #1;
        if (dslot[0] == hs) begin bad = bad + 1; $display("BAD Xb fmt %0d: record %0d DONE in the held slot %0d", xq, dno0, hs); end
        @(posedge clk) #1;
        chk(0, hinfo, hs, xq);                           // the held record intact after the other slot's record
        tk(0, 0);
        if (tnone || tslot != hs || ti[15:0] != xno || ti[83] !== 1'b0 || ti[64:48] != xe) begin bad = bad + 1;
          $display("BAD Xb fmt %0d: re-take none %0d slot %0d (held %0d) rec %0d (held %0d) deep %0d length %0d", xq, tnone, tslot, hs, ti[15:0], xno, ti[83], ti[64:48]); end
        else begin ok = ok + 1; chk(0, ti, tslot, xq); end
        rl(0);
        // Xc
        #1 evblk = 1; while (!arm) @(posedge clk) #1;
        repeat (200) @(posedge clk); #1 xprev = last_dno;
        sd_stop; sd_verdict("Xc", 0);
        tk(0, 3);
        if (tnone || ti[15:0] != xprev || ti[83] !== 1'b0 || ti[64:48] != xe) begin bad = bad + 1;
          $display("BAD Xc fmt %0d: hold take none %0d rec %0d exp %0d (the previous DONE) deep %0d length %0d", xq, tnone, ti[15:0], xprev, ti[83], ti[64:48]); end
        else begin ok = ok + 1; chk(0, ti, tslot, xq); end
        rl(0); #1 evblk = 0; sd_release;
        $display("INFO X exact fit fmt %0d 0x1A %0d: held %0d slot %0d, served after STOP %0d, ok %0d bad %0d", xq, xn, xno, hs, xprev, ok, bad);
      end
      #1 fmt = 0; `F_INTERLEAVE = 0; `F_PEAK = 0; `F_DEPTH = 3000; `F_PRE_LEN = 300; `F_POST_LEN = 1000; `F_TRIG_SWEEP = 0;
    end
    end   // ---- group 1
    if (!(rows & 1)) begin #1 `F_RUN = 1; repeat (20) @(posedge clk); end
    // Z (S4-6 D5, segmented memory; slots emit, not DEEPRT): NORMAL, depth 3000, pre 1800 / post 300 (SINGLE / PEAK:
    // halved), so n = 4 DUAL and PEAK segments overfill their ring (wrap, length = the ring) and the others do not.
    // Za: slot records -> segments (0x1B 1 + ARM) with the xy reader holding a slot record: nothing starts (no store
    //     write, seg_count stays 0) until it is released (mode switch only with every slot unclaimed).
    // Per fmt (DUAL, SINGLE, PEAK) and n = 1..4 (ARM after the change, everything released):
    // Zb: right after the start seg_count 0, done_any 0, a NEWEST_DONE take none (NEWER_THAN: the same segment path,
    //     recorder.py seg_new_take; the mid-sequence run take = the newest finished segment: tb_readout Zr, PROCESS-CUT D9)
    // Zc: the sequence ends held: seg_count 2^n, stopped 1, no record, no arm, done_any 1
    // Zd: every segment k: timestamp (0x54-0x56) = event spacing (k = 0: 0); hold take (seg_sel k) = segment k (seg_log2 n,
    //     seg_idx k), every element at byte k x (65536 >> n)
    // Ze: NEWEST_DONE = segment 2^n - 1 (every element; NEWER_THAN: the same segment path, tb_readout Zr); seg_sel = 2^n
    //     (n < 4) -> hold take none, timestamp 0
    // Zs (n = 2, 4): the next sequence stopped (0x2D 1, RUN 0) in segment 3 (n = 2: after its trigger; n = 4: armed, no
    //     event): stopped <= 16 clocks, no DONE, no store write after; seg_count 3, segments 0..2 and their timestamps
    //     intact, seg_sel 3 -> none and timestamp 0. Release (0x2D 0, RUN 1) restarts.
    // Zr (DUAL, n = 2): xy holds segment 3 of a held sequence; ARM: no new sequence (no write, seg_count 4) until released
    // Zz: 0x1B 0 + ARM: slot records again (chk)
    if (SLOTS > 1 && DEEPRT == 0) begin
     if (rows & 2) begin   // ---- group 2: Za .. Zz (not re-indented)
      #1 gaps = 0; evblk = 0; fmt = 0; `F_INTERLEAVE = 0; `F_PEAK = 0; `F_DEPTH = 3000; `F_PRE_LEN = 160; `F_POST_LEN = 60;
      `F_TRIG_SWEEP = 1; `F_SCAN = 0;
      arm_cmd; wait_done(2);
      // Za
      tk(0, 0);
      if (tnone || tlog != 0) begin bad = bad + 1; $display("BAD Za xy slot take none %0d seg_log2 %0d", tnone, tlog); end
      #1 `F_SEG_LOG2 = 1; arm_cmd; repeat (20) @(posedge clk); #1 zw = nwr;
      repeat (4000) @(posedge clk); #1;
      if (nwr != zw || seg_count != 0) begin bad = bad + 1; $display("BAD Za segments started with a slot claimed: %0d writes, seg_count %0d", nwr - zw, seg_count); end
      else ok = ok + 1;
      rl(0); repeat (100) @(posedge clk); #1;
      if (nwr == zw) begin bad = bad + 1; $display("BAD Za no start after the release"); end else ok = ok + 1;
      wait_seq("Za", 1, 2);
      for (zq = 0; zq < 3; zq = zq + 1)
        for (zn = 1; zn <= 4; zn = zn + 1) begin
          zc = 1 << zn;
          // n = 4 DUAL / PEAK overfill their 4 KB ring (wrap, length = the ring); other rows stay short so every segment
          // is checked element by element in seconds
          #1 fmt = zq; `F_INTERLEAVE = zq == 1; `F_PEAK = zq == 2; `F_SEG_LOG2 = zn; gaps = zn & 1;
          `F_PRE_LEN = (zn == 4 && zq != 1) ? 1800 : 160; `F_POST_LEN = (zn == 4 && zq != 1) ? 300 : 60;
          arm_cmd; repeat (50) @(posedge clk); #1;
          // Zb
          if (seg_count != 0 || done_any !== 1'b0) begin bad = bad + 1; $display("BAD Zb fmt %0d n %0d after the start: seg_count %0d done_any %0d", zq, zn, seg_count, done_any); end
          else ok = ok + 1;
          tk(0, 0); if (!tnone) begin bad = bad + 1; $display("BAD Zb fmt %0d n %0d xy take before a segment: not none", zq, zn); end else ok = ok + 1;
          rl(0);
          // Zc
          wait_seq("Zc", zn, zc);
          hno = ndone; repeat (3000) @(posedge clk); #1;
          if (ndone != hno || arm || !stopped || seg_count != zc || done_any !== 1'b1) begin bad = bad + 1;
            $display("BAD Zc fmt %0d n %0d held: %0d records, arm %0d, stopped %0d, seg_count %0d, done_any %0d", zq, zn, ndone - hno, arm, stopped, seg_count, done_any); end
          else ok = ok + 1;
          // Zd
          for (zk = 0; zk < zc; zk = zk + 1) begin
            chk_ts("Zd", zn, zk, 1);
            tk(0, 3);
            if (tnone || tlog != zn || tidx != zk) begin bad = bad + 1;
              $display("BAD Zd fmt %0d n %0d hold take seg_sel %0d: none %0d seg_log2 %0d seg_idx %0d", zq, zn, zk, tnone, tlog, tidx); end
            else chk_seg("Zd", zn, ti, zk, zq);
            rl(0);
          end
          $display("INFO Zd fmt %0d n %0d: %0d segments, seg 0 length %0d, last ts %0d, ok %0d bad %0d", zq, zn, zc, ti[64:48], seg_evt[zc - 1] - seg_evt[0], ok, bad);
          // Ze
          tk(0, 0);
          if (tnone || tlog != zn || tidx != zc - 1 || ti[15:0] != seg_dno[zc - 1]) begin bad = bad + 1;
            $display("BAD Ze fmt %0d n %0d NEWEST_DONE take: none %0d seg_log2 %0d seg_idx %0d record %0d (exp %0d)", zq, zn, tnone, tlog, tidx, ti[15:0], seg_dno[zc - 1]); end
          else chk_seg("Ze", zn, ti, zc - 1, zq);
          rl(0);
          if (zn < 4) begin
            chk_ts("Ze", zn, zc, 0); tk(0, 3);
            if (!tnone) begin bad = bad + 1; $display("BAD Ze fmt %0d n %0d seg_sel %0d >= seg_count: not none", zq, zn, zc); end else ok = ok + 1;
            rl(0);
          end
          // Zs
          if (zn == 2 || zn == 4) begin
            arm_cmd;
            while (seg_count != 3) @(posedge clk) #1;
            if (zn == 4) evblk = 1;
            while (!arm) @(posedge clk) #1;
            if (zn == 2) begin while (!ev) @(posedge clk) #1; repeat (3) @(posedge clk); end
            else repeat (200) @(posedge clk);
            sd_stop; sd_verdict("Zs", 0);
            if (seg_count != 3 || !stopped) begin bad = bad + 1; $display("BAD Zs fmt %0d n %0d stop in segment 3: seg_count %0d stopped %0d", zq, zn, seg_count, stopped); end
            else ok = ok + 1;
            for (zk = 0; zk < 3; zk = zk + 1) begin
              chk_ts("Zs", zn, zk, 1);
              tk(0, 3);
              if (tnone || tidx != zk) begin bad = bad + 1; $display("BAD Zs fmt %0d n %0d seg %0d take none %0d seg_idx %0d", zq, zn, zk, tnone, tidx); end
              else chk_seg("Zs", zn, ti, zk, zq);
              rl(0);
            end
            chk_ts("Zs", zn, 3, 0); tk(0, 3);
            if (!tnone) begin bad = bad + 1; $display("BAD Zs fmt %0d n %0d abandoned segment 3 taken", zq, zn); end else ok = ok + 1;
            rl(0);
            #1 evblk = 0; sd_release;
            wait_seq("Zs", zn, zc);
          end
          // Zr
          if (zq == 0 && zn == 2) begin
            tk(0, 0); arm_cmd; repeat (20) @(posedge clk); #1 zw = nwr;
            repeat (4000) @(posedge clk); #1;
            if (tnone || nwr != zw || seg_count != zc) begin bad = bad + 1;
              $display("BAD Zr restart with segment %0d claimed: none %0d, %0d writes, seg_count %0d", tidx, tnone, nwr - zw, seg_count); end
            else ok = ok + 1;
            rl(0); repeat (100) @(posedge clk); #1;
            if (nwr == zw || seg_count != 0) begin bad = bad + 1; $display("BAD Zr no restart after the release: %0d writes seg_count %0d", nwr - zw, seg_count); end
            else ok = ok + 1;
            wait_seq("Zr", zn, zc);
          end
        end
      // Zo (S4-6-RING D2): DUAL and PEAK at n = 1, 2, 3 overfill their ring (need + post = cap + 131 elements: pre cap - 400 + 24,
      // post 500 + 7): every segment (all of them overfill, wrap, length = cap) taken and checked by z_seq in the order 0, 1,
      // last, 2 .. last - 1, then 0 and 1 again; depth = cap samples (the DUAL / PEAK slot depth, not deep)
      for (zs = 0; zs < 2; zs = zs + 1)
        for (zn = 1; zn <= 3; zn = zn + 1) begin
          zq = zs * 2; zc = (65536 >> zn) / (zq == 2 ? 4 : 2);                    // zc = the ring in elements
          z_seq("Zo", zq, zn, zq == 2 ? 2 * (zc - 400) : zc - 400, zq == 2 ? 1000 : 500, zc, 1);
        end
      // ZM (S4-6-RING D3, zero margin; mirror of tb_readout row ZM): product geometry S8K SINGLE n = 3 (ring 8192 samples =
      // 4096 elements) and S16K SINGLE n = 2 (16384 samples = 8192 elements): pre N / 2 + 15, post N / 2 + 17, 0x1A depth =
      // the ring (N samples); need + post exceeds the element cap by 46 (n = 3) / 46 (n = 2) -> every segment is the whole ring
      // (length = cap) and is read from its start (the oldest element) to the last one across the wrap
      for (zs = 0; zs < 2; zs = zs + 1) begin
        zn = 3 - zs; zc = 65536 >> zn;                                           // zc = N = the ring in samples
        z_seq("ZM", 1, zn, zc / 2 + 15, zc / 2 + 17, zc, 1);
      end
      // Zm (S4-6-RING D6): 0x1B written 3 -> 4 while a 3-sequence runs (seg_count >= 3, no ARM): the running sequence keeps its
      // layout (a run take answers seg_log2 3; 8 segments, seg_count 8, held; every segment at byte k x 8192, seg_log2 3), only
      // the next ARM starts the 4-layout (16 segments, xy take = segment 15, seg_log2 4)
      #1 fmt = 0; `F_INTERLEAVE = 0; `F_PEAK = 0; gaps = 0; `F_PRE_LEN = 160; `F_POST_LEN = 60; `F_DEPTH = 3000; `F_SEG_LOG2 = 3;
      arm_cmd; repeat (50) @(posedge clk); #1;                                      // seg_count 0 first (the held ZM sequence left 4 / 8)
      while (seg_count < 3) @(posedge clk) #1;
      #1 `F_SEG_LOG2 = 4;
      tk(0, 1); zt = seg_count;
      if (tnone || tlog != 3 || tidx > zt - 1 || tidx < 2) begin bad = bad + 1;
        $display("BAD Zm run take after 0x1B 3 -> 4: none %0d seg_log2 %0d seg_idx %0d (seg_count %0d)", tnone, tlog, tidx, zt); end
      else ok = ok + 1;
      rl(0);
      wait_seq("Zm", 3, 8);
      for (zk = 0; zk < 8; zk = zk + 1) begin
        chk_ts("Zm", 3, zk, 1);
        tk(0, 3);
        if (tnone || tlog != 3 || tidx != zk) begin bad = bad + 1; $display("BAD Zm seg_sel %0d: none %0d seg_log2 %0d seg_idx %0d (exp 3)", zk, tnone, tlog, tidx); end
        else chk_seg("Zm", 3, ti, zk, 0);
        rl(0);
      end
      tk(0, 0);
      if (tnone || tlog != 3 || tidx != 7 || seg_count != 8) begin bad = bad + 1;
        $display("BAD Zm xy take: none %0d seg_log2 %0d seg_idx %0d seg_count %0d (exp 3, 7, 8)", tnone, tlog, tidx, seg_count); end
      else ok = ok + 1;
      rl(0);
      arm_cmd; wait_seq("Zm", 4, 16);
      tk(0, 0);
      if (tnone || tlog != 4 || tidx != 15) begin bad = bad + 1; $display("BAD Zm next sequence: none %0d seg_log2 %0d seg_idx %0d (exp 4, 15)", tnone, tlog, tidx); end
      else begin ok = ok + 1; chk_seg("Zm", 4, ti, 15, 0); end
      rl(0);
      $display("INFO Zm 0x1B 3 -> 4 mid-sequence ok %0d bad %0d", ok, bad);
      // Zz
      #1 fmt = 0; `F_INTERLEAVE = 0; `F_PEAK = 0; `F_SEG_LOG2 = 0; gaps = 0; `F_PRE_LEN = 300; `F_POST_LEN = 1000; `F_TRIG_SWEEP = 0;
      arm_cmd; wait_done(2); tk(0, 0);
      if (tnone || tlog != 0 || seg_count != 0) begin bad = bad + 1; $display("BAD Zz back to slots: none %0d seg_log2 %0d seg_count %0d", tnone, tlog, seg_count); end
      else chk(0, ti, tslot, 0);
      rl(0);
     end   // ---- group 2
     if (rows & 4) begin   // ---- group 4: ZA
      // ZA: take alignment sweep (S4-6 D6): the take clock t1 at o = -2..+2 clocks around FINISH, kinds 0-3, in the slot
      // layout (back-to-back records) and in the segment layout (n = 4: one take per segment; take 0 = kind 0 at o = 0 in
      // segment 0 (ok saw seg_any 0 -> none), take 16 = kind 1 at o = 0 in segment 0 of the second sequence). Every
      // answer must be one record (info record_no / length, seg_idx, seg_log2, slot); expected per offset: za_take.
      // ZAh: seg_sel written in the strobe clock of a hold take -> the old selection as one record (sel_hold)
      #1 gaps = 0; evblk = 0; fmt = 0; `F_INTERLEAVE = 0; `F_PEAK = 0; `F_SEG_LOG2 = 0; `F_PRE_LEN = 160; `F_POST_LEN = 60;
      `F_TRIG_SWEEP = 1; `F_DEPTH = 3000;
      arm_cmd; wait_done(3); tk(0, 0); za_len = ti[64:48]; za_base = za_len - za_dly(ti[7:0]); rl(0);
      for (zq = 0; zq < 4; zq = zq + 1)
        for (zk = -2; zk <= 2; zk = zk + 1) za_take(0, zq, zk, 0);
      #1 `F_SEG_LOG2 = 4; arm_cmd; wait_seq("ZA", 4, 16);
      ssel = 0; repeat (6) @(posedge clk); #1; tk(0, 3); za_len = ti[64:48]; za_base = za_len - za_dly(seg_dno[0] & 255); rl(0);
      for (zt = 0; zt < 22; zt = zt + 1) begin
        if (zt == 16) wait_seq("ZA", 4, 16);
        if (zt == 0 || zt == 16) arm_cmd;
        if (zt == 0) begin zq = 0; zk = 0; end
        else if (zt == 16) begin zq = 1; zk = 0; end
        else begin zc = zt < 16 ? zt - 1 : zt - 2; zq = zc / 5; zk = zc % 5 - 2; end
        za_take(0, zq, zk, 4);
      end
      wait_seq("ZA", 4, 16);
      za_flip(3, 5, 4);
      #1 `F_SEG_LOG2 = 0; arm_cmd; wait_done(2);
      $display("INFO ZA take alignment: FINISH lag %0d clocks, reference length %0d (base %0d + event - arm), ok %0d bad %0d", za_lag, za_len, za_base, ok, bad);
     end   // ---- group 4
      $display("INFO Z segments ok %0d bad %0d", ok, bad);
    end
    $display("INFO records checked %0d", nrec);
    $display("INFO pre-trigger arm point: min(elements before arm - need) = %0d", armk_min);
    // pre-trigger exact: no gaps = 1 element / clock, so the need-gated arm lags need by a constant: 32 (delay line) + 4
    // (count_q, need_reached, arm -> tb arm_q / ridx); the +32 bound above is timing-dependent (gaps: lag 0..2)
    if (rows & 1) begin
    if (armk_ng != 36) begin bad = bad + 1; $display("BAD pre-trigger no-gap arm point need + %0d != + 36", armk_ng); end else ok = ok + 1;
    if (sh_bad != 0 || sh_seen == 0) begin bad = bad + 1; $display("BAD SH single_hold: %0d clocks wrong (ports differ / != 0x3E), held clocks %0d", sh_bad, sh_seen); end else ok = ok + 1;
    end
    if (f1_bad != 0 || f1_seen == 0) begin bad = bad + 1; $display("BAD start gate: %0d record starts in a restart/deep-change clock (risk clocks %0d)", f1_bad, f1_seen); end else ok = ok + 1;
    $display("INFO start gate risk clocks %0d", f1_seen);
    if (rd_bad != 0 || n_rd != ndone || ndone == 0) begin bad = bad + 1; $display("BAD V record_done: %0d clocks != done, %0d pulses for %0d records", rd_bad, n_rd, ndone); end
    else ok = ok + 1;
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
  initial begin #240000000; $display("BAD timeout T %0d", T); $display("RESULT ok=%0d bad=%0d", ok, bad + 1); $finish; end
endmodule
