// trigger block tb (docs/33 §4) on the tb build (emit_tb.py: tick 2^6, timeout 2^9, mean block 2^8 clocks):
// phase B = cycle model of the hysteresis edge + arm/event logic at relative levels (absolute levels: tb_trigger_ref.v),
// phase C = auto tick/timeout properties, phase D = cmd_force, sweeps, trig_seen, source, phase E = qualified auto reset,
// saturation, relative levels of the serial type, phase F = holdoff, phase G = packed SINGLE, phase H = length of the mean. One line per failure ("BAD ..."), counts at the end.
// The tb drives the block's settings record (fields.vh from fpga/scope/verify/native/mk_fields_vh.py trigger);
// cfg(source, slope, sweep) = fields trig_source (0 CH1 / 1 CH2), trig_slope (1 falling), trig_sweep (0 auto).
`timescale 1ns/1ps
`include "fields.vh"
`include "ref_n.vh"   // REF_LATENCY: clocks from a sample to its event (ref_model.py LATENCY)
module tb_trigger;
  parameter LONG = 1;   // 0: without the 2^20-clock holdoff row (damage runs; ~1M clocks)
  reg clk = 0, rst = 0, arm = 0;
  reg [`SETTINGS_W-1:0] settings = 0; reg [`CMD_W-1:0] cmd = 0;
  reg [16:0] ridx = 0; reg [7:0] la = 0, lb = 0; reg single = 0, packed = 0, second = 0;
  wire ev, lane, forced; wire [16:0] tidx; wire [`STATUS_W-1:0] status;
  // status = read rows in v3 order: 0x0E (trig_seen at status [2], regmap_v3.STATUS trig_seen), 0x3D / 0x3E means
  wire [15:0] trig_seen = status[15:0] >> 2;
  reg [7:0] tb_time = 0;   // shared timebase (Top.timebase): free-running since power-up
  always @(posedge clk) tb_time <= rst ? 8'd0 : tb_time + 1'b1;
  // the first clock of new settings, as the facade gives it
  reg [`SETTINGS_W-1:0] settings_before = 0;
  always @(posedge clk) settings_before <= settings;
  // writes of threshold rows only: tb_trigger_ref.v
  wire restart = settings !== settings_before;
  // held high up to phase H: a mean of its own for every block of 2^8 clocks, as while a user turns a front-end knob
  reg fe_changed = 1;
  trigger dut(.clk(clk), .rst(rst), .raw__beat({second, packed, single, lb, la, ridx}), .trig__arm(arm), .settings(settings), .qualifier(2'b00), .restart(restart), .thresholds_written(1'b0), .front_end_changed(fe_changed),
              .cmd(cmd), .timebase(tb_time), .trig__event(ev), .trig__idx(tidx), .trig__lane(lane), .debug__forced(forced),
              .status(status));
  always #4 clk = ~clk;


  localparam EV = `REF_LATENCY - 1;   // clocks between the posedge that takes a sample and the posedge of its event
  integer ok = 0, bad = 0, T = 0, check = 0;
  integer i, j, k, t, s0, s1, hi, lo, mean_a, mean_b, msrc, src_b;
  reg above = 0, fired = 0, arm_q = 0, st0, st1, e0, e1, f, fire, exp_ev, exp_lane; reg [16:0] exp_idx;
  reg E [0:255]; reg EL [0:255]; reg [16:0] EI [0:255];
  function integer sx8(input integer v); begin sx8 = ((v & 255) >= 128) ? (v & 255) - 256 : (v & 255); end endfunction
  task cfg(input integer source, input integer slope, input integer sweep);
    begin `F_TRIG_SOURCE = source; `F_TRIG_SLOPE = slope; `F_TRIG_SWEEP = sweep; end
  endtask

  // ---- cycle model (phase B): beat taken at posedge T, its edge decides the event at posedge T + EV ----------
  always @(posedge clk) begin
    T = T + 1;
    src_b = `F_TRIG_SOURCE;                                     // source CH2
    msrc = src_b ? mean_b : mean_a;
    hi = src_b ? sx8(`F_TRIG_HI_CH2) : sx8(`F_TRIG_HI_CH1); lo = src_b ? sx8(`F_TRIG_LO_CH2) : sx8(`F_TRIG_LO_CH1);
    if (`F_TRIG_LEVEL_MODE == 1) begin hi = sx8(hi + msrc); lo = sx8(lo + msrc); end
    s0 = single ? sx8(la) : (src_b ? sx8(lb) : sx8(la));
    s1 = single ? sx8(lb) : s0;
    f = `F_TRIG_SLOPE;
    st0 = (s0 >= hi) || ((s0 > lo) && above);
    st1 = (s1 >= hi) || ((s1 > lo) && st0);
    e0 = (st0 ^ f) && !(above ^ f); e1 = (st1 ^ f) && !(st0 ^ f);
    above = st1;
    E[T & 255] = e0 || e1; EL[T & 255] = !e0; EI[T & 255] = ridx;
    fire = arm && (!fired || !arm_q) && E[(T - EV) & 255];
    if (fire) begin fired = 1; exp_idx = EI[(T - EV) & 255]; exp_lane = EL[(T - EV) & 255]; end
    else if (arm && !arm_q) fired = 0;
    arm_q = arm; exp_ev = fire;
  end
  always @(negedge clk) if (check) begin
    if (ev !== exp_ev || (exp_ev && (tidx !== exp_idx || lane !== exp_lane || forced !== 0))) begin
      bad = bad + 1;
      if (bad < 30) $display("BAD model T %0d ev %b exp %b idx %0d exp %0d lane %b exp %b forced %b", T, ev, exp_ev,
                             tidx, exp_idx, lane, exp_lane, forced);
    end else if (exp_ev) ok = ok + 1;
  end

  // ---- stimulus helpers (drive at negedge) ----------------------------------------------------------------
  task beat(input integer a, input integer b);
    begin @(negedge clk); la = a; lb = b; if ($random & 1) ridx = ridx + 1; end
  endtask
  task flat(input integer n);  // -128 on both lanes: the hysteresis state is 0 in DUT and model afterwards
    integer q; begin for (q = 0; q < n; q = q + 1) beat(-128, -128); end
  endtask
  function integer pat(input integer sg, input integer kk, input integer ch);   // phase B2 period-16 sample
    begin
      case (sg)
        0: pat = ch ? -128 : 127;                                       // full scale: 0x7F00 / 0x8000
        1: pat = ch ? 127 - kk * 3 : kk * 8 - 61;                       // ramps, fraction -1/16 / +x
        2: pat = ch ? (kk == 0 ? 127 : -128) : (kk < 15 ? 127 : -128);   // one outlier sample
        3: pat = ch ? -(kk & 1) : (kk & 1);                             // +-0.5 (0x0080 / 0xFF80)
        4: pat = ch ? ((kk * 53 + 7) % 251) - 125 : ((kk * 37 + 3) % 251) - 125;
        5: pat = ch ? 0 : -1;                                           // -1 (0xFF00) / 0
        6: pat = ch ? -127 : 126;
        default: pat = ch ? (kk < 8 ? -128 : 127) : (kk < 8 ? 127 : -128);   // square: mean -0.5 on both lanes
      endcase
    end
  endfunction
  // threshold probe: seven levels on the source lane (the other lane keeps its level, so do both means), each held for
  // `REF_LATENCY + 4 clocks with one arm; hits[n] = the event of the first sample of level n came. The means hold while
  // it runs: it starts just after a mean period (2^8 clocks) began and is shorter than one.
  reg [6:0] hits; integer pn, pt; reg [16:0] pidx; reg signed [7:0] lv [0:6];
  task probe(input signed [7:0] v0, input signed [7:0] v1, input signed [7:0] v2, input signed [7:0] v3,
             input signed [7:0] v4, input signed [7:0] v5, input signed [7:0] v6);
    begin
      lv[0] = v0; lv[1] = v1; lv[2] = v2; lv[3] = v3; lv[4] = v4; lv[5] = v5; lv[6] = v6;
      arm = 0; hits = 0;
      for (pt = 0; pt < 600; pt = pt + 1) beat(120, -120);
      while (tb_time != 8) beat(120, -120);
      for (pn = 0; pn < 7; pn = pn + 1) begin
        for (pt = 0; pt < `REF_LATENCY + 4; pt = pt + 1) begin
          @(negedge clk);
          if (ev && !forced && tidx === pidx) hits[pn] = 1;
          else if (ev) begin bad = bad + 1; $display("BAD probe level %0d idx %0d exp %0d", pn, tidx, pidx); end
          ridx = ridx + 1; if (pt == 0) pidx = ridx;
          if (`F_TRIG_SOURCE) lb = lv[pn]; else la = lv[pn];
          arm = pn > 0 && pt < `REF_LATENCY + 2;
        end
      end
      arm = 0;
    end
  endtask
  integer arm_left = 0;
  task arm_step;  // random arm level: high 20..200 clocks, low 2..20
    begin
      if (arm_left == 0) begin arm = !arm; arm_left = arm ? 20 + ($random & 127) : 2 + ($random & 15); end
      else arm_left = arm_left - 1;
    end
  endtask

  // packed SINGLE: elements of two intervals of 4 clocks, a ramp of one code per 32 clocks on group a, group b = the same
  // plus ofs_b. The one event is that of the first group-a sample at the level; lane = the interval which holds it.
  // `phase` moves the crossing through the 8 clocks of an element
  integer v, pev, pev_ok, cross_t; reg cross_second;
  task packed_ramp(input integer ofs_b, input integer fall, input integer phase);
    begin
      @(negedge clk); arm = 0; cfg(0, fall, 1); `F_TRIG_HI_CH1 = fall ? 12 : 0; `F_TRIG_LO_CH1 = fall ? 0 : -12;
      pev = 0; pev_ok = 0; cross_t = -1;
      for (t = 0; t < 800; t = t + 1) begin
        @(negedge clk);
        if (ev) begin
          pev = pev + 1; pev_ok = t == cross_t + `REF_LATENCY && tidx === pidx && lane === cross_second && !forced;
          if (!pev_ok) $display("BAD packed ofs_b %0d fall %0d phase %0d: event at %0d exp %0d, idx %0d exp %0d, lane %b exp %b",
                                ofs_b, fall, phase, t, cross_t + `REF_LATENCY, tidx, pidx, lane, cross_second);
        end
        v = (t + phase) / 32 - 20; if (fall) v = -v;
        la = v; lb = v + ofs_b; arm = t >= 64;
        second = (t & 4) != 0; if ((t & 7) == 0) ridx = ridx + 1;
        if (v == 0 && cross_t < 0) begin cross_t = t; pidx = ridx; cross_second = second; end
      end
      if (pev == 1 && pev_ok) ok = ok + 1;
      else begin bad = bad + 1; $display("BAD packed ofs_b %0d fall %0d phase %0d: %0d events", ofs_b, fall, phase, pev); end
    end
  endtask

  integer seg, wave, slope, srcsel, evcount, delay, nforced, ev_t;
  integer sum_a, sum_b;      // one signal period of each lane: 16 x its mean
  integer exp_forced_after;  // clocks from the event to the forced one of the auto timeout
  integer exp_events;        // events the row waits for
  integer n_wrong;           // events that are not the expected one
  integer n_forced_lane0;    // forced events with lane 0
  reg [6:0] exp_hits;        // the levels of `probe` that give an event (`hits`)
  reg [15:0] wait_source_on; // trig_seen before the source goes off

  // phase H: time in the scale of the mean block (2^8 clocks here = 33.6 ms). A triangle of +-30 codes, period 32
  // clocks and mean 0 on top of `base`, continuous over the rows (its phase is the clock count T)
  integer base, n_off, n_after, mean_min, mean_max, mean_now;
  reg signed [7:0] taken [0:255];       // sample of each beat index
  task tri_beat;
    begin
      @(negedge clk); la = base + ((T & 16) ? 30 - 4 * (T & 15) : -30 + 4 * (T & 15)); lb = la; ridx = ridx + 1;
      taken[ridx & 255] = la; mean_now = $signed(status[31:16]);
    end
  endtask
  // a front-end change from -50 to 50, a Single at the end of its settling time, and a change back before the long
  // means start again
  task front_end_step(input integer delay);
    begin
      base = -50; for (t = 0; t < delay; t = t + 1) tri_beat;
      n_off = 0; evcount = 0; n_wrong = 0;
      for (t = 0; t < 2400; t = t + 1) begin
        fe_changed = t == 0;
        base = 50 - $rtoi(100.0 * $exp(-t / 331.0) + 0.5);     // within 1 code after 200 ms
        tri_beat;
        // the old mean holds until the first block after the change is complete
        if (t > 1 && (mean_now < -51 * 256 || mean_now > 51 * 256 || (t < 256 && mean_now !== -50 * 256))) n_off = n_off + 1;
        if (ev) begin
          evcount = evcount + 1;
          if (forced || taken[tidx & 255] < 48 || taken[tidx & 255] > 52) begin
            n_wrong = n_wrong + 1; $display("INFO front-end step delay %0d: event at the sample %0d", delay, taken[tidx & 255]);
          end
        end
        arm = t >= 1907 && t < 2100;                            // 250 ms
      end
      if (evcount !== 1 || n_wrong !== 0) begin
        bad = bad + 1; $display("BAD front-end step Single delay %0d: %0d events, %0d at a wrong level", delay, evcount, n_wrong);
      end else ok = ok + 1;
      n_after = 0;
      for (t = 0; t < 10000; t = t + 1) begin
        fe_changed = t == 0;
        base = t < 2800 ? 50 - t * 100 / 2800 : -50;            // 370 ms
        tri_beat;
        if (t > 1 && (mean_now < -51 * 256 || mean_now > 51 * 256)) n_off = n_off + 1;
        if (t > 3400 && mean_now !== -50 * 256) n_after = n_after + 1;
      end
      if (n_off !== 0) begin
        bad = bad + 1; $display("BAD front-end step mean outside the move delay %0d: %0d clocks", delay, n_off);
      end else ok = ok + 1;
      if (n_after !== 0) begin
        bad = bad + 1; $display("BAD front-end step first long mean delay %0d: %0d clocks", delay, n_after);
      end else ok = ok + 1;
    end
  endtask

  initial begin
    // ---- phase B: relative levels; period-16 signals with one -128 sample (state resync), constant means. Every
    // segment starts with 700 clocks without compare, in which model and trigger reach the same state --------
    for (seg = 0; seg < 12; seg = seg + 1) begin
      check = 0; arm = 0; arm_left = 0;
      @(negedge clk);
      cfg(seg & 1, (seg >> 1) & 1, 1); `F_TRIG_LEVEL_MODE = 1;
      `F_TRIG_HI_CH1 = 10 + (seg & 3); `F_TRIG_LO_CH1 = -10; `F_TRIG_HI_CH2 = 7; `F_TRIG_LO_CH2 = -12 + (seg & 3);
      single = seg % 3 == 2; slope = 3 + seg;
      for (t = 0; t < 1400; t = t + 1) begin
        if (t == 700) check = 1;
        if (t >= 700) arm_step;
        k = t % 16;
        beat(k == 0 ? -128 : (k * slope) % 90 - 20 + seg, k == 0 ? -128 : 40 - (k * 5 + seg) % 70);
        if (t == 650) begin   // model means = the period-16 average, compared with trig_mean_ch1 / trig_mean_ch2
          sum_a = 0; sum_b = 0;
          for (i = 0; i < 16; i = i + 1) begin
            sum_a = sum_a + (i == 0 ? -128 : (i * slope) % 90 - 20 + seg);
            sum_b = sum_b + (i == 0 ? -128 : 40 - (i * 5 + seg) % 70);
          end
          mean_a = sum_a >>> 4; mean_b = sum_b >>> 4;   // integer part (floor): the relative-level model
          if (status[31:16] !== ((sum_a * 16) & 16'hffff) || status[47:32] !== ((sum_b * 16) & 16'hffff)) begin   // 8 fraction bits
            bad = bad + 1; $display("BAD mean %h %h exp %0d %0d (x16)", status[31:16], status[47:32], sum_a, sum_b);
          end else ok = ok + 1;
        end
      end
    end
    check = 0; arm = 0; `F_TRIG_LEVEL_MODE = 0; mean_a = 0; mean_b = 0; single = 0;
    // ---- phase B2: the 16-bit mean read (8 integer + 8 fractional bits = sum * 16 over the 16-clock
    // period) on unclipped signals: full-scale constants (B15 = sign: 0x7F00 / 0x8000), fractions +-0.5, a ramp,
    // one-sample outliers, and a pseudo-random period; no event model (check 0), read after two mean periods ---------
    for (seg = 0; seg < 8; seg = seg + 1) begin
      check = 0; arm = 0; arm_left = 0;
      @(negedge clk);
      cfg(0, 0, 1); `F_TRIG_LEVEL_MODE = 0;
      for (t = 0; t < 700; t = t + 1) begin
        beat(pat(seg, t % 16, 0), pat(seg, t % 16, 1));
        if (t == 600) begin
          sum_a = 0; sum_b = 0;
          for (i = 0; i < 16; i = i + 1) begin sum_a = sum_a + pat(seg, i, 0); sum_b = sum_b + pat(seg, i, 1); end
          if (status[31:16] !== ((sum_a * 16) & 16'hffff) || status[47:32] !== ((sum_b * 16) & 16'hffff)) begin
            bad = bad + 1; $display("BAD mean16 seg %0d %h %h exp %h %h", seg, status[31:16], status[47:32],
                                    (sum_a * 16) & 16'hffff, (sum_b * 16) & 16'hffff);
          end else ok = ok + 1;
        end
      end
    end
    flat(600);   // quiet for more than the 2^9-clock auto timeout: phase C starts without a recent real edge
    // ---- phase C: auto (sweep 0), source CH2 = group b, levels hi/lo_ch2, src channel = ch_enable bit 1 -----------
    @(negedge clk); cfg(1, 0, 0); `F_TRIG_HI_CH2 = 100; `F_TRIG_LO_CH2 = 90; `F_TRIG_HI_CH1 = 127; `F_TRIG_LO_CH1 = 127; `F_CH_ENABLE = 0;
    for (seg = 0; seg < 3; seg = seg + 1) begin   // 0: src off -> tick forces; 1: on + edges -> real events only;
                                                  // 2: on, no edges > timeout -> forces again
      if (seg == 1) `F_CH_ENABLE = 2;
      evcount = 0; nforced = 0; delay = 0;
      if (seg == 2) for (t = 0; t < 700; t = t + 1) beat(0, 0);
      if (seg == 1) for (t = 0; t < 100; t = t + 1) beat(0, (t % 32) < 16 ? 110 : 0);   // real edges before arming
      for (j = 0; j < 8; j = j + 1) begin
        @(negedge clk); arm = 1;
        for (t = 0; t < 150; t = t + 1) begin
          if (seg == 1) beat(0, (t % 32) < 16 ? 110 : 0); else beat(0, 0);
          if (ev) begin evcount = evcount + 1; nforced = nforced + forced; if (t > delay) delay = t; end
        end
        @(negedge clk); arm = 0; beat(0, 0);
      end
      $display("INFO auto seg %0d events %0d forced %0d max delay %0d", seg, evcount, nforced, delay);
      if ((seg == 0 || seg == 2) && (evcount != 8 || nforced != 8 || delay > 70)) begin bad = bad + 1; $display("BAD auto seg %0d", seg); end
      else if (seg == 1 && (evcount != 8 || nforced != 0)) begin bad = bad + 1; $display("BAD auto seg 1 (edges)"); end
      else ok = ok + 1;
    end
    // the source goes off 20 clocks after a real event, long before the timeout: the next tick forces
    // all the same. trig_seen with the source still on: the timeout has not run out
    for (t = 0; t < 8; t = t + 1) beat(0, 0);
    arm = 1; evcount = 0; nforced = 0; delay = 0;
    beat(0, 110);
    for (t = 0; t < 20; t = t + 1) beat(0, 0);
    wait_source_on = trig_seen;
    @(negedge clk); arm = 0; `F_CH_ENABLE = 0;
    @(negedge clk); arm = 1;
    for (t = 0; t < 150; t = t + 1) begin
      beat(0, 0);
      if (ev) begin evcount = evcount + 1; nforced = nforced + forced; if (t > delay) delay = t; end
    end
    if (wait_source_on !== 1 || evcount !== 1 || nforced !== 1 || delay > 70) begin
      bad = bad + 1;
      $display("BAD source off within the timeout: trig_seen %0d before, %0d events, %0d forced, delay %0d",
               wait_source_on, evcount, nforced, delay);
    end else ok = ok + 1;
    @(negedge clk); arm = 0; `F_CH_ENABLE = 2;
    // the timeout is counted in ticks: event at four places of the tick period (tb_time when its edge is driven: 28, and
    // 59 .. 61 = one clock before a tick, on it, one after). The first forced event comes at the 9th tick (2^9 / 2^6 + 1)
    // that is later than the event, trig_seen falls at the 8th, 65 clocks before it (64 and one register)
    for (k = 0; k < 4; k = k + 1) begin
      arm = 0; for (t = 0; t < 8; t = t + 1) beat(0, 0);
      while (tb_time[5:0] != (k == 0 ? 28 : 58 + k)) beat(0, 0);
      lb = 110; ev_t = T + `REF_LATENCY; delay = 0;
      exp_forced_after = k == 0 ? 545 : (k == 1 ? 514 : (k == 2 ? 577 : 576));
      for (t = 0; t < 700 && !ev; t = t + 1) begin
        beat(0, 110); if (t == 10) arm = 1;
        if (t > 10 && trig_seen === 0 && delay == 0) delay = T - ev_t;
      end
      if (!ev || !forced || T - ev_t !== exp_forced_after || delay !== exp_forced_after - 65) begin
        bad = bad + 1;
        $display("BAD auto timeout k %0d: forced after %0d exp %0d, trig_seen low after %0d exp %0d",
                 k, T - ev_t, exp_forced_after, delay, exp_forced_after - 65);
      end else ok = ok + 1;
    end
    // ---- phase D: normal mode, cmd_force, one event per arm, trig_seen --------------------------------------------
    arm = 0; beat(0, 0);                             // the timeout loop above used up the event of its arm
    @(negedge clk); cfg(1, 0, 1); `F_CH_ENABLE = 3; arm = 1;
    for (t = 0; t < 20; t = t + 1) beat(0, 0);
    // trig_seen = the source channel enable while a real edge came within the timeout (power-up counts), else 0
    if (trig_seen !== 0) begin bad = bad + 1; $display("BAD trig_seen timed out %h", trig_seen); end else ok = ok + 1;
    evcount = 0;
    for (j = 0; j < 3; j = j + 1) begin
      @(negedge clk); cmd[`C_CMD_FORCE] = 1; @(negedge clk); cmd[`C_CMD_FORCE] = 0;
      for (t = 0; t < 10; t = t + 1) begin beat(0, 0); if (ev) begin evcount = evcount + 1; if (!forced) begin bad = bad + 1; $display("BAD force not forced"); end end end
    end
    if (evcount !== 1) begin bad = bad + 1; $display("BAD force events %0d (exp 1 per arm)", evcount); end else ok = ok + 1;
    if (trig_seen !== 0) begin bad = bad + 1; $display("BAD trig_seen after forced event %h", trig_seen); end else ok = ok + 1;
    for (t = 0; t < `REF_LATENCY + 2; t = t + 1) beat(0, 110);                                     // real rising edge (HI2 100)
    if (trig_seen !== 1) begin bad = bad + 1; $display("BAD trig_seen after edge %h", trig_seen); end else ok = ok + 1;
    @(negedge clk); arm = 0; @(negedge clk); arm = 1; beat(0, 110); beat(0, 110);
    if (trig_seen !== 1) begin bad = bad + 1; $display("BAD trig_seen after re-arm %h", trig_seen); end else ok = ok + 1;
    // the status holds the enable of the source channel only: source CH2, then CH1 (the edge above is still recent)
    @(negedge clk); `F_CH_ENABLE = 1; beat(0, 110);
    if (trig_seen !== 0) begin bad = bad + 1; $display("BAD trig_seen CH1 only, source CH2 %h", trig_seen); end else ok = ok + 1;
    @(negedge clk); `F_CH_ENABLE = 2; beat(0, 110);
    if (trig_seen !== 1) begin bad = bad + 1; $display("BAD trig_seen CH2 only, source CH2 %h", trig_seen); end else ok = ok + 1;
    @(negedge clk); cfg(0, 0, 1); `F_CH_ENABLE = 1; beat(0, 110); beat(0, 110);
    if (trig_seen !== 1) begin bad = bad + 1; $display("BAD trig_seen CH1 only, source CH1 %h", trig_seen); end else ok = ok + 1;
    @(negedge clk); cfg(1, 0, 1); `F_CH_ENABLE = 3;
    for (t = 0; t < 600; t = t + 1) beat(0, 110);                                   // no edge > timeout 2^9
    if (trig_seen !== 0) begin bad = bad + 1; $display("BAD trig_seen after timeout %h", trig_seen); end else ok = ok + 1;
    // auto sweep ignores cmd_force: a real edge just came, so no tick forces an event either
    @(negedge clk); arm = 0; cfg(1, 0, 1);
    for (t = 0; t < 8; t = t + 1) beat(0, 0);
    for (t = 0; t < 8; t = t + 1) beat(0, 110);
    @(negedge clk); cfg(1, 0, 0); @(negedge clk); arm = 1;
    @(negedge clk); cmd[`C_CMD_FORCE] = 1; @(negedge clk); cmd[`C_CMD_FORCE] = 0; evcount = 0;
    for (t = 0; t < 30; t = t + 1) begin beat(0, 110); if (ev) evcount = evcount + 1; end
    if (evcount !== 0) begin bad = bad + 1; $display("BAD force in auto: %0d events", evcount); end else ok = ok + 1;
    // sweep 2 (single) is no auto sweep: timed out, two ticks and more force nothing, cmd_force does
    @(negedge clk); arm = 0; for (t = 0; t < 600; t = t + 1) beat(0, 110);
    @(negedge clk); cfg(1, 0, 2); for (t = 0; t < 4; t = t + 1) beat(0, 110);
    arm = 1; evcount = 0;
    for (t = 0; t < 150; t = t + 1) begin beat(0, 110); if (ev) evcount = evcount + 1; end
    if (evcount !== 0) begin bad = bad + 1; $display("BAD sweep 2: %0d events without a signal", evcount); end else ok = ok + 1;
    @(negedge clk); cmd[`C_CMD_FORCE] = 1; @(negedge clk); cmd[`C_CMD_FORCE] = 0; evcount = 0; nforced = 0;
    for (t = 0; t < 10; t = t + 1) begin beat(0, 110); if (ev) begin evcount = evcount + 1; nforced = nforced + forced; end end
    if (evcount !== 1 || nforced !== 1) begin bad = bad + 1; $display("BAD sweep 2: cmd_force gave %0d events, %0d forced", evcount, nforced); end
    else ok = ok + 1;
    @(negedge clk); arm = 0;
    // source selection: firmware source 0 = CH1 = lane a with trig_hi_ch1 / trig_lo_ch1, source 1 = CH2 = lane b with trig_hi_ch2 / trig_lo_ch2. Per
    // source: edges on the other channel over its own level fire nothing, edges on the source fire (one event per arm)
    for (k = 0; k < 2; k = k + 1) begin
      @(negedge clk); cfg(k, 0, 1); `F_TRIG_HI_CH1 = 20; `F_TRIG_LO_CH1 = 10; `F_TRIG_HI_CH2 = 60; `F_TRIG_LO_CH2 = 50; `F_CH_ENABLE = 3; `F_TRIG_LEVEL_MODE = 0;
      single = 0; arm = 0; flat(8); @(negedge clk); arm = 1; evcount = 0;
      for (t = 0; t < 64; t = t + 1) begin
        if (k) beat((t % 16) < 8 ? 80 : -80, 0); else beat(0, (t % 16) < 8 ? 80 : -80);
        if (ev) evcount = evcount + 1;
      end
      if (evcount != 0) begin bad = bad + 1; $display("BAD source select: src %0d fired on the other channel (%0d)", k, evcount); end else ok = ok + 1;
      for (t = 0; t < 64; t = t + 1) begin
        if (k) beat(0, (t % 16) < 8 ? 80 : -80); else beat((t % 16) < 8 ? 40 : -40, 0);
        if (ev) evcount = evcount + 1;
      end
      if (evcount == 0) begin bad = bad + 1; $display("BAD source select: src %0d never fired on its channel", k); end else ok = ok + 1;
      @(negedge clk); arm = 0;
    end
    // ---- phase E: the auto timeout and 0x0E trig_seen follow the QUALIFIED event, not the raw edge ------
    // pulse width "> 1000" on 16-clock pulses (raw edges every 16 clocks, none qualifies): auto forces, trig_seen 0;
    // "< 1000": every pulse qualifies: real events only, trig_seen 1.
    for (k = 0; k < 2; k = k + 1) begin
      @(negedge clk); arm = 0; cfg(1, 0, 0); `F_TRIG_HI_CH2 = 100; `F_TRIG_LO_CH2 = 90; `F_CH_ENABLE = 2; `F_TRIG_LEVEL_MODE = 0;
      `F_TRIG_TYPE = k ? 4'b1001 : 4'b0001; `F_TRIG_TIME = 1000; single = 0;
      for (t = 0; t < 700; t = t + 1) beat(0, (t % 32) < 16 ? 110 : 0);
      if (trig_seen !== (k ? 1 : 0)) begin bad = bad + 1; $display("BAD trig_seen %h type %0d", trig_seen, `F_TRIG_TYPE); end else ok = ok + 1;
      evcount = 0; nforced = 0;
      for (j = 0; j < 8; j = j + 1) begin
        @(negedge clk); arm = 1;
        for (t = 0; t < 150; t = t + 1) begin beat(0, (t % 32) < 16 ? 110 : 0); if (ev) begin evcount = evcount + 1; nforced = nforced + forced; end end
        @(negedge clk); arm = 0; beat(0, 0);
      end
      $display("INFO auto qualified k %0d events %0d forced %0d", k, evcount, nforced);
      if (evcount != 8 || nforced != (k ? 0 : 8)) begin bad = bad + 1; $display("BAD auto qualified k %0d", k); end else ok = ok + 1;
    end
    // relative levels saturate for every type. Constant lanes 120 / -120 give
    // means 120 / -120 (period 2^8 in the tb build).
    @(negedge clk); arm = 0; cfg(0, 0, 1); `F_TRIG_LEVEL_MODE = 1; `F_TRIG_TIME = 0; single = 0;
    `F_TRIG_HI_CH1 = 100; `F_TRIG_LO_CH1 = 90; `F_TRIG_HI_CH2 = -100; `F_TRIG_LO_CH2 = -110;
    for (t = 0; t < 600; t = t + 1) beat(120, -120);
    // Each row probes a threshold with the codes next to it; the expected hits are written down.
    for (k = 0; k < 4; k = k + 1) begin
      @(negedge clk); `F_TRIG_SOURCE = k & 1; `F_TRIG_TYPE = (k & 2) ? 5 : 0;
      case (k)
        0: begin probe(-128, -37, -36, 126, 127, 126, 127); exp_hits = 7'b1010000; end   // edge: 220 / 210, both 127
        1: begin probe(127, 31, 36, 31, -128, -127, -128); exp_hits = 0; end       // edge: -220 / -230, both -128: always high
        2: begin probe(-128, -41, -36, -41, 127, 126, 127); exp_hits = 0; end            // window: both 127, no band (wrapped: -36 / -46)
        default: begin probe(127, 31, 36, 31, -128, -127, -128); exp_hits = 0; end       // window: both -128, no band
      endcase
      if (hits !== exp_hits) begin bad = bad + 1; $display("BAD thresholds k %0d hits %b exp %b", k, hits, exp_hits); end
      else ok = ok + 1;
    end
    // relative sums just outside the 8-bit range on the timed types: 128 -> 127 (CH1, mean 120), -129 -> -128 (CH2,
    // mean -120). An 8-bit wrap reads 128 as -128 and -129 as 127.
    for (k = 0; k < 4; k = k + 1) begin
      @(negedge clk); `F_TRIG_TIME = (k == 3) ? 2 : 0; `F_TRIG_TYPE = (k == 3) ? 4 : 1;   // slope "> 2" / pulse "> 0"
      case (k)
        // 127 / 128 -> 127: only 127 is high, 126 ends the pulse
        0: begin cfg(0, 0, 1); `F_TRIG_HI_CH1 = 7; `F_TRIG_LO_CH1 = 8; probe(-128, 126, -128, 127, 126, -128, -128); exp_hits = 7'b0010000; end
        // -100 / -129 -> -128: -110 holds the pulse, -128 ends it
        1: begin cfg(1, 0, 1); `F_TRIG_HI_CH2 = 20; `F_TRIG_LO_CH2 = -9; probe(-128, 0, -110, -128, -110, 0, -128); exp_hits = 7'b1001000; end
        // falling, 128 -> 127 / 100: 126 holds the low pulse, 127 ends it; 101 does not start one, 100 does
        2: begin cfg(0, 1, 1); `F_TRIG_HI_CH1 = 8; `F_TRIG_LO_CH1 = -20; probe(127, 100, 126, 127, 101, 100, 127); exp_hits = 7'b1001000; end
        // rising slope, -100 / -128: the ramp over -110 is slow enough; the direct jump takes no time
        default: begin cfg(1, 0, 1); `F_TRIG_HI_CH2 = 20; `F_TRIG_LO_CH2 = -9; probe(-128, -110, 0, -128, 0, -110, 0); exp_hits = 7'b0000100; end
      endcase
      if (hits !== exp_hits) begin bad = bad + 1; $display("BAD saturation k %0d hits %b exp %b", k, hits, exp_hits); end
      else ok = ok + 1;
    end
    // serial type at relative levels, source CH1 / CH2: each line has the mean of its own channel. I2C, the two bits 1 0.
    // Data line at rest 40 (levels 0 / -30 -> 40 / 10, low 0), clock line at rest -20 (0 / -40 -> -20 / -60, low -80)
    for (k = 0; k < 2; k = k + 1) begin
      @(negedge clk); arm = 0; cfg(k, 1, 1); `F_TRIG_LEVEL_MODE = 1; `F_TRIG_TYPE = 6; `F_TRIG_TIME = 0;
      `F_SER_CFG = 65; `F_SER_PATTERN = 2; `F_SER_MASK = 3;
      `F_TRIG_HI_CH1 = 0; `F_TRIG_LO_CH1 = k ? -40 : -30; `F_TRIG_HI_CH2 = 0; `F_TRIG_LO_CH2 = k ? -30 : -40;
      for (t = 0; t < 600; t = t + 1) beat(k ? -20 : 40, k ? 40 : -20);
      while (tb_time != 8) beat(k ? -20 : 40, k ? 40 : -20);        // the means hold for the row, as in `probe`
      evcount = 0; n_wrong = 0;
      for (t = 0; t < 40; t = t + 1) begin
        @(negedge clk);
        if (ev) begin evcount = evcount + 1; if (forced || lane || tidx !== pidx) n_wrong = n_wrong + 1; end
        // rest 0-3, START 4 (the data falls), clock low 8-13, bit 1 at 14, clock low 18-23, bit 0 at 24 = the last sample
        i = (t < 4 || (t >= 11 && t < 21)) ? 40 : 0;                                            // data line
        j = (t < 8 || (t >= 14 && t < 18) || (t >= 24 && t < 28)) ? -20 : -80;                  // clock line
        la = k ? j : i; lb = k ? i : j; ridx = ridx + 1; if (t == 24) pidx = ridx;
        arm = 1;
      end
      if (evcount !== 1 || n_wrong !== 0) begin
        bad = bad + 1; $display("BAD relative serial source %0d: %0d events, %0d at a wrong place", k, evcount, n_wrong);
      end else ok = ok + 1;
    end
    // a write of level_mode on DC levels, no record: lanes at 40 for good (the means are 40), edge rising, armed. Absolute
    // levels 20 / 10 hold the state high, relative ones 60 / 50 make it low: every write moves the state, and the one back to
    // the absolute levels would be a rising edge made by the write alone. No event may come from the writes; a real
    // edge afterwards still gives one.
    @(negedge clk); arm = 0; cfg(0, 0, 1); `F_TRIG_LEVEL_MODE = 0; `F_TRIG_TYPE = 0; `F_TRIG_HOLDOFF = 0; `F_TRIG_TIME = 0; single = 0;
    `F_TRIG_HI_CH1 = 20; `F_TRIG_LO_CH1 = 10;
    for (t = 0; t < 700; t = t + 1) beat(40, 40);
    @(negedge clk); arm = 1; evcount = 0;
    for (k = 0; k < 6; k = k + 1) begin
      for (t = 0; t < 12; t = t + 1) begin beat(40, 40); if (ev) evcount = evcount + 1; end
      @(negedge clk); `F_TRIG_LEVEL_MODE = k[0] ? 0 : 1;
      if (ev) evcount = evcount + 1;
    end
    for (t = 0; t < 12; t = t + 1) begin beat(40, 40); if (ev) evcount = evcount + 1; end
    if (evcount !== 0 || `F_TRIG_LEVEL_MODE !== 0) begin bad = bad + 1; $display("BAD level_mode write on DC levels: %0d events", evcount); end else ok = ok + 1;
    @(negedge clk); arm = 0; for (t = 0; t < 12; t = t + 1) beat(-100, -100);
    @(negedge clk); arm = 1; evcount = 0;
    for (t = 0; t < 12; t = t + 1) begin beat(40, 40); if (ev) evcount = evcount + 1; end
    if (evcount !== 1) begin bad = bad + 1; $display("BAD edge after the level_mode writes: %0d events", evcount); end else ok = ok + 1;
    // ---- phase F: holdoff H = 0, 1, 2, 2^20 clocks. SINGLE (-100, 100): a rising edge every clock; re-arm at
    // once after each event: the gap between two real events = H + 2 clocks (2 = the shortest re-arm: H = 0 is no holdoff)
    @(negedge clk); arm = 0; cfg(0, 0, 1); `F_TRIG_LEVEL_MODE = 0; `F_TRIG_TYPE = 0; `F_TRIG_HI_CH1 = 0; `F_TRIG_LO_CH1 = -10;
    single = 1;
    for (k = 0; k < (LONG ? 4 : 3); k = k + 1) begin
      @(negedge clk); arm = 0; `F_TRIG_HOLDOFF = k == 3 ? 32'h100000 : k;
      for (t = 0; t < 8; t = t + 1) beat(-100, 100);
      exp_events = (k == 3) ? 1 : 4; j = 0; ev_t = 0;           // ev_t = clock of the last event (2^20: the gap is measured after the force row)
      @(negedge clk); arm = 1;
      for (t = 0; j < exp_events && t < 3 * (32'h100000 + 8); t = t + 1) begin
        beat(-100, 100);
        if (ev) begin
          if (forced) begin bad = bad + 1; $display("BAD forced event H %0d", `F_TRIG_HOLDOFF); end
          if (j > 0 && T - ev_t !== ((k == 3) ? 32'h100002 : k + 2)) begin
            bad = bad + 1; $display("BAD holdoff %0d gap %0d", `F_TRIG_HOLDOFF, T - ev_t);
          end else if (j > 0) ok = ok + 1;
          ev_t = T; j = j + 1; arm = 0; @(negedge clk); arm = 1; la = -100; lb = 100;
        end
      end
      if (j != exp_events) begin bad = bad + 1; $display("BAD holdoff %0d: %0d events", `F_TRIG_HOLDOFF, j); end
      // forced events are not gated (H = 2^20): right after the last real event a cmd_force fires 2 clocks after it
      @(negedge clk); arm = 0; `F_TRIG_SWEEP = 1; @(negedge clk); arm = 1; cmd[`C_CMD_FORCE] = 1; @(negedge clk); cmd[`C_CMD_FORCE] = 0;
      evcount = 0; nforced = 0;
      for (t = 0; t < 4; t = t + 1) begin beat(-100, 100); if (ev) begin evcount = evcount + 1; nforced = nforced + forced; end end
      if (k == 3 && (evcount != 1 || nforced != 1)) begin bad = bad + 1; $display("BAD force under holdoff %0d: %0d events %0d forced", `F_TRIG_HOLDOFF, evcount, nforced); end
      else if (k == 3) ok = ok + 1;
      if (k == 3) begin   // the force did not reload the holdoff: the next real event still waits for 2^20 + 2 after s0
        @(negedge clk); arm = 0; @(negedge clk); arm = 1;
        for (t = 0; t < 32'h100010 && !ev; t = t + 1) beat(-100, 100);
        if (!ev || forced || T - ev_t !== 32'h100002) begin bad = bad + 1; $display("BAD after force gap %0d", T - ev_t); end else ok = ok + 1;
      end
    end
    arm = 0; `F_TRIG_HOLDOFF = 0; `F_TRIG_TYPE = 0;
    // ---- phase G: packed SINGLE. Group b one code ahead of group a (it reaches the level 32 clocks earlier), then equal
    // groups; each crossing in both intervals of an element ------------------------------------------------------
    single = 1; packed = 1;
    for (k = 0; k < 8; k = k + 1) packed_ramp(1, 0, k);
    for (k = 0; k < 8; k = k + 1) packed_ramp(-1, 1, k);
    for (k = 0; k < 8; k = k + 1) packed_ramp(0, 0, k);
    // a forced event has lane 0 also in the second interval
    @(negedge clk); arm = 0; second = 1; for (t = 0; t < 16; t = t + 1) beat(-100, -100);
    arm = 1; beat(-100, -100); cmd[`C_CMD_FORCE] = 1; beat(-100, -100); cmd[`C_CMD_FORCE] = 0; evcount = 0; n_forced_lane0 = 0;
    for (t = 0; t < 10; t = t + 1) begin
      beat(-100, -100);
      if (ev) begin evcount = evcount + 1; n_forced_lane0 = n_forced_lane0 + (forced && !lane); end
    end
    if (evcount !== 1 || n_forced_lane0 !== 1) begin
      bad = bad + 1; $display("BAD packed force: %0d events, %0d forced with lane 0", evcount, n_forced_lane0);
    end
    else ok = ok + 1;
    single = 0; packed = 0; second = 0; arm = 0;
    // ---- phase H: length of the mean. A sine of 50 Hz in the scale of the block (152.6 clocks), 50 codes high: a mean
    // over one block moves by 16 codes, one over 8 blocks by less than 3. CH2 steps from 20 to 60 with no front-end
    // change: its mean follows within two long periods
    fe_changed = 0; mean_min = 32767; mean_max = -32768;
    for (t = 0; t < 30000; t = t + 1) begin
      beat($rtoi(50.0 * $sin(6.283185307 * 50.0 * 0.033554432 * t / 256.0) + 100.5) - 100, t < 8000 ? 20 : 60);
      mean_now = $signed(status[31:16]);
      if (t > 6000 && mean_now < mean_min) mean_min = mean_now;
      if (t > 6000 && mean_now > mean_max) mean_max = mean_now;
      if (t == 7900) wave = $signed(status[47:32]);
    end
    if (mean_max - mean_min > 3 * 256) begin
      bad = bad + 1; $display("BAD sine mean moves by %0d / 256 codes", mean_max - mean_min);
    end else ok = ok + 1;
    if (wave !== 20 * 256 || $signed(status[47:32]) !== 60 * 256) begin
      bad = bad + 1; $display("BAD input step mean %0d then %0d (x256)", wave, $signed(status[47:32]));
    end else ok = ok + 1;
    @(negedge clk); cfg(0, 0, 1); `F_TRIG_LEVEL_MODE = 1; `F_TRIG_TYPE = 0; `F_TRIG_HOLDOFF = 0; `F_TRIG_TIME = 0;
    `F_TRIG_HI_CH1 = 0; `F_TRIG_LO_CH1 = -6;
    // the long sum holds one block to all of them when the change comes
    for (k = 0; k < 4; k = k + 1) front_end_step(k == 0 ? 4400 : k * 600);
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
endmodule
