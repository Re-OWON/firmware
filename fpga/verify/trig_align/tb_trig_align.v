// Front end + trigger tb (docs/47 section 1; run by trig_align/verify.sh): the emitted front end
// and trigger connected by raw (emit_tb.py). At every trigger event d = trig.idx - (idx of the
// newest rec element), taken as a signed 17-bit number, lies in [-LATENCY, TRIG_AHEAD]. For a step
// on the input that crosses the level, the crossing beat is k beats before the last beat of its
// element (D beats long), the element leaves k + 1 + REC_D clocks after the beat and the event
// LATENCY clocks after it, so d = +1 if LATENCY < k + 1 + REC_D, else d = -floor((LATENCY - 1 -
// REC_D - k) / D). Independent of idx: the pads are flat low, then one step to a value above the
// level that stays; trig.idx must be the idx of the first rec element that holds the new value
// (PEAK: as the maximum of the source channel). SINGLE: trig.lane must be the first lane of that
// element that holds it. One line per failed check ("BAD <row> ..."), `RESULT ok bad` at the end.
// LATENCY, REC_D and TRIG_AHEAD come from trig_align_n.vh.
`timescale 1ns/1ps
`include "fields.vh"
`include "tfields.vh"
`include "trig_align_n.vh"
module tb_trig_align;
  `define LOW  8'hC0     // -64
  `define HIGH 8'h40     // +64, above the level 0
  reg clk = 0, rst = 0, arm = 0;
  reg [7:0] adc_a = `LOW, adc_b = `LOW;
  reg [`SETTINGS_W-1:0] settings = 0; reg [`TSETTINGS_W-1:0] tset = 0; reg [`CMD_W-1:0] cmd = 0;
  reg [7:0] tb_time = 0;
  reg [`TSETTINGS_W-1:0] tset_before = 0;
  // the first clock of new trigger settings, as the facade gives it
  wire restart = tset !== tset_before;
  wire rec_valid, ev, ev_lane_w, ev_forced_w; wire [50:0] rec_elem; wire [35:0] raw_beat; wire [16:0] tidx;
  trig_align dut(.clk(clk), .rst(rst), .adc__a(adc_a), .adc__b(adc_b), .settings(settings), .tset(tset), .restart(restart),
                 .cmd(cmd), .timebase(tb_time), .trig__arm(arm), .trig__event(ev), .trig__idx(tidx), .trig__lane(ev_lane_w),
                 .debug__forced(ev_forced_w), .rec__valid(rec_valid), .rec__elem(rec_elem), .raw__beat(raw_beat));
  always #4 clk = ~clk;
  always @(posedge clk) begin tb_time <= rst ? 8'd0 : tb_time + 1'b1; tset_before <= tset; end

  integer ok = 0, bad = 0, cyc = 0;
  // configuration of the running series (the monitor reads it)
  // sel: source lane 0 / 1 of raw, 2 = either (SINGLE at 250 MSa/s)
  integer Dcur = 1, il_cur = 0, pk_cur = 0, sel = 0;
  // pad b before the step; HIGH in packed SINGLE: a trigger that looks at group b fires at once
  reg [7:0] b_rest = `LOW;
  // monitor state
  reg fe_watch = 0, fe_found = 0, prev_hit = 0;
  reg [16:0] newest = 0, fe_idx = 0, ev_idx = 0, cb_idx = 0; integer fe_clk = 0, cb_clk = 0, ev_clk = 0, ev_d = 0, cb_lane = 0, fe_lane = 0;
  reg ev_lane = 0, ev_forced = 0;
  integer evn = 0, cbn = 0, rng_bad = 0;
  reg [16:0] evi [0:31]; reg [16:0] cbi [0:31];
  wire [7:0] r0 = raw_beat[24:17], r1 = raw_beat[32:25];
  wire raw_hit = (sel == 0) ? (r0 == `HIGH) : (sel == 1) ? (r1 == `HIGH) : (r0 == `HIGH || r1 == `HIGH);
  wire [7:0] e0 = rec_elem[24:17], e1 = rec_elem[32:25], e3 = rec_elem[48:41];
  wire rec_hit = pk_cur ? ((sel == 0) ? (e1 == `HIGH) : (e3 == `HIGH)) :
                 (sel == 0 && !il_cur) ? (e0 == `HIGH) : (sel == 1) ? (e1 == `HIGH) : (e0 == `HIGH || e1 == `HIGH);
  function integer sd(input [16:0] a, input [16:0] b);   // (a - b) mod 2^17 as a signed number
    reg [16:0] x; begin x = a - b; sd = x; if (x >= 17'd65536) sd = sd - 131072; end
  endfunction
  integer dd;
  always @(negedge clk) begin
    cyc = cyc + 1;
    // crossing beat: first raw beat whose source lane holds the new value
    if (raw_hit && !prev_hit) begin
      cbn = cbn + 1; cbi[cbn & 31] = raw_beat[16:0];
      if (cbn == 1) begin cb_clk = cyc; cb_idx = raw_beat[16:0]; cb_lane = (r0 == `HIGH) ? 0 : 1; end
    end
    prev_hit = raw_hit;
    // the newest rec element is updated before the event of the same clock is judged
    if (rec_valid) begin
      newest = rec_elem[16:0];
      if (fe_watch && !fe_found && rec_hit) begin fe_found = 1; fe_idx = rec_elem[16:0]; fe_clk = cyc; fe_lane = (e0 == `HIGH) ? 0 : 1; end
    end
    if (ev) begin
      evn = evn + 1; evi[evn & 31] = tidx; dd = sd(tidx, newest);
      if (dd < -`TR_LATENCY || dd > `TRIG_AHEAD) rng_bad = rng_bad + 1;
      if (evn == 1) begin ev_clk = cyc; ev_idx = tidx; ev_lane = ev_lane_w; ev_forced = ev_forced_w; ev_d = dd; end
    end
  end

  task tick; begin @(negedge clk); #1; end endtask
  integer jcur = 0, kcur = 0, dexp = 0;
  task ck(input c, input [8*8-1:0] name);
    begin
      if (c) ok = ok + 1;
      else begin bad = bad + 1; if (bad < 40) $display("BAD %0s D %0d il %0d pk %0d sel %0d j %0d k %0d ev_d %0d exp %0d evn %0d cbn %0d ev_idx %0d fe_idx %0d cb_idx %0d lat %0d",
        name, Dcur, il_cur, pk_cur, sel, jcur, kcur, ev_d, dexp, evn, cbn, ev_idx, fe_idx, cb_idx, ev_clk - cb_clk); end
    end
  endtask

  // ---- settings -------------------------------------------------------------------------------------------------
  // identity path: offset 0, gain 1.0, no clamp (the front end bench's set_arith(0, 0, 0xff, 0xff,
  // 0x100, 0x100, 1024, 1024, 0, 0, 0))
  task arith;
    begin
      `F_ADC_OFS_A = 0; `F_ADC_OFS_B = 0; `F_OVER_THR_A = 127; `F_OVER_THR_B = 127; `F_UNDER_THR_A = 10'h380; `F_UNDER_THR_B = 10'h380;
      `F_CLAMP_VALS_A = 16'h7f80; `F_CLAMP_VALS_B = 16'h7f80; `F_GAIN_A = 1024; `F_GAIN_B = 1024;
      `F_FE_CH1 = 0; `F_FE_CH2 = 0; `F_GND_POS_A = 0; `F_GND_POS_B = 0;
    end
  endtask
  task set_mode(input integer div, input integer il, input integer pk, input integer src);
    begin
      tick; `F_SAMPLE_DIV = div; `F_INTERLEAVE = il; `F_PEAK = pk;
      // packed SINGLE records group a only
      il_cur = il; pk_cur = pk; sel = !il ? src : div != 0 ? 0 : 2;
      Dcur = (il && !pk && div != 0) ? 2 * (div + 1) : div + 1;
      `TF_TRIG_SOURCE = src; `TF_TRIG_SLOPE = 0; `TF_TRIG_SWEEP = 1; `TF_TRIG_LEVEL_MODE = 0;
      `TF_TRIG_HI_CH1 = 0; `TF_TRIG_LO_CH1 = -20; `TF_TRIG_HI_CH2 = 0; `TF_TRIG_LO_CH2 = -20;
      `TF_CH_ENABLE = 3; `TF_TRIG_TYPE = 0; `TF_TRIG_HOLDOFF = 0;
      repeat (`FE_SETTLE_CLOCKS + 300) tick;
    end
  endtask

  // ---- one step shot: j clocks after an element, one step on the pads (mask bit 0 = a, bit 1 = b) ----------------------
  integer kmask = 0, n_m2 = 0, n_m1 = 0, n_0 = 0, n_p1 = 0, w;
  task shot(input integer j, input integer mask);
    begin
      jcur = j; arm = 0; adc_a = `LOW; adc_b = b_rest; fe_watch = 0;
      repeat (3 * Dcur + 60) tick;
      arm = 1; fe_watch = 1; fe_found = 0; cbn = 0; evn = 0; rng_bad = 0; prev_hit = 0;
      ev_d = 99999; ev_idx = 17'h1ffff; ev_clk = 0; cb_clk = 0; fe_idx = 17'h1fffe; cb_idx = 17'h1fffd;
      repeat (12) tick;
      w = 0; while (!rec_valid && w < 4 * Dcur + 20) begin tick; w = w + 1; end
      repeat (j) tick;
      if (mask & 1) adc_a = `HIGH;
      if (mask & 2) adc_b = `HIGH;
      repeat (3 * Dcur + 40) tick;
      kcur = (fe_found && cbn > 0) ? (fe_clk - `FE_REC_D - 1) - cb_clk : 0;
      if (kcur >= 0 && kcur < 31) kmask = kmask | (1 << kcur);
      dexp = (`TR_LATENCY >= kcur + 1 + `FE_REC_D) ? -((`TR_LATENCY - kcur - 1 - `FE_REC_D) / Dcur) : 1;
      ck(evn == 1 && !ev_forced, "ev");
      ck(evn >= 1 && cbn >= 1 && ev_clk - cb_clk == `TR_LATENCY, "latency");
      ck(evn >= 1 && ev_d >= -`TR_LATENCY && ev_d <= `TRIG_AHEAD, "range");
      ck(evn >= 1 && ev_d == dexp, "d");
      ck(fe_found && evn >= 1 && ev_idx == fe_idx, "first");
      ck(fe_found && cbn >= 1 && cb_idx == fe_idx, "rawidx");
      if (il_cur) ck(fe_found && evn >= 1 && ev_lane == fe_lane, "lane");
      if (il_cur && Dcur == 1) ck(evn >= 1 && ev_lane == ((mask & 1) ? 0 : 1) && cb_lane == ((mask & 1) ? 0 : 1), "lane");
      if (ev_d == -2) n_m2 = n_m2 + 1; if (ev_d == -1) n_m1 = n_m1 + 1; if (ev_d == 0) n_0 = n_0 + 1; if (ev_d == 1) n_p1 = n_p1 + 1;
      arm = 0;
    end
  endtask
  // jn shots at j = 0, jstep, ..; kchk: every k of 0 .. D - 1 must have been tried
  integer jj;
  task series(input integer div, input integer il, input integer pk, input integer src, input integer mask,
              input integer jn, input integer jstep, input integer kchk);
    begin
      set_mode(div, il, pk, src); kmask = 0;
      for (jj = 0; jj < jn; jj = jj + 1) shot(jj * jstep, mask);
      if (kchk) begin jcur = 0; ck(kmask == (1 << Dcur) - 1, "kcover"); end
    end
  endtask
  // a forced event (command force, no step): range check only
  task forced_shot;
    begin
      jcur = 0; arm = 0; adc_a = `LOW; adc_b = `LOW; fe_watch = 0;
      repeat (3 * Dcur + 60) tick;
      arm = 1; evn = 0; rng_bad = 0; ev_d = 99999; ev_forced = 0;
      repeat (12) tick;
      cmd[`C_CMD_FORCE] = 1; tick; cmd[`C_CMD_FORCE] = 0;
      repeat (30) tick;
      ck(evn == 1 && ev_forced, "forced");
      ck(evn >= 1 && ev_d >= -`TR_LATENCY && ev_d <= `TRIG_AHEAD, "range");
      arm = 0;
    end
  endtask
  task dual_group(input integer pk, input integer src);
    begin
      series(0, 0, pk, src, 1 << src, 1, 1, 1); if (!pk) forced_shot;
      series(1, 0, pk, src, 1 << src, 2, 1, 1); if (!pk) forced_shot;
      series(2, 0, pk, src, 1 << src, 3, 1, 1); if (!pk) forced_shot;
      series(3, 0, pk, src, 1 << src, 4, 1, 1); if (!pk) forced_shot;
      series(39, 0, pk, src, 1 << src, 8, 5, 0); if (!pk) forced_shot;
    end
  endtask

  // ---- one event close to 2^17: square wave of 12 clocks, one arm rise per period, D = 1 -----------------------------
  localparam NB = 8;
  integer c, i, near_hi, near_lo;
  task wrap_burst;
    begin
      set_mode(0, 0, 0, 0); jcur = 0;
      arm = 0; adc_a = `LOW; adc_b = `LOW; fe_watch = 0;
      w = 0; while (newest != 17'h1ffbb && w < 140000) begin tick; w = w + 1; end
      cbn = 0; evn = 0; rng_bad = 0; prev_hit = 0;
      for (c = 0; c < NB; c = c + 1) begin
        arm = 0; adc_a = `LOW; tick; arm = 1; tick; adc_a = `HIGH; repeat (5) tick; adc_a = `LOW; repeat (5) tick;
      end
      // an event comes in the arm period after its crossing: the last crossing needs one more rise
      // of arm
      arm = 0; tick; arm = 1; repeat (40) tick;
      ck(evn == NB && cbn == NB, "burst");
      ck(rng_bad == 0, "range");
      near_hi = 0; near_lo = 0;
      for (i = 1; i <= NB; i = i + 1) begin
        if (evi[i & 31] >= 17'h1ffe0) near_hi = near_hi + 1;
        if (evi[i & 31] <= 17'h0001f) near_lo = near_lo + 1;
      end
      c = 0;
      for (i = 1; i <= NB; i = i + 1) if (evi[i & 31] !== cbi[i & 31]) c = c + 1;
      ck(c == 0, "burstidx");
      ck(near_hi > 0 && near_lo > 0, "wrap");
      arm = 0;
    end
  endtask

  initial begin
    repeat (4) tick;
    arith;
    // DUAL and PEAK: CH1 and CH2 as the source, element lengths 1 .. 4 (every k) and a long one (k
    // from 0 to 35 in steps of 5)
    dual_group(0, 0); dual_group(0, 1); dual_group(1, 0); dual_group(1, 1);
    // SINGLE: one element per clock (step on both pads: lane 0; on pad b only: lane 1), packed
    // elements of 4, 6 and 40 clocks
    series(0, 1, 0, 0, 3, 1, 1, 1);
    series(0, 1, 0, 0, 2, 1, 1, 1);
    series(1, 1, 0, 0, 3, 4, 1, 1);
    series(2, 1, 0, 0, 3, 6, 1, 1);
    series(19, 1, 0, 0, 3, 8, 5, 0);
    b_rest = `HIGH;   // packed elements again, the step on pad a only
    series(1, 1, 0, 0, 1, 4, 1, 1);
    series(2, 1, 0, 0, 1, 6, 1, 1);
    series(19, 1, 0, 0, 1, 8, 5, 0);
    b_rest = `LOW;
    // every distance of the exact values has been tried
    jcur = 0; Dcur = 0;
    ck(n_m2 > 0, "cover"); ck(n_m1 > 0, "cover"); ck(n_0 > 0, "cover"); ck(n_p1 > 0, "cover");
    $display("INFO d counts: -2 %0d, -1 %0d, 0 %0d, +1 %0d", n_m2, n_m1, n_0, n_p1);
    wrap_burst;
    tick;
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
endmodule
