// stats tb (docs/developer/37-stats.md): the emitted `stats` on raw streams of squares and sines with known
// periods; after every cmd_stats_snap it reads the 10 status words (events, ticks and extremes
// of both channels) and compares them with the exact value (ticks = events x P, events = floor(2^23 / P)
// or one less). The extremes are compared with the levels of the driven signal. One "BAD" line per failed check, then `RESULT ok=<n> bad=<n>`.
// Rows (a) to (l), the scaled time and the window rule: fpga/scope/verify/stats/README.md. The commands
// come from fields.vh (fpga/scope/verify/native/mk_fields_vh.py stats).
`timescale 1ns/1ps
`include "fields.vh"
module tb_stats;
  reg clk = 0, single = 0; reg [7:0] l0 = 0, l1 = 0;
  reg [`CMD_W-1:0] cmd = 0;
  wire [`STATUS_W-1:0] status;
  // shared timebase (fpga/scope/top.py "timebase"): free-running since power-up
  reg [25:0] tb_time = 0;
  reg [25:0] tb_step = 1;  // (f): 1024 = the scaled tick
  always @(posedge clk) tb_time <= tb_time + tb_step;
  stats dut(.clk(clk), .rst(1'b0), .raw__beat({2'b00, single, l1, l0, 17'd0}), .cmd(cmd), .timebase(tb_time), .status(status));
  always #4 clk = ~clk;
  integer ok = 0, bad = 0, cyc = 0;
  // (e) alternating periods: from the first window end after `alt_req`, each window end swaps the
  // CH1 / CH2 periods; the waveform restarts low at the window end (first rise P/2 later: no edge
  // near the window end) a window ends at every tick whose number is odd (the bench counts them
  // itself: tb_odd) tb_odd = the bench's own count of ticks, not the timebase bit the block reads
  // (so a wrong tick bit in the block shows): 1 at the first tick that the bench sees (timebase 0
  // at the first clock is not seen as a wrap here), then it toggles
  reg alt_req = 0, alt_on = 0, alt_b = 0, tb_odd = 1; integer wstart = 0, p0, p1;
  // (f) slow signals: period slow_p clocks, CH1 +-50, CH2 +-30 a third of a period later
  reg slow = 0, slow_sine = 0; integer slow_p = 1000, ph0, ph1;
  // (g) both channels at their low level; (h) the steps
  reg flat = 0; integer amp0 = 50, amp1 = 30, off0 = 0, off1 = 0;
  // (j) sine of 1 kHz (125000 clocks), codes -22..23, with noise of -8..8 codes on every sample: a
  // record 61 codes high; CH2 a third of a period later with its own noise
  reg noisy = 0; integer noise_seed = 1;
  function integer noisy_sine(input integer ph);
    integer sine, noise; begin
      sine = $floor(22.5 * $sin(6.283185307179586 * ph / 125000) + 0.7);
      noise = {$random(noise_seed)} % 17; noisy_sine = sine + noise - 8; end
  endfunction
  // (l) both channels change between `bottom` and `top` every clock
  reg walk = 0; integer top = -109, bottom = -128;
  // tb row index i: 0-7 = events CH1 lo/hi, events CH2 lo/hi, ticks CH1 lo/hi, ticks CH2 lo/hi ->
  // its word n of the packed status = rows 0xF2-0xF9 in address order (regmap_v3.STATUS_FIELDS: per
  // channel events lo, hi, ticks lo, hi)
  function integer row_of(input integer i);
    case (i)
      0: row_of = 0;  1: row_of = 1;  2: row_of = 4;  3: row_of = 5;  4: row_of = 2;  5: row_of = 3;  6: row_of = 6;
      7: row_of = 7;
      default: row_of = i;  // 8, 9 = extremes CH1, CH2 (rows 0xFA, 0xFB)
    endcase
  endfunction
  // ticks hi (i = 5, 7) without the count of latched pairs above it
  function [15:0] r(input integer i); r = status[16 * row_of(i) +: 16] & (i == 5 || i == 7 ? 16'h07FF : 16'hFFFF); endfunction
  // (k) the count of latched pairs of channel c: bits [14:11] of its ticks hi row
  function [3:0] pairs_of(input integer c); pairs_of = status[16 * row_of(5 + 2 * c) + 11 +: 4]; endfunction
  reg [3:0] pairs_was [0:1], pairs_step; integer n_pairs [0:1], pairs_exp;
  task chk(input integer i, input integer exp);
    begin if (r(i) !== exp[15:0]) begin bad = bad + 1; $display("BAD reg idx %0d got %h exp %h", i, r(i), exp[15:0]); end
      else ok = ok + 1; end
  endtask
  always @(posedge clk) begin
    cyc <= cyc + 1; #1;
    // a tick (the block's tick follows one clock later)
    if (tb_time[21:0] == 0) begin
      // a window end
      if (tb_odd && (alt_req || alt_on)) begin alt_on = 1; alt_b = ~alt_b; wstart = cyc; end
      tb_odd = ~tb_odd;
    end
    if (walk) begin l0 = cyc[0] ? top : bottom; l1 = l0; end
    else if (noisy) begin l0 = noisy_sine(cyc % 125000); l1 = noisy_sine((cyc + 41667) % 125000); end
    else if (slow) begin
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
  // (i) extremes of channel ch = {maximum, minimum} of the last finished block
  task chk_ext(input integer ch, input integer hi, input integer lo);
    if (r(8 + ch) === {hi[7:0], lo[7:0]}) ok = ok + 1;
    else begin bad = bad + 1; $display("BAD (i) extremes ch%0d got %h exp max %0d min %0d", ch + 1, r(8 + ch), hi, lo); end
  endtask
  task two_windows; begin repeat (2 * 8388608 + 16) @(posedge clk); #2; end endtask
  task chk_freq(input integer ch, input integer p);
    integer k, t, kmax; begin k = {r(2 * ch + 1), r(2 * ch)}; t = {r(5 + 2 * ch), r(4 + 2 * ch)};
      kmax = 8388608 / p;
      if (t !== k * p || k < kmax - 1 || k > kmax) begin bad = bad + 1;
        $display("BAD ch%0d P=%0d events %0d ticks %0d exp ticks = events x P, events %0d..%0d", ch + 1, p, k, t, kmax - 1, kmax); end
      else ok = ok + 1;
      $display("INFO ch%0d P=%0d events=%0d ticks=%0d", ch + 1, p, k, t); end
  endtask
  // (events, ticks) of channel ch = one window at period p
  function freq_is(input integer ch, input integer p);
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
      // a slow sine has steady levels after two pairs of twice its period (3.3 s = 98 ticks)
      repeat ((sine ? 128 : 80) * 4096) @(posedge clk);
      for (c = 0; c < 2; c = c + 1) begin n_ok[c] = 0; n_zero[c] = 0; n_wrong[c] = 0; n_pairs[c] = 0; end
      bad_ev = 0; bad_ti = 0;
      for (j = 0; j < 48; j = j + 1) begin
        repeat (8192 - 5) @(posedge clk); snap;
        for (c = 0; c < 2; c = c + 1) begin
          pairs_step = pairs_of(c) - pairs_was[c]; pairs_was[c] = pairs_of(c); if (j > 0) n_pairs[c] = n_pairs[c] + pairs_step;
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
        // (k) a period above the window (8192 clocks): one event starts a pair and the next one ends it,
        // so the 47 windows between the snapshots hold one pair per two periods, held in between
        pairs_exp = 47 * 8192 / (2 * slow_p);
        if (slow_p > 8192) check(n_pairs[c] >= pairs_exp - 1 && n_pairs[c] <= pairs_exp + 2, "(k) slow", hz10, c, n_pairs[c]);
      end
    end
  endtask
  // (j) 8 snapshots, one per counter window (2^19 clocks = 4.19 periods): right = 3 or 4 events and
  // the frequency within 1 %
  integer n_right [0:1];
  task noise_row;
    begin
      noisy = 1; tb_step = 16; n_right[0] = 0; n_right[1] = 0;
      repeat (20 * 262144) @(posedge clk);
      for (j = 0; j < 8; j = j + 1) begin
        repeat (524288 - 5) @(posedge clk); snap;
        for (c = 0; c < 2; c = c + 1) begin
          ev = {r(2 * c + 1), r(2 * c)}; ti = {r(5 + 2 * c), r(4 + 2 * c)};
          if (ev >= 3 && ev <= 4 && ti > ev * 123750 && ti < ev * 126250) n_right[c] = n_right[c] + 1;
          $display("INFO (j) noise ch%0d: events %0d ticks %0d", c + 1, ev, ti);
        end
      end
      for (c = 0; c < 2; c = c + 1) begin
        if (n_right[c] == 8) ok = ok + 1;
        else begin bad = bad + 1; $display("BAD (j) noise ch%0d: %0d of 8 readings within 1 %% of 1 kHz", c + 1, n_right[c]); end
        chk_ext(c, 31, -30);
      end
      noisy = 0;
    end
  endtask
  // (l) the edge levels while one extreme rises by 236 codes, one per level block (64 clocks: the
  // timebase steps by 2^19): no level moves by more than one code per block, and in all the level
  // beside that extreme by 3/4 of the way, the other one by 1/4
  integer n, move, level_from [0:3], level_was [0:3], level_step [0:3];
  function integer level(input integer n);
    case (n)
      0: level = $signed(dut.dut.ch1.thr_lo);  1: level = $signed(dut.dut.ch1.thr_hi);
      2: level = $signed(dut.dut.ch2.thr_lo);  default: level = $signed(dut.dut.ch2.thr_hi);
    endcase
  endfunction
  task level_walk(input upper);
    begin
      repeat (3 * 64) @(posedge clk); #2;
      for (n = 0; n < 4; n = n + 1) begin level_from[n] = level(n); level_was[n] = level(n); level_step[n] = 0; end
      for (j = 0; j < 236 + 2; j = j + 1) begin
        if (j < 236) begin if (upper) top = top + 1; else bottom = bottom + 1; end
        repeat (64) @(posedge clk); #2;
        for (n = 0; n < 4; n = n + 1) begin
          move = level(n) - level_was[n]; level_was[n] = level(n);
          if (move < 0) move = -move;
          if (move > level_step[n]) level_step[n] = move;
        end
      end
      for (n = 0; n < 4; n = n + 1) begin
        move = level(n) - level_from[n];
        $display("INFO (l) ch%0d %0s level: %0d codes in all, at most %0d per block", n / 2 + 1, n % 2 ? "upper" : "lower", move, level_step[n]);
        check(level_step[n] == 1 && move == (n % 2 == upper ? 177 : 59), "(l) level", 0, n / 2, level_step[n]);
      end
    end
  endtask
  integer i, n_a = 0, n_b = 0; reg [`STATUS_W-1:0] held;
  initial begin
    // boot: 10 ticks (the first edge levels after a reset may take 8 ticks, then one whole counter
    // window)
    repeat (10 * 4194304 + 16) @(posedge clk); #2;
    // (a) no strobe yet: every row reads 0 (the counters run)
    for (i = 0; i < 10; i = i + 1) chk(i, 0);
    // (b) phase 1 DUAL: the first strobe shows both periods
    snap;
    chk_freq(0, 1000); chk_freq(1, 1250);
    chk_ext(0, 50, -50); chk_ext(1, 30, -30);
    held = status;
    single = 1;
    two_windows;                                    // the window across the switch is not checked
    // (c) no strobe for two windows (> one counter window) while the period and the extremes
    // changed: rows unchanged
    if (status === held) ok = ok + 1;
    else begin bad = bad + 1; $display("BAD rows changed without a cmd_stats_snap (%h -> %h)", held, status); end
    snap;                                           // (d) the next strobe shows the new values
    chk_freq(0, 800);
    // CH2 has no samples in SINGLE: it holds its last pair (the window across the switch may have
    // fewer events, all of the DUAL period) until a hold span without an event ends; the 0 / 0
    // after that is checked in (g)
    ev = {r(3), r(2)}; ti = {r(7), r(6)};
    if (ev > 0 && ti === ev * 1250) ok = ok + 1;
    else begin bad = bad + 1; $display("BAD ch2 hold: events %0d ticks %0d exp ticks = events x 1250", ev, ti); end
    // stream back to DUAL: after two whole windows the strobe shows the DUAL periods again
    single = 0;
    repeat (3 * 4194304 + 16) @(posedge clk); snap;
    for (c = 0; c < 2; c = c + 1) pairs_was[c] = pairs_of(c);
    two_windows; snap;
    chk_freq(0, 1000); chk_freq(1, 1250);
    // (k) two more windows of the same period: two more pairs
    for (c = 0; c < 2; c = c + 1) begin pairs_step = pairs_of(c) - pairs_was[c]; check(pairs_step == 2, "(k) window", 0, c, pairs_step); end
    // (e) one snapshot = one window for both channels: periods swap at every window end, 12 strobes
    // over 4 windows
    alt_req = 1;
    two_windows;                                    // first swap + one whole window of the new set
    for (i = 0; i < 12; i = i + 1) begin
      // ~1/3 window apart: strobes land at varying window phases
      repeat (2796203) @(posedge clk); snap;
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
    slow_row(120, 0); gone_row(120); slow_row(200, 0);
    slow_row(20, 1); slow_row(30, 1); slow_row(50, 1);
    slow_sine = 0; single = 1;
    repeat (34 * 4096) @(posedge clk); snap;
    check(kind_of(1) == 0, "(g) SINGLE", 50, 1, kind_of(1));
    chk_ext(1, 0, 0);                               // no samples: 0 / 0
    single = 0;
    for (i = 0; i < 2; i = i + 1) begin                        // (h) 100 Hz, then 5 Hz
      set_period(i ? 50 : 1000);
      repeat (80 * 4096) @(posedge clk);
      step_row(i ? 50 : 1000, 12, 10, 0, 0); step_row(i ? 50 : 1000, 50, 30, 0, 0);
      step_row(i ? 50 : 1000, 50, 30, 70, -70);
      chk_ext(0, 120, 20); chk_ext(1, -40, -100);
      step_row(i ? 50 : 1000, 50, 30, 0, 0);
    end
    noise_row;
    while (tb_time[18:0] !== 0) @(posedge clk) #2;
    tb_step = 524288; walk = 1;
    level_walk(1); level_walk(0);
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
  initial begin #2000000000; $display("TIMEOUT"); $finish; end   // a void run: no RESULT line
endmodule
