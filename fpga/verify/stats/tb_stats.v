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
// (f) slow signals (docs/37 §1 'edge level'): squares of 2, 3, 5, 10, 12, 20 Hz and a 5 Hz sine on both channels.
// Scaled time: the shared timebase steps by 1024 per clock, so a tick is 2^12 instead of 2^22 clocks; every period is
// divided by the same 1024 (P = 125 MHz / 1024 / f clocks), so ticks per period are those of the real signal. Not
// scaled: the stop of the `ticks` counter at 2^26 clocks (16 real ticks = 1.86 Hz), never reached here. Per row 48
// snapshots, one per counter window, after a settling time of 80 ticks. Every reading must be exact
// (ticks = events x P): no wrong one and no 0 / 0 (the read-back holds between two events).
// (g) signal gone and back, 2, 5 and 12 Hz: flat input -> 0 / 0 no later than 34 ticks after, and it stays 0 / 0 for 16
// ticks; signal back: the first reading that is not 0 / 0 is exact. Then SINGLE: CH2 (no samples) 0 / 0 after 34 ticks.
// (h) amplitude step and offset step, each there and back, 100 Hz and 5 Hz: no wrong reading later than 16 + 4 ticks
// after the step, for a period P of more than one tick 16 + 4 ticks + 3 P (docs/37 'settling'); the last one is exact.
// The tb drives the block's commands (fields.vh from fpga/verify/native/mk_fields_vh.py stats).
`timescale 1ns/1ps
`include "fields.vh"
module tb_stats;
  reg clk = 0, single = 0; reg [7:0] l0 = 0, l1 = 0;
  reg [`CMD_W-1:0] cmd = 0;
  wire [`STATUS_W-1:0] status;
  reg [25:0] tb_time = 0;  // shared timebase (fpga/hds307s/top.py "timebase"): free-running since power-up
  reg [25:0] tb_step = 1;  // (f): 1024 = the scaled tick
  always @(posedge clk) tb_time <= tb_time + tb_step;
  stats dut(.clk(clk), .rst(1'b0), .raw__beat({single, l1, l0, 17'd0}), .cmd(cmd), .timebase(tb_time), .status(status));
  always #4 clk = ~clk;
  integer ok = 0, bad = 0, cyc = 0;
  // (e) alternating periods: from the first window end after `alt_req`, each window end swaps the CH1 / CH2 periods;
  // the waveform restarts low at the window end (first rise P/2 later: no edge near the window end)
  // a window ends at every tick whose number is odd (the bench counts them itself: tb_odd)
  // tb_odd = the bench's own count of ticks, not the timebase bit the block reads (so a wrong tick bit in the block shows):
  // 1 at the first tick that the bench sees (timebase 0 at the first clock is not seen as a wrap here), then it toggles
  reg alt_req = 0, alt_on = 0, alt_b = 0, tb_odd = 1; integer wstart = 0, p0, p1;
  // (f) slow signals: period slow_p clocks, CH1 +-50, CH2 +-30 a third of a period later
  reg slow = 0, slow_sine = 0; integer slow_p = 1000, ph0, ph1;
  reg flat = 0; integer amp0 = 50, amp1 = 30, off0 = 0, off1 = 0;   // (g) both channels at their low level; (h) the steps
  // tb row index i: 0-7 = events CH1 lo/hi, events CH2 lo/hi, ticks CH1 lo/hi, ticks CH2 lo/hi -> its word n of the
  // packed status = rows 0xF2-0xF9 in address order (regmap_v3.STATUS_FIELDS: per channel events lo, hi,
  // ticks lo, hi)
  function integer row_of(input integer i);
    case (i)
      0: row_of = 0;  1: row_of = 1;  2: row_of = 4;  3: row_of = 5;  4: row_of = 2;  5: row_of = 3;  6: row_of = 6;
      default: row_of = 7;
    endcase
  endfunction
  function [15:0] r(input integer i); r = status[16 * row_of(i) +: 16]; endfunction
  task chk(input integer i, input integer exp);
    begin if (r(i) !== exp[15:0]) begin bad = bad + 1; $display("BAD reg idx %0d got %h exp %h", i, r(i), exp[15:0]); end
      else ok = ok + 1; end
  endtask
  always @(posedge clk) begin
    cyc <= cyc + 1; #1;
    if (tb_time[21:0] == 0) begin                            // a tick (the block's tick follows one clock later)
      if (tb_odd && (alt_req || alt_on)) begin alt_on = 1; alt_b = ~alt_b; wstart = cyc; end   // a window end
      tb_odd = ~tb_odd;
    end
    if (slow) begin
      ph0 = cyc % slow_p; ph1 = (cyc + slow_p / 3) % slow_p;
      if (slow_sine) begin
        l0 = $rtoi(50.0 * $sin(6.283185307179586 * ph0 / slow_p)); l1 = $rtoi(30.0 * $sin(6.283185307179586 * ph1 / slow_p));
      end
      else begin
        l0 = off0 + (!flat && ph0 < slow_p / 2 ? amp0 : -amp0); l1 = off1 + (!flat && ph1 < slow_p / 2 ? amp1 : -amp1);
      end
      if (single) l1 = l0;
    end
    else if (alt_on) begin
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
  // (f) one row: `hz10` = the real frequency in 0.1 Hz
  integer n_ok [0:1], n_zero [0:1], n_wrong [0:1], ev, ti, j, c, bad_ev, bad_ti;
  // kind of the last snapshot of channel c: 0 = 0 / 0, 1 = exact at period slow_p, 2 = wrong
  function integer kind_of(input integer c);
    integer k, t; begin k = {r(2 * c + 1), r(2 * c)}; t = {r(5 + 2 * c), r(4 + 2 * c)};
      kind_of = (k === 0 && t === 0) ? 0 : (k > 0 && t === k * slow_p) ? 1 : 2; end
  endfunction
  task check(input good, input [8*24-1:0] what, input integer hz10, input integer ch, input integer info);
    if (good) ok = ok + 1;
    else begin bad = bad + 1; $display("BAD %0s %0d.%0d Hz ch%0d (%0d)", what, hz10 / 10, hz10 % 10, ch + 1, info); end
  endtask
  task set_period(input integer hz10); slow_p = (1250000000 / 1024 + hz10 / 2) / hz10; endtask
  integer seen [0:1], late [0:1], limit;
  // (g) one row, straight after slow_row of the same frequency
  task gone_row(input integer hz10);
    begin
      flat = 1; seen[0] = 0; seen[1] = 0;
      repeat (34 * 4096) @(posedge clk);
      for (j = 0; j < 8; j = j + 1) begin
        snap; for (c = 0; c < 2; c = c + 1) if (kind_of(c) != 0) seen[c] = seen[c] + 1;
        repeat (8192 - 5) @(posedge clk);
      end
      for (c = 0; c < 2; c = c + 1) begin check(seen[c] == 0, "(g) gone", hz10, c, seen[c]); seen[c] = 0; end
      flat = 0;
      for (j = 0; j < 80; j = j + 1) begin
        repeat (4096 - 5) @(posedge clk); snap;
        for (c = 0; c < 2; c = c + 1) if (seen[c] == 0) seen[c] = kind_of(c);
      end
      for (c = 0; c < 2; c = c + 1) check(seen[c] == 1, "(g) back", hz10, c, seen[c]);
    end
  endtask
  // (h) one step at an own phase of the tick and of the signal
  task step_row(input integer hz10, input integer a0, input integer a1, input integer o0, input integer o1);
    begin
      repeat (4096 + 1523 + slow_p / 3) @(posedge clk); #2;
      amp0 = a0; amp1 = a1; off0 = o0; off1 = o1; late[0] = 0; late[1] = 0;
      limit = 20 * 4096 + (slow_p > 4096 ? 3 * slow_p : 0);
      repeat (limit + 8) @(posedge clk);
      for (j = 0; j < 48; j = j + 1) begin
        snap; for (c = 0; c < 2; c = c + 1) if (kind_of(c) == 2) late[c] = late[c] + 1;
        repeat (2048 - 5) @(posedge clk);
      end
      for (c = 0; c < 2; c = c + 1) check(late[c] == 0 && kind_of(c) == 1, "(h) step", hz10, c, late[c]);
    end
  endtask
  task slow_row(input integer hz10, input sine);
    begin
      set_period(hz10); slow_sine = sine; slow = 1;
      repeat (80 * 4096) @(posedge clk);
      for (c = 0; c < 2; c = c + 1) begin n_ok[c] = 0; n_zero[c] = 0; n_wrong[c] = 0; end
      bad_ev = 0; bad_ti = 0;
      for (j = 0; j < 48; j = j + 1) begin
        repeat (8192 - 5) @(posedge clk); snap;
        for (c = 0; c < 2; c = c + 1) begin
          ev = {r(2 * c + 1), r(2 * c)}; ti = {r(5 + 2 * c), r(4 + 2 * c)};
          if (ev > 0 && ti === ev * slow_p) n_ok[c] = n_ok[c] + 1;
          else if (ev === 0 && ti === 0) n_zero[c] = n_zero[c] + 1;
          else begin n_wrong[c] = n_wrong[c] + 1; bad_ev = ev; bad_ti = ti; end
        end
      end
      for (c = 0; c < 2; c = c + 1) begin
        if (n_wrong[c] == 0 && n_zero[c] == 0 && n_ok[c] == 48) ok = ok + 1;
        else begin bad = bad + 1;
          $display("BAD (f) %0s %0d.%0d Hz ch%0d: %0d exact, %0d zero, %0d wrong of 48 (P=%0d; last wrong of the row: events %0d ticks %0d)",
            sine ? "sine" : "square", hz10 / 10, hz10 % 10, c + 1, n_ok[c], n_zero[c], n_wrong[c], slow_p, bad_ev, bad_ti); end
        $display("INFO (f) %0s %0d.%0d Hz ch%0d: exact %0d zero %0d wrong %0d", sine ? "sine" : "square", hz10 / 10, hz10 % 10,
          c + 1, n_ok[c], n_zero[c], n_wrong[c]);
      end
    end
  endtask
  integer i, n_a = 0, n_b = 0; reg [`STATUS_W-1:0] held;
  initial begin
    // boot: 10 ticks (the first edge levels after a reset may take 8 ticks, then one whole counter window)
    repeat (10 * 4194304 + 16) @(posedge clk); #2;
    for (i = 0; i < 8; i = i + 1) chk(i, 0);          // (a) no strobe yet: every row reads 0 (the counters run)
    snap;
    chk_freq(0, 1000); chk_freq(1, 1250);
    held = status;
    single = 1;
    two_windows;                                    // the window across the switch is not checked
    // (c) no strobe for two windows (> one counter window) while the period and the extremes changed: rows unchanged
    if (status === held) ok = ok + 1;
    else begin bad = bad + 1; $display("BAD rows changed without a cmd_stats_snap (%h -> %h)", held, status); end
    snap;                                           // (d) the next strobe shows the new values
    chk_freq(0, 800);
    // CH2 has no samples in SINGLE: it holds its last pair (the window across the switch may have fewer events, all of
    // the DUAL period) until a hold span without an event ends; the 0 / 0 after that is checked in (g)
    ev = {r(3), r(2)}; ti = {r(7), r(6)};
    if (ev > 0 && ti === ev * 1250) ok = ok + 1;
    else begin bad = bad + 1; $display("BAD ch2 hold: events %0d ticks %0d exp ticks = events x 1250", ev, ti); end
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
    // (f) from a tick on (the stepped timebase keeps hitting 0)
    while (tb_time[21:0] !== 0) @(posedge clk) #2;
    alt_req = 0; alt_on = 0; tb_step = 1024;
    slow_row(20, 0); gone_row(20); slow_row(30, 0); slow_row(50, 0); gone_row(50); slow_row(100, 0);
    slow_row(120, 0); gone_row(120); slow_row(200, 0); slow_row(50, 1);
    slow_sine = 0; single = 1;
    repeat (34 * 4096) @(posedge clk); snap;
    check(kind_of(1) == 0, "(g) SINGLE", 50, 1, kind_of(1));
    single = 0;
    for (i = 0; i < 2; i = i + 1) begin                        // (h) 100 Hz, then 5 Hz
      set_period(i ? 50 : 1000);
      repeat (80 * 4096) @(posedge clk);
      step_row(i ? 50 : 1000, 12, 10, 0, 0); step_row(i ? 50 : 1000, 50, 30, 0, 0);
      step_row(i ? 50 : 1000, 50, 30, 70, -70); step_row(i ? 50 : 1000, 50, 30, 0, 0);
    end
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
  initial begin #2000000000; $display("TIMEOUT"); $finish; end   // a void run: no RESULT line
endmodule
