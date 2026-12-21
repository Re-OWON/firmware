// stats block tb (docs/37 §4): the emitted `stats` on a raw stream of squares with known periods.
// Window rule (docs/37 §1): events after the first one in a 2^23-clock window, ticks first -> last event, so
// ticks = k * P exactly and k = floor(2^23 / P) or one less (P = period in clocks). Phase 1 DUAL (CH1 P=1000 +-50,
// CH2 P=1250 +-30), phase 2 SINGLE (CH1 period 1600 samples = 800 clocks, CH2 none -> frequency 0 / 0).
// Every read-back (8 rows: events / ticks of both channels) is the last cmd_stats_snap (task snap = one cmd.stats_snap
// clock); checked after two full windows of each phase. One line per failure ("BAD").
// The extremes rows (0xF0-0xF3 / 0xF8-0xFB) and the scan setting (their tick copy) are gone in map_rev 7 (no MCU reader,
// ARCH-REVIEW-2 W11b); their checks went with them. The block has no settings.
// Rows: (a) before the first strobe every row reads 0 (boot); phase 1 (DUAL); (c) no strobe over two windows while the
// stream switches DUAL -> SINGLE: every row bit-identical; (d) the next strobe shows phase 2; back to DUAL: the next
// strobes show the DUAL period again. (e) CH1 / CH2 periods swap at every window end (A: 1000 / 1250, B: 1250 / 1000):
// each of 12 strobes spread over 4 windows shows both channels from one window (A for both or B for both, ticks =
// events x P), A and B both seen.
// The tb drives the block's commands (fields.vh from fpga/verify/native/mk_fields_vh.py stats).
`timescale 1ns/1ps
`include "fields.vh"
module tb_stats;
  reg clk = 0, single = 0; reg [7:0] l0 = 0, l1 = 0;
  reg [`CMD_W-1:0] cmd = 0;
  wire [`STATUS_W-1:0] status;
  reg [21:0] tb_time = 0;  // shared timebase (fpga/hds307s/top.py "timebase"): free-running since power-up
  always @(posedge clk) tb_time <= tb_time + 1'b1;
  stats dut(.clk(clk), .rst(1'b0), .raw__beat({single, l1, l0, 17'd0}), .cmd(cmd), .timebase(tb_time), .status(status));
  always #4 clk = ~clk;
  integer ok = 0, bad = 0, cyc = 0;
  // (e) alternating periods: from the first window end after `alt_req`, each window end swaps the CH1 / CH2 periods;
  // the waveform restarts low at the window end (first rise P/2 later: no edge near the window end)
  // tb_odd = the block's odd_tick after its power-up tick (timebase 0 at the first clock, not seen as a wrap here)
  reg alt_req = 0, alt_on = 0, alt_b = 0, tb_odd = 1; integer wstart = 0, p0, p1;
  // tb row index i: 0-7 = events CH1 lo/hi, events CH2 lo/hi, ticks CH1 lo/hi, ticks CH2 lo/hi -> its word n of the
  // packed status = rows 0xF4-0xF7, 0xFC-0xFF in address order (regmap_v3.STATUS_FIELDS: per channel events hi, lo,
  // ticks hi, lo)
  function integer row_of(input integer i);
    case (i)
      0: row_of = 1;  1: row_of = 0;  2: row_of = 5;  3: row_of = 4;  4: row_of = 3;  5: row_of = 2;  6: row_of = 7;
      default: row_of = 6;
    endcase
  endfunction
  function [15:0] r(input integer i); r = status[16 * row_of(i) +: 16]; endfunction
  task chk(input integer i, input integer exp);
    begin if (r(i) !== exp[15:0]) begin bad = bad + 1; $display("BAD reg idx %0d got %h exp %h", i, r(i), exp[15:0]); end
      else ok = ok + 1; end
  endtask
  always @(posedge clk) begin
    cyc <= cyc + 1; #1;
    if (tb_time == 0) begin                                  // a tick (the block's tick follows one clock later)
      if (tb_odd && (alt_req || alt_on)) begin alt_on = 1; alt_b = ~alt_b; wstart = cyc; end   // a window end
      tb_odd = ~tb_odd;
    end
    if (alt_on) begin
      p0 = alt_b ? 1250 : 1000; p1 = alt_b ? 1000 : 1250;
      l0 = ((cyc - wstart) % p0) < p0 / 2 ? -50 : 50; l1 = ((cyc - wstart) % p1) < p1 / 2 ? -30 : 30;
    end
    else if (!single) begin l0 = (cyc % 1000) < 500 ? 50 : -50; l1 = (cyc % 1250) < 625 ? 30 : -30; end
    else begin l0 = ((2 * cyc) % 1600) < 800 ? 40 : -40; l1 = ((2 * cyc + 1) % 1600) < 800 ? 40 : -40; end
  end
  task snap; begin @(posedge clk) cmd[`C_CMD_STATS_SNAP] <= 1; @(posedge clk) cmd[`C_CMD_STATS_SNAP] <= 0; repeat (3) @(posedge clk); #2; end endtask
  task two_windows; begin repeat (2 * 8388608 + 16) @(posedge clk); #2; end endtask
  task chk_freq(input integer ch, input integer p);
    integer k, t, kmax; begin k = {r(2 * ch + 1), r(2 * ch)}; t = {r(5 + 2 * ch), r(4 + 2 * ch)};
      kmax = p ? 8388608 / p : 0;
      if (p == 0) begin
        if (k !== 0 || t !== 0) begin bad = bad + 1; $display("BAD ch%0d no signal: events %0d ticks %0d exp 0 / 0", ch + 1, k, t); end
        else ok = ok + 1; end
      else if (t !== k * p || k < kmax - 1 || k > kmax) begin bad = bad + 1;
        $display("BAD ch%0d P=%0d events %0d ticks %0d exp ticks = events x P, events %0d..%0d", ch + 1, p, k, t, kmax - 1, kmax); end
      else ok = ok + 1;
      $display("INFO ch%0d P=%0d events=%0d ticks=%0d", ch + 1, p, k, t); end
  endtask
  function freq_is(input integer ch, input integer p);    // (events, ticks) of channel ch = one window at period p
    integer k, t, kmax; begin k = {r(2 * ch + 1), r(2 * ch)}; t = {r(5 + 2 * ch), r(4 + 2 * ch)}; kmax = 8388608 / p;
      freq_is = t == k * p && k >= kmax - 1 && k <= kmax; end
  endfunction
  integer i, n_a = 0, n_b = 0; reg [`STATUS_W-1:0] held;
  initial begin
    repeat (2 * 4194304 + 16) @(posedge clk); #2;    // boot: 2 ticks
    for (i = 0; i < 8; i = i + 1) chk(i, 0);          // (a) no strobe yet: every row reads 0 (the counters run)
    two_windows; snap;
    chk_freq(0, 1000); chk_freq(1, 1250);
    held = status;
    single = 1;
    two_windows;                                    // the window across the switch is not checked
    // (c) no strobe for two windows (> one counter window) while the period and the extremes changed: rows unchanged
    if (status === held) ok = ok + 1;
    else begin bad = bad + 1; $display("BAD rows changed without a cmd_stats_snap (%h -> %h)", held, status); end
    snap;                                           // (d) the next strobe shows the new values
    chk_freq(0, 800); chk_freq(1, 0);
    // stream back to DUAL: after two whole windows the strobe shows the DUAL periods again
    single = 0;
    repeat (3 * 4194304 + 16) @(posedge clk); snap;
    two_windows; snap;
    chk_freq(0, 1000); chk_freq(1, 1250);
    // (e) one snapshot = one window for both channels: periods swap at every window end, 12 strobes over 4 windows
    alt_req = 1;
    two_windows;                                    // first swap + one whole window of the new set
    for (i = 0; i < 12; i = i + 1) begin
      repeat (2796203) @(posedge clk); snap;        // ~1/3 window apart: strobes land at varying window phases
      if (freq_is(0, 1000) && freq_is(1, 1250)) begin ok = ok + 1; n_a = n_a + 1; end
      else if (freq_is(0, 1250) && freq_is(1, 1000)) begin ok = ok + 1; n_b = n_b + 1; end
      else begin bad = bad + 1; $display("BAD (e) strobe %0d: CH1 events %0d ticks %0d, CH2 events %0d ticks %0d not one window",
        i, {r(1), r(0)}, {r(5), r(4)}, {r(3), r(2)}, {r(7), r(6)}); end
    end
    if (n_a > 0 && n_b > 0) ok = ok + 1;
    else begin bad = bad + 1; $display("BAD (e) sets seen A %0d B %0d (both expected)", n_a, n_b); end
    $display("INFO (e) set A %0d, set B %0d", n_a, n_b);
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
  initial begin #2000000000; $display("BAD timeout"); $display("RESULT ok=%0d bad=%0d", ok, bad + 1); $finish; end
endmodule
